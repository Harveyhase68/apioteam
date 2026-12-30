//! OAuth 2.0: gets access tokens, keeps them encrypted and renews them.

use super::describe;
use crate::domain::{Auth, OAuth2Grant, SecretOrText, now};
use crate::secrets::Vault;
use crate::{Error, Result, app::App};
use aws_lc_rs::{digest, rand};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine};
use reqwest::{Client, Url};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use ts_rs::TS;

/// How long the user has to sign in.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(5 * 60);
/// Renewed this many seconds before it expires.
const MARGIN: i64 = 30;

#[derive(Clone, Serialize, Deserialize)]
pub struct Token {
    access_token: String,
    refresh_token: Option<String>,
    /// Seconds since the Unix epoch.
    expires_at: Option<i64>,
}

impl Token {
    fn is_valid(&self) -> bool {
        self.expires_at.is_none_or(|time| time - MARGIN > now().unix_timestamp())
    }
}

/// What the interface shows about the stored token.
#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct TokenStatus {
    pub available: bool,
    pub renewable: bool,
    pub expired: bool,
    /// Milliseconds since the Unix epoch.
    #[ts(type = "number | null")]
    pub expires_at: Option<i64>,
}

/// What the user has to do in the browser.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct SignInStep {
    pub url: String,
    /// To be entered on that page.
    pub code: Option<String>,
}

/// The resolved settings of one OAuth 2.0 client.
struct Settings<'a> {
    grant: &'a OAuth2Grant,
    token_url: Url,
    client_id: &'a str,
    client_secret: &'a str,
    scope: String,
}

fn settings(auth: &Auth) -> Result<Settings<'_>> {
    let Auth::OAuth2 { grant, token_url, client_id, client_secret, scopes } = auth else {
        return Err(Error::Panicked);
    };
    let client_secret = match client_secret {
        Some(SecretOrText::Text(text)) => text,
        _ => "",
    };
    if client_id.is_empty() {
        return Err(Error::InvalidRequest("Enter the client ID.".into()));
    }
    let token_url = address(token_url, "token URL")?;
    Ok(Settings { grant, token_url, client_id, client_secret, scope: scopes.join(" ") })
}

fn address(text: &str, what: &str) -> Result<Url> {
    let url = Url::parse(text.trim()).ok().filter(|url| matches!(url.scheme(), "http" | "https"));
    url.ok_or_else(|| Error::InvalidRequest(format!("Enter a valid {what}.")))
}

/// The same client gets the same token, in whichever request it is used.
fn storage_key(auth: &Auth) -> Result<String> {
    let Auth::OAuth2 { grant, token_url, client_id, scopes, .. } = auth else {
        return Err(Error::Panicked);
    };
    let identity = serde_json::to_vec(&(grant, token_url, client_id, scopes))?;
    Ok(format!("oauth2.{}", blake3::hash(&identity)))
}

fn load(connection: &Connection, vault: &Vault, key: &str) -> Result<Option<Token>> {
    let json: Option<String> = connection
        .query_row("SELECT value FROM setting WHERE key = ?1", [key], |row| row.get(0))
        .optional()?;
    let Some(SecretOrText::Secret { secret_ref }) =
        json.map(|json| serde_json::from_str(&json)).transpose()?
    else {
        return Ok(None);
    };
    Ok(vault.reveal(connection, secret_ref)?.and_then(|text| serde_json::from_str(&text).ok()))
}

fn store(connection: &Connection, vault: &Vault, key: &str, token: &Token) -> Result<()> {
    let protected = vault.protect(connection, &serde_json::to_string(token)?)?;
    forget_key(connection, key)?;
    connection.execute(
        "INSERT INTO setting (key, value) VALUES (?1, ?2)",
        params![key, serde_json::to_string(&protected.value)?],
    )?;
    Ok(())
}

fn forget_key(connection: &Connection, key: &str) -> Result<()> {
    connection.execute(
        "DELETE FROM secret WHERE id = (SELECT json_extract(value, '$.secret_ref') FROM setting WHERE key = ?1)",
        [key],
    )?;
    connection.execute("DELETE FROM setting WHERE key = ?1", [key])?;
    Ok(())
}

pub fn status(connection: &Connection, vault: &Vault, auth: &Auth) -> Result<TokenStatus> {
    let token = load(connection, vault, &storage_key(auth)?)?;
    Ok(token.map_or_else(TokenStatus::default, |token| TokenStatus {
        available: true,
        renewable: token.refresh_token.is_some(),
        expired: !token.is_valid(),
        expires_at: token.expires_at.map(|time| time * 1000),
    }))
}

pub fn forget(connection: &Connection, auth: &Auth) -> Result<()> {
    forget_key(connection, &storage_key(auth)?)
}

/// A usable token without asking the user.
pub async fn token(app: &App, client: &Client, auth: &Auth) -> Result<String> {
    let settings = settings(auth)?;
    let key = storage_key(auth)?;
    let (vault, name) = (app.vault(), key.clone());
    let stored = app.read(move |db| load(db, &vault, &name)).await?;
    if let Some(token) = stored.as_ref().filter(|token| token.is_valid()) {
        return Ok(token.access_token.clone());
    }
    let renewal = stored.and_then(|token| token.refresh_token);
    let answer = match (&renewal, settings.grant) {
        (Some(refresh), _) => {
            request(client, &settings, &[("grant_type", "refresh_token"), ("refresh_token", refresh)]).await
        }
        (None, OAuth2Grant::ClientCredentials) => client_credentials(client, &settings).await,
        _ => return Err(Error::SignInRequired),
    };
    let mut token = match answer {
        Ok(token) => token,
        // The server no longer accepts the old sign-in.
        Err(Failure::Refused { code, .. }) if renewal.is_some() && code == "invalid_grant" => {
            return Err(Error::SignInRequired);
        }
        Err(failure) => return Err(failure.into()),
    };
    // Servers may leave it out if it stays the same.
    token.refresh_token = token.refresh_token.or(renewal);
    keep(app, key, token).await
}

/// Gets a new token. `show` receives the page to open in the browser.
pub async fn sign_in(
    app: &App,
    client: &Client,
    auth: &Auth,
    show: impl Fn(SignInStep) + Send,
) -> Result<()> {
    let settings = settings(auth)?;
    let answer = match settings.grant {
        OAuth2Grant::ClientCredentials => client_credentials(client, &settings).await?,
        OAuth2Grant::AuthorizationCode { authorization_url, redirect_port } => {
            let page = address(authorization_url, "authorization URL")?;
            authorization_code(client, &settings, page, redirect_port.unwrap_or(0), show).await?
        }
        OAuth2Grant::DeviceCode { device_authorization_url } => {
            let url = address(device_authorization_url, "device authorization URL")?;
            device_code(client, &settings, url, show).await?
        }
    };
    keep(app, storage_key(auth)?, answer).await?;
    Ok(())
}

fn expired() -> Error {
    Error::InvalidRequest("The sign-in took too long. Try again.".into())
}

async fn keep(app: &App, key: String, token: Token) -> Result<String> {
    let vault = app.vault();
    let access = token.access_token.clone();
    app.write(move |db, _| store(db, &vault, &key, &token)).await?;
    Ok(access)
}

pub(crate) enum Failure {
    /// An answer as the specification defines it.
    Refused {
        code: String,
        text: String,
    },
    Other(String),
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        let text = match failure {
            Failure::Refused { code, text } if text.is_empty() => code,
            Failure::Refused { code, text } => format!("{text} ({code})"),
            Failure::Other(text) => text,
        };
        Self::InvalidRequest(format!("No access token: {text}"))
    }
}

async fn client_credentials(client: &Client, settings: &Settings<'_>) -> std::result::Result<Token, Failure> {
    request(client, settings, &with_scope(settings, vec![("grant_type", "client_credentials")])).await
}

fn with_scope<'a>(settings: &'a Settings<'_>, mut form: Vec<(&'a str, &'a str)>) -> Vec<(&'a str, &'a str)> {
    if !settings.scope.is_empty() {
        form.push(("scope", &settings.scope));
    }
    form
}

/// Asks the token endpoint. Servers differ in where they accept the secret of
/// the client, so the second way is tried if they reject the first.
async fn request(
    client: &Client,
    settings: &Settings<'_>,
    form: &[(&str, &str)],
) -> std::result::Result<Token, Failure> {
    let in_body = |mut form: Vec<_>| {
        form.push(("client_id", settings.client_id));
        if !settings.client_secret.is_empty() {
            form.push(("client_secret", settings.client_secret));
        }
        form
    };
    if settings.client_secret.is_empty() {
        return ask(client, &settings.token_url, &in_body(form.to_vec()), None).await;
    }
    let header = Some((settings.client_id, settings.client_secret));
    match ask(client, &settings.token_url, form, header).await {
        Err(Failure::Refused { code, .. })
            if matches!(code.as_str(), "invalid_client" | "incorrect_client_credentials") =>
        {
            ask(client, &settings.token_url, &in_body(form.to_vec()), None).await
        }
        answer => answer,
    }
}

async fn ask(
    client: &Client,
    url: &Url,
    form: &[(&str, &str)],
    credentials: Option<(&str, &str)>,
) -> std::result::Result<Token, Failure> {
    #[derive(Deserialize)]
    struct Answer {
        access_token: String,
        refresh_token: Option<String>,
        expires_in: Option<serde_json::Value>,
    }
    let answer: Answer = post(client, url, form, credentials).await?;
    // Some servers send the number as text.
    let seconds = answer.expires_in.and_then(|value| value.as_i64().or_else(|| value.as_str()?.parse().ok()));
    Ok(Token {
        access_token: answer.access_token,
        refresh_token: answer.refresh_token,
        expires_at: seconds.map(|seconds| now().unix_timestamp() + seconds),
    })
}

/// Sends a form to an endpoint of the specification.
pub(crate) async fn post<T: serde::de::DeserializeOwned>(
    client: &Client,
    url: &Url,
    form: &[(&str, &str)],
    credentials: Option<(&str, &str)>,
) -> std::result::Result<T, Failure> {
    let mut encoded = url.clone();
    encoded.query_pairs_mut().clear().extend_pairs(form);
    let mut request = client
        .post(url.clone())
        .timeout(Duration::from_secs(30))
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(encoded.query().unwrap_or_default().to_string());
    if let Some((id, secret)) = credentials {
        // The specification wants both encoded like form values.
        let encode = |text: &str| {
            let mut url = url.clone();
            url.query_pairs_mut().clear().append_key_only(text);
            url.query().unwrap_or_default().to_string()
        };
        request = request.basic_auth(encode(id), Some(encode(secret)));
    }
    let response = request.send().await.map_err(|error| Failure::Other(describe(&error)))?;
    let status = response.status();
    let bytes = response.bytes().await.map_err(|error| Failure::Other(describe(&error)))?;
    // Errors may also arrive with status 200.
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    if let Some(code) = value["error"].as_str() {
        let text = value["error_description"].as_str().unwrap_or_default();
        return Err(Failure::Refused { code: code.into(), text: text.into() });
    }
    // The answer is not quoted: it could contain a token.
    serde_json::from_value(value)
        .map_err(|_| Failure::Other(format!("{url} answered with status {status}, but without a token.")))
}

fn random_text() -> Result<String> {
    let mut bytes = [0; 32];
    rand::fill(&mut bytes).map_err(|_| Error::Panicked)?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

/// PKCE with S256, RFC 7636.
fn challenge(verifier: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()))
}

async fn authorization_code(
    client: &Client,
    settings: &Settings<'_>,
    mut page: Url,
    port: u16,
    show: impl Fn(SignInStep) + Send,
) -> Result<Token> {
    page.query_pairs_mut().extend_pairs(with_scope(settings, vec![("client_id", settings.client_id)]));
    let answer = ask_browser(page, "127.0.0.1", port, show).await?;
    Ok(request(client, settings, &answer.form()).await?)
}

/// What the browser brought back, and what belongs to it.
pub(crate) struct BrowserAnswer {
    code: String,
    callback: String,
    verifier: String,
}

impl BrowserAnswer {
    /// For the token endpoint. The client ID is still missing.
    pub(crate) fn form(&self) -> [(&str, &str); 4] {
        [
            ("grant_type", "authorization_code"),
            ("code", &self.code),
            ("redirect_uri", &self.callback),
            ("code_verifier", &self.verifier),
        ]
    }
}

/// Lets the user sign in on `page`, which already contains the client ID.
/// `host` is how the service knows this computer.
pub(crate) async fn ask_browser(
    mut page: Url,
    host: &str,
    port: u16,
    show: impl Fn(SignInStep) + Send,
) -> Result<BrowserAnswer> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await.map_err(|error| {
        Error::InvalidRequest(format!("Port {port} for the answer of the browser is not available: {error}"))
    })?;
    let callback = format!("http://{host}:{}/callback", listener.local_addr()?.port());
    let (state, verifier) = (random_text()?, random_text()?);
    page.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("redirect_uri", &callback),
        ("state", &state),
        ("code_challenge", &challenge(&verifier)),
        ("code_challenge_method", "S256"),
    ]);
    show(SignInStep { url: page.into(), code: None });
    let answer = tokio::time::timeout(SIGN_IN_LIMIT, wait_for_callback(&listener, &state)).await;
    Ok(BrowserAnswer { code: answer.map_err(|_| expired())??, callback, verifier })
}

/// Waits until the browser returns. Other visitors, or answers that do not
/// belong to this sign-in, are turned away.
async fn wait_for_callback(listener: &TcpListener, state: &str) -> Result<String> {
    loop {
        let (mut socket, _) = listener.accept().await?;
        let read = tokio::time::timeout(Duration::from_secs(5), request_target(&mut socket)).await;
        let target = read.ok().flatten().unwrap_or_default();
        let url = Url::parse("http://127.0.0.1").and_then(|base| base.join(&target)).ok();
        let find = |name: &str| {
            let url = url.as_ref().filter(|url| url.path() == "/callback")?;
            url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned())
        };
        if find("state").as_deref() != Some(state) {
            reply(&mut socket, "404 Not Found", "Nothing to see here.").await;
            continue;
        }
        if let Some(code) = find("code") {
            reply(&mut socket, "200 OK", "Signed in. You can close this page and return to ApiOTeam.").await;
            return Ok(code);
        }
        reply(&mut socket, "200 OK", "Not signed in. Return to ApiOTeam for details.").await;
        let code = find("error").unwrap_or_else(|| "no reason given".into());
        return Err(Failure::Refused { code, text: find("error_description").unwrap_or_default() }.into());
    }
}

/// The address in the first line of a request, which may arrive in pieces.
async fn request_target(socket: &mut TcpStream) -> Option<String> {
    let mut data = Vec::new();
    while !data.ends_with(b"\r\n\r\n") && data.len() < 16 * 1024 {
        if socket.read_buf(&mut data).await.ok()? == 0 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&data);
    text.lines().next()?.split(' ').nth(1).map(Into::into)
}

async fn reply(socket: &mut TcpStream, status: &str, text: &str) {
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>ApiOTeam</title><p style=\"font:16px sans-serif;margin:3em\">{text}</p>"
    );
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
    let _ = socket.write_all(answer.as_bytes()).await;
    let _ = socket.shutdown().await;
}

/// RFC 8628.
async fn device_code(
    client: &Client,
    settings: &Settings<'_>,
    url: Url,
    show: impl Fn(SignInStep) + Send,
) -> Result<Token> {
    #[derive(Deserialize)]
    struct Start {
        device_code: String,
        user_code: String,
        #[serde(alias = "verification_url")]
        verification_uri: String,
        expires_in: Option<u64>,
        interval: Option<u64>,
    }
    let start: Start =
        post(client, &url, &with_scope(settings, vec![("client_id", settings.client_id)]), None).await?;
    let page = address(&start.verification_uri, "verification page")?;
    show(SignInStep { url: page.into(), code: Some(start.user_code) });
    let mut interval = start.interval.unwrap_or(5);
    let form = [
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ("device_code", start.device_code.as_str()),
    ];
    let poll = async {
        loop {
            tokio::time::sleep(Duration::from_secs(interval)).await;
            match request(client, settings, &form).await {
                Err(Failure::Refused { code, .. }) if code == "authorization_pending" => {}
                Err(Failure::Refused { code, .. }) if code == "slow_down" => interval += 5,
                answer => return answer,
            }
        }
    };
    let limit = Duration::from_secs(start.expires_in.unwrap_or(900));
    Ok(tokio::time::timeout(limit, poll).await.map_err(|_| expired())??)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example in RFC 7636, appendix B.
    #[test]
    fn pkce_matches_the_specification() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[tokio::test]
    async fn answers_of_other_sign_ins_are_ignored() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let visit = async move {
            for target in
                ["/callback?code=bad&state=other", "/callback?code=bad", "/callback?code=good&state=mine"]
            {
                let mut socket = TcpStream::connect(address).await.unwrap();
                socket.write_all(format!("GET {target} HTTP/1.1\r\n\r\n").as_bytes()).await.unwrap();
                let mut answer = String::new();
                socket.read_to_string(&mut answer).await.unwrap();
            }
        };
        let (code, ()) = tokio::join!(wait_for_callback(&listener, "mine"), visit);
        assert_eq!(code.unwrap(), "good");
    }
}
