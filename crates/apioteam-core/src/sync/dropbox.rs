//! Dropbox over its HTTP interface. The application only sees a folder of its own.

use super::files::{Condition, FileStore};
use super::provider::*;
use super::web::{Web, attempt, copy, safe_address};
use crate::domain::now;
use crate::http::oauth2::{Failure, ask_browser, post};
use crate::http::{Http, SignInStep};
use async_trait::async_trait;
use reqwest::{Body, Method, Response, StatusCode, Url, header};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc2822;

/// Public by design: it names the application and gives no access.
const APP_KEY: &str = "pwcfnany5pt1hiy";
const SCOPES: &str = "files.metadata.read files.content.read files.content.write";
/// Part of the address that is registered at Dropbox.
const PORT: u16 = 47813;
/// More needs another interface of Dropbox.
const MAX_FILE_SIZE: u64 = 150_000_000;
/// How often something is repeated that Dropbox did not accept because it is busy.
const ATTEMPTS: u32 = 6;
const LONGEST_WAIT: Duration = Duration::from_secs(30);

struct Addresses {
    sign_in: Url,
    api: Url,
    content: Url,
    port: u16,
}

#[cfg(test)]
thread_local! {
    /// Tests run on one thread each.
    pub static TEST_SERVER: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn addresses() -> Result<Addresses> {
    #[cfg(test)]
    if let Some(server) = TEST_SERVER.with_borrow(Clone::clone) {
        let url = safe_address(&server)?;
        return Ok(Addresses { sign_in: url.clone(), api: url.clone(), content: url, port: 0 });
    }
    Ok(Addresses {
        sign_in: safe_address("https://www.dropbox.com")?,
        api: safe_address("https://api.dropboxapi.com")?,
        content: safe_address("https://content.dropboxapi.com")?,
        port: PORT,
    })
}

fn at(base: &Url, path: &str) -> Url {
    let mut url = base.clone();
    url.set_path(path);
    url
}

/// What stays after a sign-in. The token is a secret.
pub struct Account {
    pub id: String,
    pub refresh_token: String,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: i64,
    account_id: Option<String>,
}

/// Lets the user sign in in the browser.
pub async fn sign_in(http: &Http, show: impl Fn(SignInStep) + Send) -> crate::Result<Account> {
    let addresses = addresses()?;
    let mut page = at(&addresses.sign_in, "/oauth2/authorize");
    page.query_pairs_mut().extend_pairs([
        ("client_id", APP_KEY),
        ("scope", SCOPES),
        // Otherwise the user has to sign in again every few hours.
        ("token_access_type", "offline"),
    ]);
    let answer = ask_browser(page, "localhost", addresses.port, show).await?;
    let mut form = answer.form().to_vec();
    form.push(("client_id", APP_KEY));
    let tokens: Tokens = post(&http.client(true)?, &at(&addresses.api, "/oauth2/token"), &form, None).await?;
    match (tokens.account_id, tokens.refresh_token) {
        (Some(id), Some(refresh_token)) => Ok(Account { id, refresh_token }),
        _ => Err(ProviderError::Unexpected("an incomplete answer".into()).into()),
    }
}

struct Access {
    token: String,
    /// Seconds since the Unix epoch.
    expires_at: i64,
}

pub struct Dropbox {
    web: Web,
    client: reqwest::Client,
    addresses: Addresses,
    refresh_token: String,
    access: tokio::sync::Mutex<Option<Access>>,
    /// How far the clock of Dropbox is ahead of ours.
    ahead: Mutex<time::Duration>,
}

/// An answer that belongs to the operation, like a file that does not exist.
struct Refusal(Value);

impl Refusal {
    /// Dropbox nests the reasons, for example `path`, `conflict` and `file`.
    fn has(&self, tag: &str) -> bool {
        fn find(value: &Value, tag: &str) -> bool {
            match value {
                Value::Object(fields) => {
                    fields.get(".tag").is_some_and(|found| found == tag)
                        || fields.values().any(|value| find(value, tag))
                }
                _ => false,
            }
        }
        self.0.get("error").is_some_and(|error| find(error, tag))
    }

    fn into_error(self) -> ProviderError {
        if self.has("insufficient_space") {
            return ProviderError::QuotaExceeded;
        }
        let summary = self.0.get("error_summary").and_then(Value::as_str).unwrap_or("no reason given");
        ProviderError::Unexpected(summary.chars().take(200).collect())
    }
}

/// Headers can only contain ASCII, so everything else is written as JSON allows it.
fn header_json(value: &Value) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for unit in value.to_string().encode_utf16() {
        match u8::try_from(unit) {
            Ok(byte @ 0x20..=0x7e) => text.push(byte.into()),
            _ => drop(write!(text, "\\u{unit:04x}")),
        }
    }
    text
}

fn full(path: &RepoPath) -> String {
    format!("/{path}")
}

fn revision(file: &Value) -> Result<Version> {
    let text = file.get("rev").and_then(Value::as_str);
    text.map(|text| Version(text.into()))
        .ok_or_else(|| ProviderError::Unexpected("an incomplete answer".into()))
}

impl Dropbox {
    pub fn new(refresh_token: String) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent("ApiOTeam")
            .build()
            .map_err(|error| ProviderError::Unexpected(error.to_string()))?;
        Ok(Self {
            web: Web::new()?,
            client,
            addresses: addresses()?,
            refresh_token,
            access: tokio::sync::Mutex::default(),
            ahead: Mutex::default(),
        })
    }

    async fn token(&self) -> Result<String> {
        let mut access = self.access.lock().await;
        let time = now().unix_timestamp();
        if let Some(access) = access.as_ref().filter(|access| access.expires_at > time + 60) {
            return Ok(access.token.clone());
        }
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", &*self.refresh_token),
            ("client_id", APP_KEY),
        ];
        let answer =
            post::<Tokens>(&self.client, &at(&self.addresses.api, "/oauth2/token"), &form, None).await;
        let tokens = answer.map_err(|failure| match failure {
            Failure::Refused { code, .. } if code == "invalid_grant" => ProviderError::SignedOut("Dropbox"),
            Failure::Refused { code, text } => ProviderError::Unexpected(format!("{text} ({code})")),
            Failure::Other(text) => ProviderError::Network(text),
        })?;
        *access = Some(Access { token: tokens.access_token.clone(), expires_at: time + tokens.expires_in });
        Ok(tokens.access_token)
    }

    /// Ends the sign-in at Dropbox as well.
    pub async fn sign_out(&self) -> Result<()> {
        let token = self.token().await?;
        let url = at(&self.addresses.api, "/2/auth/token/revoke");
        attempt(self.web.reading(Method::POST, url).bearer_auth(token)).await?;
        Ok(())
    }

    /// Asks for something without contents in either direction.
    async fn call(&self, path: &str, argument: &Value) -> Result<std::result::Result<Value, Refusal>> {
        let send = |token: String| async move {
            let url = at(&self.addresses.api, path);
            attempt(self.web.reading(Method::POST, url).bearer_auth(token).json(argument)).await
        };
        self.answer(send).await
    }

    /// Reads or writes the contents of a file.
    async fn transfer(
        &self,
        path: &str,
        argument: &Value,
        payload: Option<&Contents>,
    ) -> Result<std::result::Result<Response, Refusal>> {
        let argument = &header_json(argument);
        self.accepted(|token| async move {
            let url = at(&self.addresses.content, path);
            let request = match payload {
                None => self.web.reading(Method::POST, url),
                Some(contents) => {
                    let (body, size) = match contents {
                        Contents::Bytes(bytes) => (Body::from(bytes.to_vec()), bytes.len() as u64),
                        Contents::File(path) => {
                            let file = tokio::fs::File::open(&***path).await?;
                            let size = file.metadata().await?.len();
                            (Body::wrap_stream(tokio_util::io::ReaderStream::new(file)), size)
                        }
                    };
                    self.web
                        .writing(Method::POST, url)
                        .header(header::CONTENT_TYPE, "application/octet-stream")
                        .header(header::CONTENT_LENGTH, size)
                        .body(body)
                }
            };
            attempt(request.bearer_auth(token).header("Dropbox-API-Arg", argument)).await
        })
        .await
    }

    async fn answer<F: Future<Output = Result<Response>> + Send>(
        &self,
        send: impl Fn(String) -> F + Send + Sync,
    ) -> Result<std::result::Result<Value, Refusal>> {
        Ok(match self.accepted(send).await? {
            Ok(response) => Ok(response.json().await.map_err(super::web::network)?),
            Err(refusal) => Err(refusal),
        })
    }

    /// Sends until Dropbox accepts it. Only what was certainly not done is repeated.
    async fn accepted<F: Future<Output = Result<Response>> + Send>(
        &self,
        send: impl Fn(String) -> F + Send + Sync,
    ) -> Result<std::result::Result<Response, Refusal>> {
        let mut count = 0;
        loop {
            count += 1;
            let response = send(self.token().await?).await?;
            self.set_clock(&response);
            let status = response.status();
            if status.is_success() {
                return Ok(Ok(response));
            }
            let wait = response.headers().get(header::RETRY_AFTER);
            let wait = wait.and_then(|value| value.to_str().ok()?.parse().ok()).map(Duration::from_secs);
            let body = response.text().await.unwrap_or_default();
            let refusal = Refusal(serde_json::from_str(&body).unwrap_or_default());
            match status {
                StatusCode::UNAUTHORIZED if refusal.has("expired_access_token") && count == 1 => {
                    *self.access.lock().await = None;
                    continue;
                }
                StatusCode::UNAUTHORIZED if refusal.has("missing_scope") => {
                    let text = "ApiOTeam was not allowed to read and write files. Sign in again";
                    return Err(ProviderError::Forbidden(text.into()));
                }
                StatusCode::UNAUTHORIZED => return Err(ProviderError::SignedOut("Dropbox")),
                StatusCode::TOO_MANY_REQUESTS => {}
                StatusCode::CONFLICT if refusal.has("too_many_write_operations") => {}
                StatusCode::CONFLICT => return Ok(Err(refusal)),
                StatusCode::FORBIDDEN => {
                    return Err(ProviderError::Forbidden(
                        "Dropbox does not allow this for your account".into(),
                    ));
                }
                _ => {
                    return Err(ProviderError::Unexpected(format!("Dropbox answered with status {status}")));
                }
            }
            let pause = wait.unwrap_or(Duration::from_secs(1));
            if count == ATTEMPTS || pause > LONGEST_WAIT {
                return Err(ProviderError::RateLimited { retry_after: wait });
            }
            tokio::time::sleep(pause).await;
        }
    }

    fn set_clock(&self, response: &Response) {
        let date = response.headers().get(header::DATE).and_then(|date| date.to_str().ok());
        if let Some(date) = date.and_then(|date| OffsetDateTime::parse(date, &Rfc2822).ok()) {
            *self.ahead.lock().unwrap_or_else(PoisonError::into_inner) = date - now();
        }
    }
}

#[async_trait]
impl FileStore for Dropbox {
    fn exclusive(&self) -> bool {
        true
    }

    fn max_file_size(&self) -> Option<u64> {
        Some(MAX_FILE_SIZE)
    }

    fn now(&self) -> OffsetDateTime {
        now() + *self.ahead.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn list(&self) -> Result<Vec<RemoteEntry>> {
        let first = json!({ "path": "", "recursive": true, "limit": 2000 });
        let mut page = self.call("/2/files/list_folder", &first).await?.map_err(Refusal::into_error)?;
        let mut entries = Vec::new();
        loop {
            let incomplete = || ProviderError::Unexpected("an incomplete answer".into());
            for item in page.get("entries").and_then(Value::as_array).ok_or_else(incomplete)? {
                if item.get(".tag").is_none_or(|tag| tag != "file") {
                    continue;
                }
                // Our names have no capital letters, and Dropbox does not distinguish them.
                let path = item.get("path_lower").and_then(Value::as_str).ok_or_else(incomplete)?;
                let Some(path) = RepoPath::new(path.trim_start_matches('/')) else { continue };
                let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
                entries.push(RemoteEntry { path, version: revision(item)?, size });
            }
            if page.get("has_more").and_then(Value::as_bool) != Some(true) {
                return Ok(entries);
            }
            let next = json!({ "cursor": page.get("cursor").ok_or_else(incomplete)? });
            let answer = self.call("/2/files/list_folder/continue", &next).await?;
            page = answer.map_err(|refusal| match refusal.has("reset") {
                // Has to start again, like when somebody else is writing.
                true => ProviderError::Busy,
                false => refusal.into_error(),
            })?;
        }
    }

    async fn read(&self, path: &RepoPath, target: Target<'_>) -> Result<Option<Version>> {
        let argument = json!({ "path": full(path) });
        let response = match self.transfer("/2/files/download", &argument, None).await? {
            Ok(response) => response,
            Err(refusal) if refusal.has("not_found") => return Ok(None),
            Err(refusal) => return Err(refusal.into_error()),
        };
        let file = response.headers().get("dropbox-api-result").and_then(|value| value.to_str().ok());
        let file: Value = file.and_then(|file| serde_json::from_str(file).ok()).unwrap_or_default();
        let version = revision(&file)?;
        copy(response, target).await?;
        Ok(Some(version))
    }

    async fn write(
        &self,
        path: &RepoPath,
        contents: &Contents,
        condition: Condition,
    ) -> Result<Option<Version>> {
        let mode = match condition {
            Condition::Missing => json!("add"),
            Condition::Is(version) => json!({ ".tag": "update", "update": version.0 }),
        };
        let argument = json!({
            "path": full(path), "mode": mode, "autorename": false, "mute": true,
            // Without it, equal contents or a deleted file would not count as a conflict.
            "strict_conflict": true,
        });
        match self.transfer("/2/files/upload", &argument, Some(contents)).await? {
            Ok(response) => {
                let file: Value = response.json().await.map_err(super::web::network)?;
                revision(&file).map(Some)
            }
            Err(refusal) if refusal.has("conflict") => Ok(None),
            Err(refusal) => Err(refusal.into_error()),
        }
    }

    async fn delete(&self, path: &RepoPath, version: &Version) -> Result<bool> {
        let argument = json!({ "path": full(path), "parent_rev": version.0 });
        match self.call("/2/files/delete_v2", &argument).await? {
            Ok(_) => Ok(true),
            Err(refusal) if refusal.has("not_found") => Ok(true),
            Err(refusal) if refusal.has("conflict") => Ok(false),
            Err(refusal) => Err(refusal.into_error()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_fit_into_a_header() {
        let text = header_json(&json!({ "path": "/Prüfung \u{7f}😀" }));
        assert!(text.is_ascii());
        assert_eq!(text, r#"{"path":"/Pr\u00fcfung \u007f\ud83d\ude00"}"#);
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), json!({ "path": "/Prüfung \u{7f}😀" }));
    }

    #[test]
    fn the_clock_of_the_service_is_understood() {
        assert!(OffsetDateTime::parse("Tue, 29 Dec 2026 22:56:48 GMT", &Rfc2822).is_ok());
    }
}
