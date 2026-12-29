//! Turns a cURL command into a request, as copied from documentation or from
//! the developer tools of a browser.

use super::{collection, missing_file, project, request};
use crate::domain::{Auth, Body, Field, Part, PartContent, RequestContent, SecretOrText, TextSyntax};
use crate::http::split_url;
use crate::library::Object;
use crate::repository::Bundle;
use crate::{Error, Result};
use base64::Engine;
use uuid::Uuid;

pub(crate) fn parse(command: &str, target: Option<Uuid>) -> Result<Bundle> {
    let mut notes = Vec::new();
    let content = parse_command(command, &mut notes)?;
    let path = content.url.split("://").last().unwrap_or_default();
    let name = path.trim_end_matches('/').rsplit('/').next().filter(|name| !name.is_empty());
    let name = name.unwrap_or("Imported request").to_owned();
    let mut bundle = Bundle { foreign: true, notes, ..Bundle::default() };
    let parent = match target {
        Some(target) => target,
        None => {
            let project = project("Imported");
            let collection = collection(project.meta.id, "cURL");
            let id = collection.meta.id;
            bundle.objects.extend([Object::Project(project), Object::Collection(collection)]);
            id
        }
    };
    bundle.objects.push(Object::Request(request(parent, &name, content)));
    Ok(bundle)
}

fn invalid(text: impl Into<String>) -> Error {
    Error::InvalidRequest(text.into())
}

fn parse_command(command: &str, notes: &mut Vec<String>) -> Result<RequestContent> {
    let words = split_words(command)?;
    let mut words = words.into_iter();
    let program = words.next().unwrap_or_default();
    let program = program.rsplit(['/', '\\']).next().unwrap_or_default();
    if !matches!(program, "curl" | "curl.exe") {
        return Err(invalid("This is not a cURL command. It has to begin with “curl”."));
    }
    let mut content = RequestContent::default();
    let mut method = None;
    let mut url = None;
    let mut data: Vec<String> = Vec::new();
    let mut parts = Vec::new();
    let mut upload = None;
    let (mut as_query, mut json, mut head) = (false, false, false);
    let mut unknown = Vec::new();
    let mut words = words.by_ref().peekable();
    while let Some(word) = words.next() {
        let (option, attached) = split_option(&word);
        let Some(option) = option else {
            if url.replace(word).is_some() {
                return Err(invalid("The command contains more than one address. Import them one by one."));
            }
            continue;
        };
        let mut value = || {
            attached
                .clone()
                .or_else(|| words.next())
                .ok_or_else(|| invalid(format!("The option {option} needs a value.")))
        };
        match option.as_str() {
            "-X" | "--request" => method = Some(value()?),
            "--url" => url = Some(value()?),
            "-H" | "--header" => {
                let header = value()?;
                let (name, text) = header.split_once(':').unwrap_or((header.trim_end_matches(';'), ""));
                content.headers.push(field(name.trim(), text.trim()));
            }
            "-A" | "--user-agent" => content.headers.push(field("User-Agent", &value()?)),
            "-e" | "--referer" => content.headers.push(field("Referer", &value()?)),
            "-b" | "--cookie" => {
                let cookie = value()?;
                if cookie.contains('=') {
                    content.headers.push(field("Cookie", &cookie));
                } else {
                    notes.push(format!("Cookies from the file {cookie} were not imported."));
                }
            }
            "-d" | "--data" | "--data-ascii" | "--data-binary" => {
                let text = value()?;
                match text.strip_prefix('@') {
                    Some(file) => upload = Some(file.to_owned()),
                    None => data.push(text),
                }
            }
            "--data-raw" => data.push(value()?),
            "--json" => {
                json = true;
                data.push(value()?);
            }
            "--data-urlencode" => data.push(url_encoded(&value()?)),
            "-F" | "--form" | "--form-string" => {
                let text = value()?;
                let (name, text) =
                    text.split_once('=').ok_or_else(|| invalid("A form field needs a “=”."))?;
                parts.push(part(name, text, option == "--form-string"));
            }
            "-T" | "--upload-file" => {
                upload = Some(value()?);
                method.get_or_insert_with(|| "PUT".into());
            }
            "-u" | "--user" => {
                let user = value()?;
                let (username, password) = user.split_once(':').unwrap_or((&user, ""));
                content.auth =
                    Auth::Basic { username: username.into(), password: SecretOrText::Text(password.into()) };
            }
            "--oauth2-bearer" => content.auth = Auth::Bearer { token: SecretOrText::Text(value()?) },
            "-G" | "--get" => as_query = true,
            "-I" | "--head" => head = true,
            "-k" | "--insecure" => content.settings.verify_tls = Some(false),
            "-L" | "--location" => content.settings.follow_redirects = Some(true),
            "-m" | "--max-time" => {
                let seconds: f64 =
                    value()?.parse().map_err(|_| invalid("The time limit is not a number."))?;
                content.settings.timeout_ms = Some((seconds.max(0.0) * 1000.0) as u64);
            }
            // No influence on the request, or always the case.
            "--compressed" | "-s" | "--silent" | "-S" | "--show-error" | "-v" | "--verbose" | "-i"
            | "--include" | "-f" | "--fail" | "-g" | "--globoff" | "-#" | "--progress-bar" | "-N"
            | "--no-buffer" | "-O" | "--remote-name" | "-J" => {}
            "-o" | "--output" | "-w" | "--write-out" | "-c" | "--cookie-jar" | "-D" | "--dump-header" => {
                value()?;
            }
            "-x" | "--proxy" | "-E" | "--cert" | "--key" | "--cacert" | "--resolve" | "--connect-timeout"
            | "--retry" => {
                value()?;
                unknown.push(option);
            }
            _ => unknown.push(option),
        }
    }
    if !unknown.is_empty() {
        notes.push(format!("Ignored options: {}.", unknown.join(", ")));
    }
    let url = url.ok_or_else(|| invalid("The command contains no address."))?;
    let url = if url.contains("://") || url.starts_with("{{") { url } else { format!("http://{url}") };
    let (address, query) = split_url(&url);
    content.url = address;
    content.query = query;

    let text = data.join("&");
    let has_body = !data.is_empty() || !parts.is_empty() || upload.is_some();
    if as_query {
        content.query.extend(split_url(&format!("x?{text}")).1);
    } else if !parts.is_empty() {
        content.body = Body::Multipart { parts };
    } else if let Some(file) = upload {
        content.body = Body::Binary { file: missing_file(&file, None) };
    } else if !data.is_empty() {
        content.body = text_body(&mut content.headers, text, json);
    }
    // cURL states the default itself; ours would come from the method.
    let default = if head {
        "HEAD"
    } else if has_body && !as_query {
        "POST"
    } else {
        "GET"
    };
    content.method = method.unwrap_or_else(|| default.into());
    basic_from_header(&mut content);
    Ok(content)
}

/// The type is a property of the body here, so its header is not needed.
fn text_body(headers: &mut Vec<Field>, text: String, json: bool) -> Body {
    let position = headers.iter().position(|header| header.name.eq_ignore_ascii_case("content-type"));
    let media_type = position.and_then(|index| headers[index].value.clone());
    let essence = media_type.as_deref().unwrap_or_default().split(';').next().unwrap_or_default().trim();
    let essence = essence.to_ascii_lowercase();
    if let Some(index) = position {
        headers.remove(index);
    }
    let is_form = essence == "application/x-www-form-urlencoded" || essence.is_empty() && !json;
    if is_form && !text.trim_start().starts_with(['{', '[', '<']) {
        return Body::FormUrlEncoded { fields: decoded_form(&text) };
    }
    let syntax = if json || essence.ends_with("json") || essence.is_empty() || is_form {
        TextSyntax::Json
    } else if essence.ends_with("xml") {
        TextSyntax::Xml
    } else if essence == "text/plain" {
        TextSyntax::Text
    } else {
        TextSyntax::Raw
    };
    // What was sent decides, even if it is unusual for the content.
    let media_type = media_type.or_else(|| is_form.then(|| "application/x-www-form-urlencoded".into()));
    let media_type = media_type.filter(|kind| kind != "application/json");
    Body::Text { syntax, media_type, text: text.replace("\r\n", "\n").as_str().into() }
}

fn decoded_form(text: &str) -> Vec<Field> {
    let decode = |text: &str| {
        reqwest::Url::parse(&format!("form:?x={text}"))
            .ok()
            .and_then(|url| url.query_pairs().next().map(|(_, value)| value.into_owned()))
            .unwrap_or_else(|| text.to_owned())
    };
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            field(&decode(name), &decode(value))
        })
        .collect()
}

/// "Authorization" becomes a real authentication, whose secret is encrypted.
pub(super) fn basic_from_header(content: &mut RequestContent) {
    let position =
        content.headers.iter().position(|header| header.name.eq_ignore_ascii_case("authorization"));
    let (Some(index), Auth::None) = (position, &content.auth) else { return };
    let value = content.headers[index].value.clone().unwrap_or_default();
    let auth = match value.split_once(' ') {
        Some((scheme, token)) if scheme.eq_ignore_ascii_case("bearer") => {
            Some(Auth::Bearer { token: SecretOrText::Text(token.trim().into()) })
        }
        Some((scheme, encoded)) if scheme.eq_ignore_ascii_case("basic") => {
            let decoded = base64::engine::general_purpose::STANDARD.decode(encoded.trim()).ok();
            let text = decoded.and_then(|bytes| String::from_utf8(bytes).ok());
            text.and_then(|text| {
                let (username, password) = text.split_once(':')?;
                let password = SecretOrText::Text(password.into());
                Some(Auth::Basic { username: username.into(), password })
            })
        }
        _ => None,
    };
    if let Some(auth) = auth {
        content.auth = auth;
        content.headers.remove(index);
    }
}

fn field(name: &str, value: &str) -> Field {
    Field { name: name.into(), value: Some(value.into()), enabled: true, description: String::new() }
}

fn url_encoded(text: &str) -> String {
    let encode = |text: &str| -> String {
        let mut url = reqwest::Url::parse("form:").expect("constant");
        url.query_pairs_mut().append_key_only(text);
        url.query().unwrap_or_default().to_owned()
    };
    match text.split_once('=') {
        Some(("", value)) => encode(value),
        Some((name, value)) => format!("{name}={}", encode(value)),
        None => encode(text),
    }
}

fn part(name: &str, text: &str, literal: bool) -> Part {
    let content = match text.strip_prefix('@').filter(|_| !literal) {
        Some(file) => {
            let mut options = file.split(';');
            let path = options.next().unwrap_or_default().trim_matches('"');
            let media_type = options.find_map(|option| option.trim().strip_prefix("type=").map(Into::into));
            PartContent::File { file: missing_file(path, media_type) }
        }
        None => PartContent::Text { value: text.into() },
    };
    Part { name: name.into(), enabled: true, content }
}

/// `-XPOST`, `--request=POST` and combined flags such as `-sL`.
fn split_option(word: &str) -> (Option<String>, Option<String>) {
    if !word.starts_with('-') || word == "-" {
        return (None, None);
    }
    if word.starts_with("--") {
        return match word.split_once('=') {
            Some((option, value)) => (Some(option.into()), Some(value.into())),
            None => (Some(word.into()), None),
        };
    }
    let mut end = 2;
    while !word.is_char_boundary(end.min(word.len())) {
        end += 1;
    }
    let (option, rest) = word.split_at(end.min(word.len()));
    let takes_value = "XHAebdFTumowcDxE".contains(&option[1..]);
    if rest.is_empty() {
        (Some(option.into()), None)
    } else if takes_value {
        (Some(option.into()), Some(rest.into()))
    } else {
        (Some(word.into()), None)
    }
}

/// Splits like a POSIX shell. Also understands `^` of the Windows command line.
fn split_words(text: &str) -> Result<Vec<String>> {
    let text = text.trim().trim_start_matches("$ ");
    let windows = text.contains("^\"") || text.contains("^\n") || text.contains("^\r\n");
    let unescaped;
    let text = if windows {
        unescaped = remove_carets(text);
        &unescaped
    } else {
        text
    };
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = text.chars().peekable();
    let unfinished = || invalid("A quotation mark is missing at the end of the command.");
    while let Some(c) = chars.next() {
        match c {
            '\'' if !windows => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or_else(unfinished)? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                ansi_string(&mut chars, word.get_or_insert_default()).ok_or_else(unfinished)?;
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or_else(unfinished)? {
                        '"' => break,
                        '\\' => match chars.next().ok_or_else(unfinished)? {
                            '\n' => {}
                            c @ ('"' | '\\' | '$' | '`') => word.push(c),
                            c => word.extend(['\\', c]),
                        },
                        c => word.push(c),
                    }
                }
            }
            '\\' if !windows => match chars.next() {
                Some('\r') => drop(chars.next_if_eq(&'\n')),
                Some('\n') | None => {}
                Some(c) => word.get_or_insert_default().push(c),
            },
            c if c.is_whitespace() => words.extend(word.take()),
            // Another command, or output to somewhere else.
            '|' | ';' | '>' | '&' if word.is_none() => break,
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    // Combined flags such as -sL are independent of each other.
    let mut result = Vec::new();
    for word in words {
        let flags = word.strip_prefix('-').filter(|flags| flags.len() > 1);
        match flags {
            Some(flags) if flags.chars().all(|c| "sSkLvifgIGN".contains(c)) => {
                result.extend(flags.chars().map(|c| format!("-{c}")));
            }
            _ => result.push(word),
        }
    }
    Ok(result)
}

fn remove_carets(text: &str) -> String {
    let mut result = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '^' {
            result.push(c);
            continue;
        }
        match chars.next() {
            Some('\r') => {
                chars.next_if_eq(&'\n');
                // An escaped line break inside of text is followed by a second one.
                if chars.peek().is_some_and(|c| matches!(c, '\r' | '\n')) {
                    chars.next_if_eq(&'\r');
                    chars.next_if_eq(&'\n');
                    result.push('\n');
                }
            }
            Some('\n') => {
                if chars.next_if_eq(&'\n').is_some() {
                    result.push('\n');
                }
            }
            Some(c) => result.push(c),
            None => {}
        }
    }
    result
}

/// `$'...'` of Bash.
fn ansi_string(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, word: &mut String) -> Option<()> {
    loop {
        match chars.next()? {
            '\'' => return Some(()),
            '\\' => {
                let c = chars.next()?;
                let digits = match c {
                    'u' => 4,
                    'x' => 2,
                    _ => 0,
                };
                if digits > 0 {
                    let mut code = 0;
                    for _ in 0..digits {
                        let Some(digit) = chars.peek().and_then(|c| c.to_digit(16)) else { break };
                        code = code * 16 + digit;
                        chars.next();
                    }
                    word.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                } else {
                    word.push(match c {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        c => c,
                    });
                }
            }
            c => word.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(command: &str) -> RequestContent {
        parse_command(command, &mut Vec::new()).unwrap()
    }

    #[test]
    fn commands_from_documentation() {
        let content = run(
            "curl -X POST https://api.test/v1/orders?dry=1 \\\n  -H 'Accept: application/json' \\\n  \
                           -H \"Authorization: Bearer abc\" -H 'Content-Type: application/json' -d '{\"a\": \"it'\\''s\"}'",
        );
        assert_eq!((content.method.as_str(), content.url.as_str()), ("POST", "https://api.test/v1/orders"));
        assert_eq!(content.query, [field("dry", "1")]);
        assert_eq!(content.headers, [field("Accept", "application/json")]);
        assert_eq!(content.auth, Auth::Bearer { token: SecretOrText::Text("abc".into()) });
        let text = "{\"a\": \"it's\"}".into();
        assert_eq!(content.body, Body::Text { syntax: TextSyntax::Json, media_type: None, text });
    }

    #[test]
    fn forms_files_and_flags() {
        let content = run("curl -skL -u me:pw -d a=1 --data-urlencode 'b=x &y' example.com");
        assert_eq!((content.method.as_str(), content.url.as_str()), ("POST", "http://example.com"));
        assert_eq!(content.body, Body::FormUrlEncoded { fields: vec![field("a", "1"), field("b", "x &y")] });
        assert_eq!(
            (content.settings.verify_tls, content.settings.follow_redirects),
            (Some(false), Some(true))
        );
        let password = SecretOrText::Text("pw".into());
        assert_eq!(content.auth, Auth::Basic { username: "me".into(), password });

        let content = run("curl -F 'f=@/tmp/a.png;type=image/png' -F note=hi https://x.test");
        let Body::Multipart { parts } = content.body else { panic!() };
        let PartContent::File { file } = &parts[0].content else { panic!() };
        assert_eq!((file.file_name.as_str(), file.media_type.as_deref()), ("a.png", Some("image/png")));

        let content = run("curl -G https://x.test/s -d q=1 -d r=2");
        assert_eq!((content.method.as_str(), content.query.len(), content.body), ("GET", 2, Body::None));
        assert_eq!(run("curl -XDELETE https://x.test/1").method, "DELETE");
        assert_eq!(run("curl -I https://x.test").method, "HEAD");
    }

    #[test]
    fn commands_from_browsers() {
        let bash = run(
            "curl 'https://x.test/a' --data-raw $'{\"t\":\"caf\\u00e9\\n\"}' -H 'content-type: application/json' --compressed",
        );
        let cmd = run(
            "curl ^\"https://x.test/a^\" ^\n  -H ^\"content-type: application/json^\" ^\n  --data-raw ^\"^{^\\^\"t^\\^\":1^}^\"",
        );
        let text = |content: RequestContent| match content.body {
            Body::Text { text, .. } => text.to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(text(bash), "{\"t\":\"café\n\"}");
        assert_eq!(text(cmd), "{\"t\":1}");
    }

    #[test]
    fn broken_commands_are_explained() {
        for command in ["wget x", "curl", "curl 'x", "curl a b", "curl x -H"] {
            assert!(parse_command(command, &mut Vec::new()).is_err(), "{command}");
        }
        let mut notes = Vec::new();
        parse_command("curl --proxy p:1 --weird https://x.test | jq .", &mut notes).unwrap();
        assert_eq!(notes, ["Ignored options: --proxy, --weird."]);
    }
}
