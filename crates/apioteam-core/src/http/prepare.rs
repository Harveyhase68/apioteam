//! Turns an edited request into exactly what is sent.

use super::auth::header_name;
use super::resolve::Scope;
use crate::domain::{Body, Field, HeaderEntry, RequestContent, TextSyntax};
use crate::{Error, Result};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Url};
use serde::Serialize;
use ts_rs::TS;

const USER_AGENT: &str = concat!("ApiOTeam/", env!("CARGO_PKG_VERSION"));

/// Has no `Debug`, because it contains secrets.
pub struct Prepared {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Option<Vec<u8>>,
    /// Headers to drop when another server is asked.
    pub credentials: Vec<HeaderName>,
}

/// A header that is added without the user writing it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct DefaultHeader {
    pub name: String,
    /// `None` until it can be calculated.
    pub value: Option<String>,
    /// Some are required by HTTP or by the HTTP library.
    pub removable: bool,
    pub source: HeaderSource,
    pub state: DefaultHeaderState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
#[serde(rename_all = "snake_case")]
pub enum HeaderSource {
    Automatic,
    Project,
    Authentication,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
#[serde(rename_all = "snake_case")]
pub enum DefaultHeaderState {
    Active,
    Removed,
    /// The user's own header with the same name is sent instead.
    Replaced,
}

/// Everything that is added to the headers of a request. `resolved` provides
/// calculated values, unless something is still missing.
pub fn added_headers(
    scope: &Scope,
    content: &RequestContent,
    resolved: Option<&RequestContent>,
) -> Vec<DefaultHeader> {
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    let own = |name: &str| content.headers.iter().any(|field| field.enabled && same(&field.name, name));
    let removed = |name: &str| content.settings.removed_default_headers.iter().any(|other| same(other, name));
    let inherited: Vec<_> =
        scope.headers.iter().filter(|field| field.enabled && !field.name.trim().is_empty()).collect();
    let authentication = header_name(&content.auth).filter(|name| !name.is_empty());

    let mut values = resolved.unwrap_or(content).clone();
    values.headers.clone_from(&content.headers);
    let mut headers = default_headers(&values);
    // Without the values of all variables, these are not known.
    if resolved.is_none() {
        for header in
            headers.iter_mut().filter(|header| matches!(header.name.as_str(), "Host" | "Content-Length"))
        {
            header.value = None;
        }
    }
    headers.retain(|header| {
        let by_project =
            inherited.iter().any(|field| same(&field.name, &header.name) && !removed(&field.name));
        !by_project && !authentication.is_some_and(|name| same(name, &header.name))
    });
    let state = |name: &str, removable: bool| match () {
        () if own(name) => DefaultHeaderState::Replaced,
        () if removable && removed(name) => DefaultHeaderState::Removed,
        () => DefaultHeaderState::Active,
    };
    headers.extend(inherited.into_iter().map(|field| DefaultHeader {
        name: field.name.clone(),
        value: field.value.clone(),
        removable: true,
        source: HeaderSource::Project,
        state: state(&field.name, true),
    }));
    headers.extend(authentication.map(|name| DefaultHeader {
        name: name.into(),
        value: None,
        removable: false,
        source: HeaderSource::Authentication,
        state: state(name, false),
    }));
    headers
}

/// Headers that HTTP needs or that servers usually expect.
fn default_headers(content: &RequestContent) -> Vec<DefaultHeader> {
    let body = body(&content.body).ok().flatten();
    let host = url(content).ok().and_then(|url| host(&url));
    let mut headers = vec![
        ("Host", host, false),
        ("User-Agent", Some(USER_AGENT.into()), true),
        ("Accept", Some("*/*".into()), false),
        ("Accept-Encoding", Some("gzip, deflate, br, zstd".into()), true),
        ("Connection", Some("keep-alive".into()), true),
    ];
    if let Some((bytes, media_type)) = body {
        if let Some(media_type) = media_type {
            headers.push(("Content-Type", Some(media_type), true));
        }
        headers.push(("Content-Length", Some(bytes.len().to_string()), false));
    }
    let state = |name: &str, removable: bool| {
        let same = |other: &str| other.trim().eq_ignore_ascii_case(name);
        if content.headers.iter().any(|field| field.enabled && same(&field.name)) {
            DefaultHeaderState::Replaced
        } else if removable && content.settings.removed_default_headers.iter().any(|other| same(other)) {
            DefaultHeaderState::Removed
        } else {
            DefaultHeaderState::Active
        }
    };
    headers
        .into_iter()
        .map(|(name, value, removable)| DefaultHeader {
            name: name.into(),
            value,
            removable,
            source: HeaderSource::Automatic,
            state: state(name, removable),
        })
        .collect()
}

/// `content` is resolved.
pub fn prepare(content: &RequestContent) -> Result<Prepared> {
    let method = Method::from_bytes(content.method.as_bytes())
        .map_err(|_| Error::InvalidRequest("Enter a method, such as GET.".into()))?;
    let mut headers = HeaderMap::new();
    for header in default_headers(content) {
        // The library adds these two itself.
        let calculated = matches!(header.name.as_str(), "Host" | "Content-Length");
        if let (DefaultHeaderState::Active, Some(value), false) = (header.state, header.value, calculated) {
            add_header(&mut headers, &header.name, &value)?;
        }
    }
    for field in content.headers.iter().filter(|field| field.enabled) {
        let value = field.value.as_deref().unwrap_or_default();
        if !field.name.trim().is_empty() {
            add_header(&mut headers, &field.name, value)?;
        } else if !value.is_empty() {
            return Err(Error::InvalidRequest(format!("The header with the value “{value}” has no name.")));
        }
    }
    let body = body(&content.body)?.map(|(bytes, _)| bytes);
    Ok(Prepared { method, url: url(content)?, headers, body, credentials: Vec::new() })
}

pub fn add_header(headers: &mut HeaderMap, name: &str, value: &str) -> Result<()> {
    let invalid = |what| {
        Error::InvalidRequest(format!(
            "The {what} of the header “{name}” has characters that HTTP does not allow."
        ))
    };
    let parsed = HeaderName::from_bytes(name.trim().as_bytes()).map_err(|_| invalid("name"))?;
    let value = HeaderValue::from_bytes(value.trim().as_bytes()).map_err(|_| invalid("value"))?;
    headers.append(parsed, value);
    Ok(())
}

/// The address with its enabled parameters. Text is kept as typed; only what
/// is not allowed in a URL gets encoded. The interface shows it the same way.
fn url(content: &RequestContent) -> Result<Url> {
    let typed = content.url.trim();
    if typed.is_empty() {
        return Err(Error::InvalidRequest("Enter a URL.".into()));
    }
    let address = typed.split('#').next().unwrap_or_default();
    let mut text = if address.contains("://") { address.into() } else { format!("http://{address}") };
    let query = join_fields(&content.query);
    if content.query.iter().any(|field| field.enabled) {
        text.push('?');
        text.push_str(&query);
    }
    let url = Url::parse(&text)
        .map_err(|error| Error::InvalidRequest(format!("“{text}” is not a valid URL: {error}.")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Error::InvalidRequest(format!(
            "“{}” is not supported. Use http or https.",
            url.scheme()
        )));
    }
    Ok(url)
}

fn join_fields(fields: &[Field]) -> String {
    let value = |text: &str| text.replace('&', "%26").replace('#', "%23");
    let parts = fields.iter().filter(|field| field.enabled).map(|field| {
        let name = value(&field.name).replace('=', "%3D");
        field.value.as_deref().map_or_else(|| name.clone(), |text| format!("{name}={}", value(text)))
    });
    parts.collect::<Vec<_>>().join("&")
}

/// The bytes to send and their type.
fn body(body: &Body) -> Result<Option<(Vec<u8>, Option<String>)>> {
    Ok(match body {
        Body::None => None,
        Body::Text { syntax, media_type, text } => {
            let default = match syntax {
                TextSyntax::Raw => None,
                TextSyntax::Json => Some("application/json"),
                TextSyntax::Xml => Some("application/xml"),
                TextSyntax::Text => Some("text/plain; charset=utf-8"),
            };
            let media_type = media_type.clone().or(default.map(Into::into));
            Some((text.0.join("\n").into_bytes(), media_type))
        }
        Body::FormUrlEncoded { fields } => {
            let mut form = Url::parse("form:").map_err(|_| Error::Panicked)?;
            form.query_pairs_mut().extend_pairs(
                fields
                    .iter()
                    .filter(|f| f.enabled)
                    .map(|f| (&f.name, f.value.as_deref().unwrap_or_default())),
            );
            let bytes = form.query().unwrap_or_default().as_bytes().to_vec();
            Some((bytes, Some("application/x-www-form-urlencoded".into())))
        }
        Body::Binary { .. } | Body::Multipart { .. } => {
            return Err(Error::InvalidRequest("This version cannot send files yet.".into()));
        }
    })
}

pub fn host(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    Some(url.port().map_or_else(|| host.into(), |port| format!("{host}:{port}")))
}

/// Headers for display and storage.
pub fn entries(headers: &HeaderMap) -> Vec<HeaderEntry> {
    let entry = |(name, value): (&HeaderName, &HeaderValue)| {
        let hex = || value.as_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
        HeaderEntry {
            name: name.to_string(),
            value: String::from_utf8_lossy(value.as_bytes()).into_owned(),
            value_hex: std::str::from_utf8(value.as_bytes()).is_err().then(hex),
        }
    };
    headers.iter().map(entry).collect()
}

/// Keeps credentials out of the history: known secrets, and everything whose
/// name suggests one.
pub struct Redactor {
    /// In all forms in which they can appear, longest first.
    secrets: Vec<String>,
}

const REDACTED: &str = "[redacted]";

impl Redactor {
    pub fn new(secrets: &[String]) -> Self {
        let mut forms: Vec<String> = secrets.to_vec();
        for secret in secrets {
            if let Ok(mut url) = Url::parse("http://x.test/") {
                url.set_path(secret);
                forms.push(url.path().trim_start_matches('/').into());
                url.set_query(Some(&secret.replace('&', "%26").replace('#', "%23")));
                forms.extend(url.query().map(Into::into));
                url.query_pairs_mut().clear().append_key_only(secret);
                forms.extend(url.query().map(Into::into));
            }
        }
        forms.retain(|form| !form.is_empty());
        forms.sort_by_key(|form| std::cmp::Reverse(form.len()));
        forms.dedup();
        Self { secrets: forms }
    }

    pub fn text(&self, text: &str) -> String {
        self.secrets.iter().fold(text.into(), |text: String, secret| text.replace(secret, REDACTED))
    }

    pub fn headers(&self, headers: &HeaderMap) -> Vec<HeaderEntry> {
        let mut entries = entries(headers);
        for entry in &mut entries {
            if is_sensitive(&entry.name) {
                // The scheme, such as "Bearer", helps when looking for a mistake.
                let scheme = entry.value.split_once(' ').filter(|_| entry.name.ends_with("authorization"));
                entry.value = scheme.map(|(scheme, _)| format!("{scheme} ")).unwrap_or_default() + REDACTED;
                entry.value_hex = None;
            } else {
                entry.value = self.text(&entry.value);
            }
        }
        entries
    }

    pub fn url(&self, url: &Url) -> String {
        let mut url = url.clone();
        if url.password().is_some() {
            let _ = url.set_password(Some("redacted"));
        }
        let query = url.query().map(|query| {
            let part = |part: &str| match part.split_once('=') {
                Some((name, _)) if is_sensitive(name) => format!("{name}={REDACTED}"),
                _ => part.into(),
            };
            query.split('&').map(part).collect::<Vec<_>>().join("&")
        });
        url.set_query(query.as_deref());
        self.text(url.as_str())
    }
}

fn is_sensitive(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace(['-', '_'], "");
    ["authorization", "cookie", "apikey", "token", "secret", "password", "signature"]
        .iter()
        .any(|word| name.contains(word))
        || name == "key"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::TextLines;

    fn field(name: &str, value: Option<&str>, enabled: bool) -> Field {
        Field { name: name.into(), value: value.map(Into::into), enabled, description: String::new() }
    }
    fn get(url: &str) -> RequestContent {
        RequestContent { url: url.into(), ..Default::default() }
    }
    fn json(text: &str) -> Body {
        Body::Text { syntax: TextSyntax::Json, media_type: None, text: TextLines(vec![text.into()]) }
    }
    fn url_of(content: &RequestContent) -> String {
        prepare(content).unwrap().url.into()
    }
    fn message(content: &RequestContent) -> String {
        prepare(content).err().unwrap().to_string()
    }

    #[test]
    fn urls_are_sent_as_typed() {
        assert_eq!(url_of(&get("localhost:3000/a b")), "http://localhost:3000/a%20b");
        let query = vec![
            field("a=b", Some("1&2#3"), true),
            field("off", Some("x"), false),
            field("flag", None, true),
            field("empty", Some(""), true),
            field("done", Some("%20+ä"), true),
        ];
        let content = RequestContent { query, ..get("https://x.test/p#part") };
        assert_eq!(url_of(&content), "https://x.test/p?a%3Db=1%262%233&flag&empty=&done=%20+%C3%A4");
    }

    #[test]
    fn mistakes_are_explained() {
        assert_eq!(message(&get(" ")), "Enter a URL.");
        assert!(message(&get("ftp://x.test")).contains("Use http or https"));
        let headers = vec![field("a b", Some("1"), true)];
        assert!(message(&RequestContent { headers, ..get("x.test") }).contains("“a b”"));
    }

    #[test]
    fn default_headers_can_be_removed_and_replaced() {
        let mut content = RequestContent { body: json("{}"), ..get("https://x.test:8443/a") };
        content.settings.removed_default_headers = vec!["user-agent".into(), "accept".into()];
        content.headers = vec![field("content-type", Some("application/ld+json"), true)];
        let states: Vec<_> = default_headers(&content).into_iter().map(|h| (h.name, h.state)).collect();
        use DefaultHeaderState::*;
        let expected = [
            ("Host", Active),
            ("User-Agent", Removed),
            ("Accept", Active),
            ("Accept-Encoding", Active),
            ("Connection", Active),
            ("Content-Type", Replaced),
            ("Content-Length", Active),
        ];
        assert_eq!(states, expected.map(|(name, state)| (name.to_string(), state)));
        assert_eq!(default_headers(&content)[0].value.as_deref(), Some("x.test:8443"));
        let headers = prepare(&content).unwrap().headers;
        assert_eq!(headers.get_all("content-type").iter().collect::<Vec<_>>(), ["application/ld+json"]);
        assert!(!headers.contains_key("user-agent"));
    }

    #[test]
    fn headers_from_elsewhere_are_listed() {
        let content = RequestContent {
            url: "{{base}}/x".into(),
            headers: vec![field("x-own", Some("1"), true)],
            auth: crate::domain::Auth::Bearer { token: crate::domain::SecretOrText::Text(String::new()) },
            body: json("{{a}}"),
            ..Default::default()
        };
        let headers = vec![field("X-Own", Some("2"), true), field("accept", Some("text/*"), true)];
        let list = added_headers(&Scope { headers, ..Default::default() }, &content, None);
        let find = |name: &str| list.iter().find(|h| h.name == name).cloned().unwrap();
        assert_eq!(find("X-Own").state, DefaultHeaderState::Replaced);
        assert_eq!(find("accept").source, HeaderSource::Project);
        assert!(!list.iter().any(|h| h.name == "Accept"), "the project replaces it");
        assert_eq!(find("Authorization").source, HeaderSource::Authentication);
        assert_eq!((find("Host").value, find("Content-Length").value), (None, None));
    }

    #[test]
    fn forms_are_encoded() {
        let fields = vec![field("a b", Some("ä&="), true), field("off", None, false)];
        let content = RequestContent { body: Body::FormUrlEncoded { fields }, ..get("x.test") };
        assert_eq!(prepare(&content).unwrap().body.unwrap(), b"a+b=%C3%A4%26%3D");
    }

    #[test]
    fn credentials_are_redacted() {
        let redactor = Redactor::new(&["a b&ü/#".into()]);
        let mut headers = HeaderMap::new();
        for (name, value) in [("authorization", "Bearer canary"), ("x-api-key", "canary"), ("accept", "a")] {
            headers.append(name, HeaderValue::from_static(value));
        }
        let values: Vec<_> = redactor.headers(&headers).into_iter().map(|h| h.value).collect();
        assert_eq!(values, ["Bearer [redacted]", "[redacted]", "a"]);
        let url = Url::parse("https://me:canary@x.test/?access_token=canary&q=1").unwrap();
        assert_eq!(redactor.url(&url), "https://me:redacted@x.test/?access_token=[redacted]&q=1");
        // A secret in an ordinary place, in every way a URL may write it.
        let content = RequestContent {
            query: vec![field("q", Some("a b&ü/#"), true)],
            ..get("https://x.test/a b&ü%2F%23/x")
        };
        let url = prepare(&content).unwrap().url;
        assert!(redactor.url(&url).ends_with("?q=[redacted]"));
        assert_eq!(redactor.text("failed for a b&ü/#."), "failed for [redacted].");
    }
}
