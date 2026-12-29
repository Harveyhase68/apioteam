//! Prepares response bodies for display.

use super::super::responses::{self, ResponseInfo};
use crate::Result;
use encoding_rs::{Encoding, UTF_8};
use rusqlite::Connection;
use serde::Serialize;
use ts_rs::TS;
use uuid::Uuid;

/// Larger bodies are shown in part.
const LIMIT: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    Json,
    Text,
    Binary,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct BodyView {
    pub kind: BodyKind,
    /// The body as received; empty for binary data.
    pub text: String,
    /// Indented version, if the body is complete and valid.
    pub formatted: Option<String>,
    /// Only the beginning is shown.
    pub truncated: bool,
}

pub fn view(connection: &Connection, id: Uuid) -> Result<BodyView> {
    let info = responses::get(connection, id)?;
    let data = responses::read_body(connection, id, 0, LIMIT)?;
    Ok(build(&info, &data))
}

fn build(info: &ResponseInfo, data: &[u8]) -> BodyView {
    let truncated = info.body_size > data.len() as i64;
    let media_type = info.content_type.as_deref().unwrap_or_default().to_ascii_lowercase();
    let charset = media_type.split(';').skip(1).find_map(|part| part.trim().strip_prefix("charset="));
    let encoding = charset.and_then(|name| Encoding::for_label(name.trim_matches('"').as_bytes()));
    let (text, _, damaged) = encoding.unwrap_or(UTF_8).decode(data);
    // A cut in the middle of a character is no sign of binary data.
    let cut = truncated && text.trim_end_matches('\u{fffd}').find('\u{fffd}').is_none();
    if text.contains('\0') || (damaged && !cut && encoding.is_none()) {
        return BodyView { kind: BodyKind::Binary, text: String::new(), formatted: None, truncated };
    }
    let essence = media_type.split(';').next().unwrap_or_default().trim();
    let looks_like_json = essence == "application/json"
        || essence.ends_with("+json")
        || text.trim_start().starts_with(['{', '[']);
    let formatted = if looks_like_json && !truncated { format_json(&text) } else { None };
    let kind = if formatted.is_some() || essence.ends_with("json") { BodyKind::Json } else { BodyKind::Text };
    BodyView { kind, text: text.into_owned(), formatted, truncated }
}

/// Indents JSON. Works on the text, so that numbers, duplicate keys and escapes stay as they are.
pub fn format_json(text: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0;
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    let mut chars = text.trim().chars().filter({
        let (mut quoted, mut escaped) = (false, false);
        move |c| {
            let space = !quoted && c.is_ascii_whitespace();
            quoted ^= *c == '"' && !escaped;
            escaped = quoted && *c == '\\' && !escaped;
            !space
        }
    });
    let (mut quoted, mut escaped) = (false, false);
    let mut next = chars.next();
    while let Some(c) = next {
        next = chars.next();
        if quoted {
            out.push(c);
            quoted = c != '"' || escaped;
            escaped = c == '\\' && !escaped;
            continue;
        }
        match c {
            '{' | '[' if matches!(next, Some('}' | ']')) => {
                out.push(c);
                out.extend(next);
                next = chars.next();
            }
            '{' | '[' => {
                depth += 1;
                out.push(c);
                line(&mut out, depth);
            }
            '}' | ']' => {
                depth -= 1;
                line(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                line(&mut out, depth);
            }
            ':' => out.push_str(": "),
            _ => {
                quoted = c == '"';
                out.push(c);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_indented_without_changing_values() {
        let text =
            r#" {"a":[1.0,12345678901234567890, {}, [ ]],"a":"x: \"{,}\\","b\\":"\\","c":{"d" : null}} "#;
        let expected = r#"{
  "a": [
    1.0,
    12345678901234567890,
    {},
    []
  ],
  "a": "x: \"{,}\\",
  "b\\": "\\",
  "c": {
    "d": null
  }
}"#;
        assert_eq!(format_json(text).unwrap(), expected);
        assert_eq!(format_json(expected).unwrap(), expected);
        assert_eq!(format_json("{\"a\":}"), None);
    }
}
