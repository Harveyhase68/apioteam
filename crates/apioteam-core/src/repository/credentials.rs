//! Finds passwords and tokens that were typed into ordinary fields, where an
//! export would contain them.

use crate::app::App;
use crate::domain::{Auth, Body, Content, Field, ObjectKind, PartContent, SecretOrText, Variable};
use crate::http::is_sensitive;
use crate::library::{self, Object};
use crate::secrets::Vault;
use crate::{Error, Result};
use rusqlite::Connection;
use serde::Serialize;
use ts_rs::TS;
use uuid::Uuid;

/// Readable text that looks like a credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "repository.ts")]
pub struct Credential {
    pub item: Uuid,
    pub kind: ObjectKind,
    pub item_name: String,
    /// Such as "Header “X-Api-Key”". Identifies it within the item.
    pub place: String,
}

/// A place that can hold a credential.
struct Spot<'a> {
    place: String,
    name: &'a str,
    text: Text<'a>,
}

enum Text<'a> {
    /// Can refer to a secret directly.
    Value(&'a mut SecretOrText),
    /// Only text: the secret has to go into a variable.
    Plain(&'a mut String),
}

fn is_credential(name: &str, text: &str) -> bool {
    // Variables were moved already; addresses such as "token_url" are harmless.
    !text.trim().is_empty() && !text.contains("{{") && !text.starts_with("http") && is_sensitive(name)
}

fn visit(content: &mut Content, visit: &mut dyn FnMut(Spot<'_>) -> Result<()>) -> Result<()> {
    fn fields(kind: &str, fields: &mut [Field], visit: &mut dyn FnMut(Spot<'_>) -> Result<()>) -> Result<()> {
        for Field { name, value, .. } in fields {
            if let Some(value) = value {
                visit(Spot { place: format!("{kind} “{name}”"), name, text: Text::Plain(value) })?;
            }
        }
        Ok(())
    }
    let variables = |variables: &mut [Variable], visit: &mut dyn FnMut(Spot<'_>) -> Result<()>| {
        for Variable { name, value } in variables {
            visit(Spot { place: format!("Variable “{name}”"), name, text: Text::Value(value) })?;
        }
        Ok::<_, Error>(())
    };
    match content {
        Content::Project(project) => {
            variables(&mut project.variables, visit)?;
            fields("Default header", &mut project.settings.default_headers, visit)
        }
        Content::Collection(collection) => variables(&mut collection.variables, visit),
        Content::Request(request) => {
            fields("Header", &mut request.headers, visit)?;
            fields("Query", &mut request.query, visit)?;
            for (name, value) in secrets_of(&mut request.auth) {
                visit(Spot { place: format!("Authentication, {name}"), name, text: Text::Value(value) })?;
            }
            match &mut request.body {
                Body::FormUrlEncoded { fields: form } => fields("Form field", form, visit)?,
                Body::Multipart { parts } => {
                    for part in parts {
                        if let PartContent::Text { value } = &mut part.content {
                            let place = format!("Form field “{}”", part.name);
                            visit(Spot { place, name: &part.name, text: Text::Plain(value) })?;
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        }
    }
}

/// The names count as sensitive by themselves.
pub fn secrets_of(auth: &mut Auth) -> Vec<(&'static str, &mut SecretOrText)> {
    match auth {
        Auth::None => Vec::new(),
        Auth::ApiKey { value, .. } => vec![("API key", value)],
        Auth::Basic { password, .. } => vec![("password", password)],
        Auth::Bearer { token } => vec![("token", token)],
        Auth::JwtBearer { key, .. } => vec![("private key", key)],
        Auth::OAuth1 { consumer_secret, token_secret, .. } => {
            vec![("consumer secret", consumer_secret), ("token secret", token_secret)]
        }
        Auth::OAuth2 { client_secret, .. } => {
            client_secret.iter_mut().map(|secret| ("client secret", secret)).collect()
        }
    }
}

pub fn find(object: &Object, found: &mut Vec<Credential>) -> Result<()> {
    let mut content = object.content();
    visit(&mut content, &mut |spot| {
        let text = match &spot.text {
            Text::Value(SecretOrText::Text(text)) => text,
            Text::Value(SecretOrText::Secret { .. }) => return Ok(()),
            Text::Plain(text) => &**text,
        };
        if is_credential(spot.name, text) {
            found.push(Credential {
                item: object.meta().id,
                kind: object.kind(),
                item_name: object.name().into(),
                place: spot.place,
            });
        }
        Ok(())
    })
}

/// Moves a credential into the encrypted store, in the saved version as well
/// as in the draft. Plain fields then refer to a new variable of the project.
pub async fn protect_credential(app: &App, item: Uuid, place: String) -> Result<()> {
    let vault = app.vault();
    app.write(move |db, client| protect(db, client, &vault, item, &place)).await?;
    // The write-ahead log still contains the readable text.
    app.database().await?.checkpoint().await
}

fn protect(connection: &Connection, client_id: Uuid, vault: &Vault, item: Uuid, place: &str) -> Result<()> {
    let project = library::project_of(connection, item)?;
    let mut created: Vec<(String, String)> = Vec::new();
    library::edit_everywhere(connection, client_id, item, &mut |content| {
        visit(content, &mut |spot| {
            if spot.place != place {
                return Ok(());
            }
            match spot.text {
                Text::Value(value) => {
                    if let SecretOrText::Text(text) = &*value
                        && is_credential(spot.name, text)
                    {
                        *value = vault.protect(connection, text)?.value;
                    }
                }
                Text::Plain(text) if is_credential(spot.name, text) => {
                    // The scheme is no secret and stays visible.
                    let (scheme, secret) = match text.split_once(' ') {
                        Some((scheme @ ("Bearer" | "Basic" | "Token"), secret)) => {
                            (format!("{scheme} "), secret)
                        }
                        _ => (String::new(), text.as_str()),
                    };
                    let known =
                        created.iter().find(|(_, value)| value == secret).map(|(name, _)| name.clone());
                    let name = match known {
                        Some(name) => name,
                        None => {
                            let name =
                                new_variable(connection, client_id, vault, project, spot.name, secret)?;
                            created.push((name.clone(), secret.into()));
                            name
                        }
                    };
                    *text = format!("{scheme}{{{{{name}}}}}");
                }
                Text::Plain(_) => {}
            }
            Ok(())
        })
    })
}

fn new_variable(
    connection: &Connection,
    client_id: Uuid,
    vault: &Vault,
    project: Uuid,
    name: &str,
    text: &str,
) -> Result<String> {
    let base: String =
        name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
    let mut taken = Vec::new();
    library::for_each_version(connection, project, &mut |content| {
        if let Content::Project(project) = content {
            taken.extend(project.variables.iter().map(|variable| variable.name.clone()));
        }
    })?;
    let mut name = base.clone();
    let mut number = 2;
    while taken.contains(&name) {
        name = format!("{base}_{number}");
        number += 1;
    }
    let value = vault.protect(connection, text)?.value;
    library::edit_everywhere(connection, client_id, project, &mut |content| {
        if let Content::Project(project) = content {
            project.variables.push(Variable { name: name.clone(), value: value.clone() });
        }
        Ok(())
    })?;
    Ok(name)
}
