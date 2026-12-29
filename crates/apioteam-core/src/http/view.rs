//! Prepares response bodies for display.

use crate::responses::{self, ResponseInfo};
use crate::{Error, Result};
use encoding_rs::{Encoding, UTF_8};
use rusqlite::Connection;
use serde::Serialize;
use ts_rs::TS;
use uuid::Uuid;

/// Larger bodies are shown in parts of this size.
const PART: usize = 1024 * 1024;
/// Up to this size, the whole body is shown and formatted on request.
const WHOLE: usize = 20 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    Json,
    Xml,
    Html,
    Css,
    Javascript,
    Yaml,
    Markdown,
    Text,
    Image,
    Binary,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct BodyView {
    pub kind: BodyKind,
    /// The body as received; empty for images and binary data.
    pub text: String,
    /// Indented version, if everything is shown and it is valid.
    pub formatted: Option<String>,
    /// Where this part starts.
    #[ts(type = "number")]
    pub offset: u64,
    /// Where the next part starts, if there is one.
    #[ts(type = "number | null")]
    pub next: Option<u64>,
    /// A body in parts could also be shown as a whole.
    pub whole_possible: bool,
}

/// The part that starts at `offset`, or everything if `whole` is set.
pub fn view(connection: &Connection, id: Uuid, offset: u64, whole: bool) -> Result<BodyView> {
    let info = responses::get(connection, id)?;
    let size = info.body_size.unsigned_abs();
    let whole_possible = size <= WHOLE as u64;
    let length = if whole && whole_possible { WHOLE } else { PART };
    let head = if offset == 0 { Vec::new() } else { responses::read_body(connection, id, 0, 4096)? };
    let mut data = responses::read_body(connection, id, offset, length)?;
    let mut next = Some(offset + data.len() as u64).filter(|end| *end < size && !data.is_empty());
    let kind = detect(&info, if offset == 0 { &data } else { &head });
    let mut view = BodyView { kind, text: String::new(), formatted: None, offset, next, whole_possible };
    if matches!(kind, BodyKind::Image | BodyKind::Binary) {
        return Ok(view);
    }
    let encoding = encoding(&info, if offset == 0 { &data } else { &head });
    if encoding == UTF_8 && next.is_some() {
        // The next part starts with a whole character.
        let end = data.len() - incomplete_end(&data);
        data.truncate(end);
        next = Some(offset + end as u64);
    }
    let (text, _, _) = encoding.decode(&data);
    if offset == 0 && next.is_none() {
        view.formatted = match kind {
            BodyKind::Json => format_json(&text),
            BodyKind::Xml => format_xml(&text),
            _ => None,
        };
    }
    view.next = next;
    view.text = text.into_owned();
    Ok(view)
}

/// A page made from HTML or Markdown, for an isolated frame.
pub fn page(connection: &Connection, id: Uuid) -> Result<String> {
    let info = responses::get(connection, id)?;
    let data = responses::read_body(connection, id, 0, WHOLE)?;
    let (text, _, _) = encoding(&info, &data).decode(&data);
    match detect(&info, &data) {
        BodyKind::Html => Ok(text.into_owned()),
        BodyKind::Markdown => Ok(markdown(&text)),
        _ => Err(Error::NotFound),
    }
}

/// An image and its media type.
pub fn image(connection: &Connection, id: Uuid) -> Result<(Vec<u8>, &'static str)> {
    let info = responses::get(connection, id)?;
    let data = responses::read_body(connection, id, 0, WHOLE)?;
    let kind = image_type(&info, &data).ok_or(Error::NotFound)?;
    Ok((data, kind))
}

fn markdown(text: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser, html};
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    // HTML inside is shown as text.
    let events = Parser::new_ext(text, options).map(|event| match event {
        Event::Html(html) | Event::InlineHtml(html) => Event::Text(html),
        other => other,
    });
    let mut page = String::from(
        "<!doctype html><meta charset=utf-8><style>body{font:15px/1.6 system-ui,sans-serif;max-width:75ch;margin:1.5em;\
         color:#1d1a22;background:#fff}pre,code{font-family:ui-monospace,monospace;background:#f0eff3}\
         pre{padding:.8em;overflow:auto}table{border-collapse:collapse}td,th{border:1px solid #ccc;padding:.3em .6em}\
         img{max-width:100%}</style>",
    );
    html::push_html(&mut page, events);
    page
}

fn essence(info: &ResponseInfo) -> String {
    let media_type = info.content_type.as_deref().unwrap_or_default();
    media_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
}

/// From the content type; from content and file name if that says little.
fn detect(info: &ResponseInfo, data: &[u8]) -> BodyKind {
    let essence = essence(info);
    if image_type(info, data).is_some() {
        return BodyKind::Image;
    }
    if encoding(info, data) == UTF_8 && !is_text(data) {
        return BodyKind::Binary;
    }
    let known = match essence.as_str() {
        "application/xhtml+xml" | "text/html" => Some(BodyKind::Html),
        "text/css" => Some(BodyKind::Css),
        "text/markdown" | "text/x-markdown" => Some(BodyKind::Markdown),
        kind if kind.ends_with("json") => Some(BodyKind::Json),
        kind if kind.ends_with("xml") => Some(BodyKind::Xml),
        kind if kind.ends_with("yaml") => Some(BodyKind::Yaml),
        kind if kind.ends_with("javascript") || kind.ends_with("ecmascript") => Some(BodyKind::Javascript),
        _ => None,
    };
    if let Some(kind) = known {
        return kind;
    }
    let path = info.sent.url.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    let by_name = match path.rsplit_once('.').map(|(_, ending)| ending) {
        Some("json") => Some(BodyKind::Json),
        Some("yaml" | "yml") => Some(BodyKind::Yaml),
        Some("md" | "markdown") => Some(BodyKind::Markdown),
        Some("js" | "mjs" | "ts") => Some(BodyKind::Javascript),
        Some("css") => Some(BodyKind::Css),
        _ => None,
    };
    let text = String::from_utf8_lossy(&data[..data.len().min(512)]).trim_start().to_ascii_lowercase();
    let control = |byte: &u8| matches!(byte, 1..=8 | 14..=26);
    if let Some(kind) = by_name {
        kind
    } else if !essence.starts_with("text/") && data.iter().any(control) {
        BodyKind::Binary
    } else if text.starts_with("<!doctype html") || text.starts_with("<html") {
        BodyKind::Html
    } else if text.starts_with("<?xml") {
        BodyKind::Xml
    } else if text.starts_with(['{', '[']) {
        BodyKind::Json
    } else {
        BodyKind::Text
    }
}

fn image_type(info: &ResponseInfo, data: &[u8]) -> Option<&'static str> {
    let signatures: [(&[u8], &str); 6] = [
        (b"\x89PNG\r\n\x1a\n", "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"GIF8", "image/gif"),
        (b"BM", "image/bmp"),
        (b"\0\0\x01\0", "image/x-icon"),
        (b"RIFF", "image/webp"),
    ];
    let essence = essence(info);
    if essence == "image/svg+xml" {
        return Some("image/svg+xml");
    }
    if data.get(4..12) == Some(b"ftypavif") {
        return Some("image/avif");
    }
    let (signature, kind) = signatures.into_iter().find(|(signature, _)| data.starts_with(signature))?;
    // Short signatures alone could be something else.
    let certain = signature.len() > 2 && (*signature != *b"RIFF" || data.get(8..12) == Some(b"WEBP"));
    (certain || essence.starts_with("image/")).then_some(kind)
}

fn encoding(info: &ResponseInfo, data: &[u8]) -> &'static Encoding {
    if let Some((encoding, _)) = Encoding::for_bom(data) {
        return encoding;
    }
    let media_type = info.content_type.as_deref().unwrap_or_default().to_ascii_lowercase();
    let charset = media_type.split(';').skip(1).find_map(|part| part.trim().strip_prefix("charset="));
    charset.and_then(|name| Encoding::for_label(name.trim_matches('"').as_bytes())).unwrap_or(UTF_8)
}

fn is_text(data: &[u8]) -> bool {
    let whole = &data[..data.len() - incomplete_end(data)];
    std::str::from_utf8(whole).is_ok_and(|text| !text.contains('\0'))
}

/// How many bytes at the end belong to a UTF-8 character that is cut off.
fn incomplete_end(data: &[u8]) -> usize {
    for back in 1..=data.len().min(3) {
        let byte = data[data.len() - back];
        if byte & 0b1100_0000 != 0b1000_0000 {
            let needed = match byte {
                0xC0..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF7 => 4,
                _ => 1,
            };
            return if needed > back { back } else { 0 };
        }
    }
    0
}

/// Indents XML. Elements that contain text stay on one line, because space
/// could mean something there.
pub fn format_xml(text: &str) -> Option<String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    let mut out = String::with_capacity(text.len() * 2);
    // For every open element: whether it contains text.
    let mut open: Vec<bool> = Vec::new();
    // Nothing is indented inside of an element with text.
    let mut previous_opened = false;
    let mut position = 0;
    loop {
        let event = reader.read_event().ok()?;
        let end = usize::try_from(reader.buffer_position()).ok()?;
        let source = text.get(position..end)?;
        position = end;
        let mixed = open.iter().any(|has_text| *has_text);
        let line = |out: &mut String, depth: usize| {
            if !mixed && !out.is_empty() {
                out.push('\n');
                out.extend(std::iter::repeat_n("  ", depth));
            }
        };
        match event {
            Event::Eof => break,
            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) => {
                if source.trim().is_empty() && !mixed {
                    continue;
                }
                if let Some(has_text) = open.last_mut() {
                    *has_text = true;
                }
                out.push_str(source);
            }
            Event::End(_) => {
                let has_text = open.pop()?;
                if !has_text && !previous_opened {
                    line(&mut out, open.len());
                }
                out.push_str(source);
            }
            Event::Start(_) => {
                line(&mut out, open.len());
                out.push_str(source);
                open.push(false);
                previous_opened = true;
                continue;
            }
            _ => {
                line(&mut out, open.len());
                out.push_str(source);
            }
        }
        previous_opened = false;
    }
    (open.is_empty() && out.contains('<')).then_some(out)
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
    use crate::domain::{Outcome, SentRequest, Timing};

    fn info(content_type: Option<&str>, url: &str) -> ResponseInfo {
        ResponseInfo {
            id: Uuid::nil(),
            request_id: Uuid::nil(),
            name: None,
            outcome: Outcome::Completed,
            error: None,
            status: Some(200),
            http_version: None,
            sent: SentRequest {
                method: "GET".into(),
                url: url.into(),
                headers: Vec::new(),
                redirects: Vec::new(),
            },
            headers: Vec::new(),
            content_type: content_type.map(Into::into),
            wire_size: 0,
            body_size: 0,
            timing: Timing { total_us: 0, first_byte_us: None },
            received_at: 0,
        }
    }

    #[test]
    fn kinds_are_detected() {
        let cases: [(Option<&str>, &str, &[u8], BodyKind); 15] = [
            (Some("application/problem+json"), "", b"{}", BodyKind::Json),
            (Some("text/html; charset=utf-8"), "", b"<p>", BodyKind::Html),
            (Some("application/atom+xml"), "", b"<a/>", BodyKind::Xml),
            (Some("text/plain"), "https://x.test/README.md?raw=1", b"# A", BodyKind::Markdown),
            (Some("text/plain"), "https://x.test/a.yml", b"a: 1", BodyKind::Yaml),
            (None, "", b" [1]", BodyKind::Json),
            (None, "", b"<!DOCTYPE html>", BodyKind::Html),
            (Some("text/plain"), "", b"hello", BodyKind::Text),
            (Some("text/plain"), "", b"a\0b", BodyKind::Binary),
            (Some("application/octet-stream"), "", b"\x89PNG\r\n\x1a\nx", BodyKind::Image),
            (Some("text/plain"), "", b"BMW is a car maker", BodyKind::Text),
            (Some("image/svg+xml"), "", b"<svg/>", BodyKind::Image),
            (Some("application/octet-stream"), "", b"\x07\x07", BodyKind::Binary),
            (Some("text/plain"), "", b"\x07 bell", BodyKind::Text),
            // Cut in the middle of a character.
            (Some("text/plain"), "", "aaa€".as_bytes().split_last().unwrap().1, BodyKind::Text),
        ];
        for (content_type, url, data, expected) in cases {
            assert_eq!(detect(&info(content_type, url), data), expected, "{content_type:?} {url}");
        }
    }

    #[test]
    fn xml_is_indented_without_changing_text() {
        let text = "<?xml version=\"1.0\"?><a x='1'><b>one &amp; <i>two</i> </b>\n<c/><d></d><!-- n --><e><![CDATA[ < ]]></e></a>";
        let expected = "<?xml version=\"1.0\"?>\n<a x='1'>\n  <b>one &amp; <i>two</i> </b>\n  <c/>\n  <d></d>\n  <!-- n -->\n  <e><![CDATA[ < ]]></e>\n</a>";
        assert_eq!(format_xml(text).unwrap(), expected);
        assert_eq!(format_xml(expected).unwrap(), expected);
        assert_eq!(format_xml("<a><b></a>"), None);
        assert_eq!(format_xml("<a>"), None);
    }

    #[test]
    fn markdown_does_not_let_html_through() {
        let page = markdown("# Hi\n\n<script>alert(1)</script>\n\nx <img src=x onerror=alert(1)>");
        assert!(page.contains("<h1>Hi</h1>") && page.contains("&lt;script&gt;"));
        assert!(!page.contains("<script") && !page.contains("<img src=x"));
    }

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
