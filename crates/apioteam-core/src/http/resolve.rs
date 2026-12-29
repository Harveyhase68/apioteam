//! Replaces `{{variables}}` and references to secrets with their values.
//! This happens in memory only; the stored request stays as it is.

use super::payload::Files;
use crate::domain::{
    Auth, Body, Content, Field, FileRef, PartContent, RequestContent, SecretOrText, Variable,
};
use crate::secrets::Vault;
use crate::{Error, Result, files, library};
use rusqlite::Connection;
use serde::Serialize;
use ts_rs::TS;
use uuid::Uuid;

/// Ready to be sent. Has no `Debug`, because it contains secrets.
pub struct Resolved {
    /// Only what is enabled. All credentials are plain text.
    pub content: RequestContent,
    /// Values that must not be stored or shown.
    pub secrets: Vec<String>,
    pub files: Files,
}

/// Where a request gets its variables and default headers from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct Scope {
    pub collection: Vec<Variable>,
    pub project: Vec<Variable>,
    /// Default headers of the project.
    pub headers: Vec<Field>,
}

/// The variables and headers that apply to a request, including unsaved edits.
pub fn scope(connection: &Connection, request: Uuid) -> Result<Scope> {
    let mut scope = Scope::default();
    let mut parent = library::node(connection, request)?.parent;
    while let Some(id) = parent {
        match library::content(connection, id)? {
            Content::Collection(content) => scope.collection = content.variables,
            Content::Project(content) => {
                scope.project = content.variables;
                scope.headers = content.settings.default_headers;
            }
            Content::Request(_) => {}
        }
        parent = library::node(connection, id)?.parent;
    }
    Ok(scope)
}

pub fn resolve(
    connection: &Connection,
    vault: &Vault,
    scope: &Scope,
    content: &RequestContent,
) -> Result<Resolved> {
    let mut resolver = Resolver { connection, vault, scope, secrets: Vec::new() };
    let mut content = content.clone();
    content.url = resolver.text(&content.url)?;
    content.query = resolver.fields(&content.query)?;
    let inherited: Vec<_> = inherited_headers(scope, &content).cloned().collect();
    content.headers = resolver.fields(&content.headers)?;
    content.headers.extend(resolver.fields(&inherited)?);
    resolver.auth(&mut content.auth)?;
    if !content.settings.literal_body {
        resolver.body(&mut content.body)?;
    }
    let used: Vec<&FileRef> = match &content.body {
        Body::Binary { file } => vec![file],
        Body::Multipart { parts } => parts
            .iter()
            .filter_map(|part| match &part.content {
                PartContent::File { file } if part.enabled => Some(file),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut files = Files::new();
    for file in used {
        if let Some(source) = files::source(connection, file.asset_id)? {
            files.insert(file.asset_id, source);
        }
    }
    Ok(Resolved { content, secrets: resolver.secrets, files })
}

/// Headers of the project that the request neither has itself nor switched off.
pub fn inherited_headers<'a>(
    scope: &'a Scope,
    content: &'a RequestContent,
) -> impl Iterator<Item = &'a Field> {
    scope.headers.iter().filter(|header| {
        let same = |other: &str| other.trim().eq_ignore_ascii_case(header.name.trim());
        header.enabled
            && !header.name.trim().is_empty()
            && !content.headers.iter().any(|field| field.enabled && same(&field.name))
            && !content.settings.removed_default_headers.iter().any(|name| same(name))
    })
}

struct Resolver<'a> {
    connection: &'a Connection,
    vault: &'a Vault,
    scope: &'a Scope,
    secrets: Vec<String>,
}

impl Resolver<'_> {
    fn text(&mut self, text: &str) -> Result<String> {
        self.replace(text, &mut Vec::new())
    }

    fn replace(&mut self, text: &str, path: &mut Vec<String>) -> Result<String> {
        let mut result = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(found) = next_variable(rest) {
            result.push_str(&rest[..found.start]);
            result.push_str(&self.variable(found.name, path)?);
            rest = &rest[found.end..];
        }
        result.push_str(rest);
        Ok(result)
    }

    fn variable(&mut self, name: &str, path: &mut Vec<String>) -> Result<String> {
        if path.iter().any(|other| other == name) {
            path.push(name.into());
            return Err(Error::InvalidRequest(format!("The variables {} use each other.", path.join(" → "))));
        }
        let scope = self.scope;
        let find = |variables: &'_ [Variable]| variables.iter().find(|v| v.name.trim() == name).cloned();
        let Some(variable) = find(&scope.collection).or_else(|| find(&scope.project)) else {
            return Err(Error::InvalidRequest(format!("The variable “{name}” has no value.")));
        };
        path.push(name.into());
        let value = match &variable.value {
            SecretOrText::Text(text) => self.replace(text, path)?,
            SecretOrText::Secret { secret_ref } => self.reveal(*secret_ref, &format!("variable “{name}”"))?,
        };
        path.pop();
        Ok(value)
    }

    /// Secrets are used as they are, without looking for variables in them.
    fn reveal(&mut self, id: Uuid, what: &str) -> Result<String> {
        let Some(value) = self.vault.reveal(self.connection, id)? else {
            return Err(Error::InvalidRequest(format!(
                "The secret value of the {what} is not on this computer. Enter it again."
            )));
        };
        if !value.is_empty() && !self.secrets.contains(&value) {
            self.secrets.push(value.clone());
        }
        Ok(value)
    }

    fn secret(&mut self, value: &mut SecretOrText, what: &str) -> Result<()> {
        *value = SecretOrText::Text(match value {
            SecretOrText::Text(text) => {
                let text = self.text(text)?;
                if !text.is_empty() && !self.secrets.contains(&text) {
                    self.secrets.push(text.clone());
                }
                text
            }
            SecretOrText::Secret { secret_ref } => self.reveal(*secret_ref, what)?,
        });
        Ok(())
    }

    fn fields(&mut self, fields: &[Field]) -> Result<Vec<Field>> {
        let enabled = fields.iter().filter(|field| field.enabled);
        enabled
            .map(|field| {
                Ok(Field {
                    name: self.text(&field.name)?,
                    value: field.value.as_deref().map(|value| self.text(value)).transpose()?,
                    ..field.clone()
                })
            })
            .collect()
    }

    fn texts<const N: usize>(&mut self, texts: [&mut String; N]) -> Result<()> {
        for text in texts {
            *text = self.text(text)?;
        }
        Ok(())
    }

    fn auth(&mut self, auth: &mut Auth) -> Result<()> {
        match auth {
            Auth::None => Ok(()),
            Auth::ApiKey { name, value, .. } => {
                self.texts([name])?;
                self.secret(value, "API key")
            }
            Auth::Basic { username, password } => {
                self.texts([username])?;
                self.secret(password, "password")
            }
            Auth::Bearer { token } => self.secret(token, "token"),
            Auth::JwtBearer { claims, key, .. } => {
                self.texts([claims])?;
                self.secret(key, "signing key")
            }
            Auth::OAuth1 { consumer_key, consumer_secret, token, token_secret, .. } => {
                self.texts([consumer_key, token])?;
                self.secret(consumer_secret, "consumer secret")?;
                self.secret(token_secret, "token secret")
            }
            Auth::OAuth2 { grant, token_url, client_id, client_secret, scopes } => {
                use crate::domain::OAuth2Grant as Grant;
                self.texts([token_url, client_id])?;
                match grant {
                    Grant::AuthorizationCode { authorization_url: url, .. }
                    | Grant::DeviceCode { device_authorization_url: url } => self.texts([url])?,
                    Grant::ClientCredentials => {}
                }
                for scope in scopes {
                    *scope = self.text(scope)?;
                }
                client_secret.as_mut().map_or(Ok(()), |secret| self.secret(secret, "client secret"))
            }
        }
    }

    fn body(&mut self, body: &mut Body) -> Result<()> {
        match body {
            Body::None | Body::Binary { .. } => {}
            Body::Text { media_type, text, .. } => {
                if let Some(media_type) = media_type {
                    *media_type = self.text(media_type)?;
                }
                for line in &mut text.0 {
                    *line = self.text(line)?;
                }
            }
            Body::FormUrlEncoded { fields } => *fields = self.fields(fields)?,
            Body::Multipart { parts } => {
                parts.retain(|part| part.enabled);
                for part in parts {
                    part.name = self.text(&part.name)?;
                    if let PartContent::Text { value } = &mut part.content {
                        *value = self.text(value)?;
                    }
                }
            }
        }
        Ok(())
    }
}

struct Found<'a> {
    name: &'a str,
    start: usize,
    end: usize,
}

/// The first `{{name}}`. Other braces, as in JSON, are left alone.
fn next_variable(text: &str) -> Option<Found<'_>> {
    let mut from = 0;
    while let Some(open) = text[from..].find("{{").map(|at| at + from) {
        let inner = open + 2;
        if let Some(length) = text[inner..].find("}}") {
            let name = text[inner..inner + length].trim();
            if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "_-.".contains(c)) {
                return Some(Found { name, start: open, end: inner + length + 2 });
            }
        }
        // One further, because of "{{{name}}".
        from = open + 1;
    }
    None
}

/// Whether the text is nothing but one variable.
pub fn is_variable(text: &str) -> bool {
    let text = text.trim();
    next_variable(text).is_some_and(|found| found.start == 0 && found.end == text.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Database, IfMissing};
    use crate::domain::TextSyntax;
    use crate::secrets::tests::Memory;

    fn text(name: &str, value: &str) -> Variable {
        Variable { name: name.into(), value: SecretOrText::Text(value.into()) }
    }

    struct World {
        db: Connection,
        vault: Vault,
        scope: Scope,
        _folder: tempfile::TempDir,
    }

    impl World {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("a.db");
            drop(Database::open(&path, IfMissing::Create).unwrap());
            let db = Connection::open(path).unwrap();
            let vault = Vault::new(Box::new(Memory::default()));
            let secret = vault.protect(&db, "canary {{no}}").unwrap().value;
            let collection = vec![text("host", "collection.test"), text("a", "{{b}}"), text("b", "{{ a }}")];
            let project = vec![
                text("host", "project.test"),
                text("base", "https://{{host}}/v1"),
                Variable { name: "token".into(), value: secret },
            ];
            let scope = Scope { collection, project, headers: Vec::new() };
            Self { db, vault, scope, _folder: folder }
        }
        fn resolve(&self, content: &RequestContent) -> Result<Resolved> {
            resolve(&self.db, &self.vault, &self.scope, content)
        }
        fn url(&self, url: &str) -> Result<String> {
            Ok(self.resolve(&RequestContent { url: url.into(), ..Default::default() })?.content.url)
        }
    }

    #[test]
    fn collections_win_and_values_may_contain_variables() {
        let world = World::new();
        assert_eq!(
            world.url("{{base}}/x{{{host}}}").unwrap(),
            "https://collection.test/v1/x{collection.test}"
        );
        assert_eq!(world.url("{{}} {{a b}} {{").unwrap(), "{{}} {{a b}} {{");
        assert!(world.url("{{nope}}").err().unwrap().to_string().contains("“nope”"));
        assert!(world.url("{{a}}").err().unwrap().to_string().contains("a → b → a"));
    }

    #[test]
    fn secrets_are_inserted_unchanged_and_remembered() {
        let world = World::new();
        let field = |name: &str, enabled| Field {
            name: name.into(),
            value: Some("{{token}}".into()),
            enabled,
            description: String::new(),
        };
        let mut content = RequestContent {
            headers: vec![field("X-Token", true), field("{{nope}}", false)],
            body: Body::Text {
                syntax: TextSyntax::Json,
                media_type: None,
                text: crate::domain::TextLines(vec![r#"{"a":{"b":"{{host}}"}}"#.into()]),
            },
            ..Default::default()
        };
        let resolved = world.resolve(&content).unwrap();
        assert_eq!(resolved.content.headers.len(), 1, "what is switched off is ignored");
        assert_eq!(resolved.content.headers[0].value.as_deref(), Some("canary {{no}}"));
        assert_eq!(resolved.secrets, ["canary {{no}}"]);
        let Body::Text { text, .. } = resolved.content.body else { panic!() };
        assert_eq!(text.0, [r#"{"a":{"b":"collection.test"}}"#]);
        content.settings.literal_body = true;
        assert_eq!(world.resolve(&content).unwrap().content.body, content.body);
    }

    #[test]
    fn only_a_whole_variable_counts_as_one() {
        for (text, expected) in
            [("{{a}}", true), (" {{ a }} ", true), ("x{{a}}", false), ("{{a}}{{b}}", false)]
        {
            assert_eq!(is_variable(text), expected, "{text}");
        }
    }
}
