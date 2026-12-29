//! Turns an edited request into exactly what is sent.

use crate::domain::{Body, Field, HeaderEntry, RequestContent, TextSyntax};
use crate::{Error, Result};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Url};
use serde::Serialize;
use ts_rs::TS;

const USER_AGENT: &str = concat!("ApiOTeam/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone)]
pub struct Prepared {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Option<Vec<u8>>,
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
    pub state: DefaultHeaderState,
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

pub fn default_headers(content: &RequestContent) -> Vec<DefaultHeader> {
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
            state: state(name, removable),
        })
        .collect()
}

pub fn prepare(content: &RequestContent) -> Result<Prepared> {
    check_variables(content)?;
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
    Ok(Prepared { method, url: url(content)?, headers, body })
}

fn add_header(headers: &mut HeaderMap, name: &str, value: &str) -> Result<()> {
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

/// Sending `{{name}}` literally by accident would be confusing.
fn check_variables(content: &RequestContent) -> Result<()> {
    let fields = |fields: &[Field]| {
        let mut used = fields.iter().filter(|field| field.enabled);
        used.find_map(|field| {
            variable(&field.name)
                .or_else(|| variable(field.value.as_deref().unwrap_or_default()))
                .map(String::from)
        })
    };
    let body = match &content.body {
        _ if content.settings.literal_body => None,
        Body::Text { text, .. } => text.0.iter().find_map(|line| variable(line)).map(String::from),
        Body::FormUrlEncoded { fields: form } => fields(form),
        _ => None,
    };
    let found = variable(&content.url)
        .map(String::from)
        .or_else(|| fields(&content.query))
        .or_else(|| fields(&content.headers))
        .or(body);
    match found {
        Some(name) => Err(Error::InvalidRequest(format!("The variable “{name}” has no value."))),
        None => Ok(()),
    }
}

/// The name in the first `{{name}}`.
fn variable(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once("{{")?;
    let (name, after) = rest.split_once("}}")?;
    let name = name.trim();
    let valid = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "_-.".contains(c));
    if valid { Some(name) } else { variable(rest).or_else(|| variable(after)) }
}

pub fn host(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    Some(url.port().map_or_else(|| host.into(), |port| format!("{host}:{port}")))
}

/// Headers for display and storage. Credentials never reach the history.
pub fn entries(headers: &HeaderMap, redact: bool) -> Vec<HeaderEntry> {
    let entry = |(name, value): (&HeaderName, &HeaderValue)| {
        let text = std::str::from_utf8(value.as_bytes());
        if redact && is_sensitive(name.as_str()) {
            // The scheme, such as "Bearer", helps when looking for a mistake.
            let scheme = text.ok().filter(|_| name.as_str().ends_with("authorization"));
            let scheme = scheme.and_then(|text| text.split_once(' ')).map(|(scheme, _)| format!("{scheme} "));
            let value = scheme.unwrap_or_default() + "[redacted]";
            return HeaderEntry { name: name.to_string(), value, value_hex: None };
        }
        let value_hex =
            text.is_err().then(|| value.as_bytes().iter().map(|byte| format!("{byte:02x}")).collect());
        HeaderEntry {
            name: name.to_string(),
            value: String::from_utf8_lossy(value.as_bytes()).into_owned(),
            value_hex,
        }
    };
    headers.iter().map(entry).collect()
}

/// The address without passwords and tokens.
pub fn redact_url(url: &Url) -> String {
    let mut url = url.clone();
    if url.password().is_some() {
        let _ = url.set_password(Some("redacted"));
    }
    let query = url.query().map(|query| {
        let part = |part: &str| match part.split_once('=') {
            Some((name, _)) if is_sensitive(name) => format!("{name}=[redacted]"),
            _ => part.into(),
        };
        query.split('&').map(part).collect::<Vec<_>>().join("&")
    });
    url.set_query(query.as_deref());
    url.into()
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
        prepare(content).unwrap_err().to_string()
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
        assert!(message(&get("http://x.test/{{ id }}")).contains("“id”"));
        let headers = vec![field("a b", Some("1"), true)];
        assert!(message(&RequestContent { headers, ..get("x.test") }).contains("“a b”"));
        let mut content = RequestContent { body: json(r#"{"a": "{{b}}"}"#), ..get("x.test") };
        assert!(message(&content).contains("“b”"));
        content.settings.literal_body = true;
        assert!(prepare(&content).is_ok());
        content.body = json(r#"{"a":{"b":{}}}"#);
        content.settings.literal_body = false;
        assert!(prepare(&content).is_ok(), "nested braces are not variables");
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
    fn forms_are_encoded() {
        let fields = vec![field("a b", Some("ä&="), true), field("off", None, false)];
        let content = RequestContent { body: Body::FormUrlEncoded { fields }, ..get("x.test") };
        assert_eq!(prepare(&content).unwrap().body.unwrap(), b"a+b=%C3%A4%26%3D");
    }

    #[test]
    fn credentials_are_redacted() {
        let mut headers = HeaderMap::new();
        for (name, value) in [("authorization", "Bearer canary"), ("x-api-key", "canary"), ("accept", "a")] {
            headers.append(name, HeaderValue::from_static(value));
        }
        let values: Vec<_> = entries(&headers, true).into_iter().map(|h| h.value).collect();
        assert_eq!(values, ["Bearer [redacted]", "[redacted]", "a"]);
        let url = Url::parse("https://me:canary@x.test/?access_token=canary&q=1").unwrap();
        assert_eq!(redact_url(&url), "https://me:redacted@x.test/?access_token=[redacted]&q=1");
    }
}
