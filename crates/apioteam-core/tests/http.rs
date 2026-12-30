//! The engine against a real server on this computer.

#![allow(clippy::unwrap_used)]

use apioteam_core::app::App;
use apioteam_core::db::location::Paths;
use apioteam_core::domain::*;
use apioteam_core::files;
use apioteam_core::http::{self, BodyKind};
use apioteam_core::library::{self, Action};
use apioteam_core::responses::{self, HistoryPosition, ResponseInfo};
use apioteam_core::secrets::KeyStore;
use async_compression::tokio::write as compress;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

/// Answers every connection with what `respond` returns for the received bytes.
/// `None` keeps the connection open without an answer.
async fn server(
    respond: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, respond) = (Arc::clone(&seen), Arc::new(respond));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (log, respond) = (Arc::clone(&log), Arc::clone(&respond));
            tokio::spawn(async move {
                let request = read_request(&mut socket).await;
                log.lock().unwrap().push(request.clone());
                match respond(&request) {
                    Some(answer) => drop(socket.write_all(&answer).await),
                    None => tokio::time::sleep(Duration::from_secs(60)).await,
                }
            });
        }
    });
    (address, seen)
}

async fn read_request(socket: &mut TcpStream) -> String {
    let mut data = Vec::new();
    loop {
        let text = String::from_utf8_lossy(&data).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length =
                head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ")?.parse().ok());
            if body.len() >= length.unwrap_or(0) {
                return text;
            }
        }
        if socket.read_buf(&mut data).await.unwrap() == 0 {
            return text;
        }
    }
}

fn answer(status: &str, headers: &str, body: &[u8]) -> Option<Vec<u8>> {
    let head =
        format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n", body.len());
    Some([head.as_bytes(), body].concat())
}

/// Keeps the tests away from the credential store of this computer.
#[derive(Default)]
struct Keys(Mutex<Option<Vec<u8>>>);

impl KeyStore for Keys {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, key: &[u8]) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(key.into());
        Ok(())
    }
}

struct Client {
    app: Arc<App>,
    collection: Uuid,
    folder: TempDir,
}

impl Client {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_path_buf();
        let paths = Paths { config_dir: path.clone(), data_dir: path };
        let app = App::with_keys(paths, Box::new(Keys::default()));
        app.open().await.unwrap();
        let mut parent = None;
        for kind in [ObjectKind::Project, ObjectKind::Collection] {
            parent = Some(create(&app, kind, parent).await);
        }
        Self { app, collection: parent.unwrap(), folder }
    }
    async fn request(&self, content: RequestContent) -> Uuid {
        let id = create(&self.app, ObjectKind::Request, Some(self.collection)).await;
        self.app.write(move |db, _| library::save_draft(db, id, &content)).await.unwrap();
        id
    }
    async fn send(&self, content: RequestContent) -> ResponseInfo {
        let id = self.request(content).await;
        http::send(&self.app, id, |_| {}).await.unwrap()
    }
    async fn body(&self, response: &ResponseInfo) -> Vec<u8> {
        let id = response.id;
        let write = move |db: &_| {
            let mut data = Vec::new();
            responses::write_body(db, id, &mut data)?;
            Ok(data)
        };
        self.app.read(write).await.unwrap()
    }
}

async fn create(app: &App, kind: ObjectKind, parent: Option<Uuid>) -> Uuid {
    let action = Action::Create { kind, parent, name: "x".into() };
    app.write(move |db, client| library::apply(db, client, action)).await.unwrap().id
}

fn get(url: &str) -> RequestContent {
    RequestContent { url: url.into(), ..Default::default() }
}
fn field(name: &str, value: &str) -> Field {
    Field { name: name.into(), value: Some(value.into()), enabled: true, description: String::new() }
}

#[tokio::test]
async fn sends_what_is_shown_and_stores_the_answer() {
    let (url, seen) = server(|_| {
        answer("201 Created", "X-Two: a\r\nX-Two: b\r\nContent-Type: application/json\r\n", br#"{"a":1}"#)
    })
    .await;
    let client = Client::new().await;
    let content = RequestContent {
        method: "PURGE".into(),
        query: vec![field("q", "ä b")],
        headers: vec![field("X-Tag", "1"), field("X-Tag", "2"), field("Authorization", "Bearer canary")],
        body: Body::Text {
            syntax: TextSyntax::Json,
            media_type: None,
            text: TextLines(vec!["{".into(), "}".into()]),
        },
        ..get(&format!("{url}/items"))
    };
    let response = client.send(content).await;

    let request = seen.lock().unwrap()[0].clone();
    assert!(request.starts_with("PURGE /items?q=%C3%A4%20b HTTP/1.1\r\n"), "{request}");
    let lower = request.to_lowercase();
    let host = url.trim_start_matches("http://");
    for line in [
        &format!("host: {host}"),
        "user-agent: apioteam/",
        "accept: */*",
        "accept-encoding: gzip, deflate, br, zstd",
        "connection: keep-alive",
        "content-type: application/json",
        "content-length: 3",
        "x-tag: 1\r\n",
        "x-tag: 2\r\n",
        "authorization: bearer canary",
    ] {
        assert!(lower.contains(line), "{line} missing in {request}");
    }
    assert!(request.ends_with("\r\n\r\n{\n}"));

    assert_eq!(
        (response.outcome, response.status, response.error.as_deref()),
        (Outcome::Completed, Some(201), None)
    );
    assert_eq!(response.headers.iter().filter(|h| h.name == "x-two").count(), 2);
    assert_eq!(client.body(&response).await, br#"{"a":1}"#);
    // The history shows every header that went out, without the credential.
    for line in lower.split("\r\n").skip(1).take_while(|line| !line.is_empty()) {
        let name = line.split(':').next().unwrap();
        assert!(response.sent.headers.iter().any(|h| h.name == name), "{name} not recorded");
    }
    let id = response.id;
    let stored = client.app.read(move |db| responses::get(db, id)).await.unwrap();
    assert_eq!(stored, response);
    assert!(!serde_json::to_string(&stored).unwrap().contains("canary"));
    let view = client.app.read(move |db| http::view(db, id, 0, false)).await.unwrap();
    assert_eq!((view.kind, view.formatted.as_deref()), (BodyKind::Json, Some("{\n  \"a\": 1\n}")));
}

#[tokio::test]
async fn redirects_change_the_method_and_drop_credentials() {
    let (other, other_seen) = server(|_| answer("200 OK", "", b"done")).await;
    let target = other.clone();
    let (url, seen) = server(move |request| match request.split(' ').nth(1) {
        Some("/start") => answer("302 Found", "Location: /next\r\n", b""),
        Some("/keep") => answer("307 Temporary Redirect", "Location: /end\r\n", b""),
        Some("/end") => answer("200 OK", "", b""),
        Some("/loop") => answer("302 Found", "Location: /loop\r\n", b""),
        _ => answer("302 Found", &format!("Location: {target}/x\r\n"), b""),
    })
    .await;
    let client = Client::new().await;
    let post = |path: &str| RequestContent {
        method: "POST".into(),
        headers: vec![field("Authorization", "Basic x"), field("X-Kept", "1")],
        body: Body::FormUrlEncoded { fields: vec![field("a", "b")] },
        ..get(&format!("{url}{path}"))
    };
    let response = client.send(post("/start")).await;
    assert_eq!(response.status, Some(200));
    assert_eq!(response.sent.redirects.len(), 2);
    assert_eq!(response.sent.url, format!("{other}/x"));
    let second = seen.lock().unwrap()[1].to_lowercase();
    assert!(second.starts_with("get /next ") && second.contains("authorization: basic x"));
    assert!(!second.contains("content-type"));
    let last = other_seen.lock().unwrap()[0].to_lowercase();
    assert!(last.contains("x-kept: 1") && !last.contains("authorization"), "{last}");
    assert!(last.contains(&format!("host: {}", other.trim_start_matches("http://"))));

    client.send(post("/keep")).await;
    let kept = seen.lock().unwrap().last().unwrap().clone();
    assert!(kept.starts_with("POST /end ") && kept.ends_with("a=b"));

    let endless = client.send(get(&format!("{url}/loop"))).await;
    assert_eq!(
        (endless.outcome, endless.error.as_deref()),
        (Outcome::Failed, Some("Stopped after 10 redirects."))
    );

    let mut content = get(&format!("{url}/start"));
    content.settings.follow_redirects = Some(false);
    assert_eq!(client.send(content).await.status, Some(302));
}

#[tokio::test]
async fn bodies_are_decoded_and_split_into_chunks() {
    // Neither a multiple of the chunk size nor of the batch size.
    let data: Vec<u8> =
        (0..9_000_001u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 & 0x3f).collect();
    let mut packed = Vec::new();
    for encoding in ["gzip", "deflate", "br", "zstd", "identity"] {
        macro_rules! pack {
            ($encoder:ident) => {{
                let mut encoder =
                    compress::$encoder::with_quality(Vec::new(), async_compression::Level::Fastest);
                encoder.write_all(&data).await.unwrap();
                encoder.shutdown().await.unwrap();
                encoder.into_inner()
            }};
        }
        let bytes = match encoding {
            "gzip" => pack!(GzipEncoder),
            "deflate" => pack!(ZlibEncoder),
            "br" => pack!(BrotliEncoder),
            "zstd" => pack!(ZstdEncoder),
            _ => data.clone(),
        };
        packed.push((encoding, bytes));
    }
    let sizes: Vec<_> = packed.iter().map(|(encoding, bytes)| (*encoding, bytes.len() as i64)).collect();
    let (url, _) = server(move |request| {
        let (encoding, bytes) =
            packed.iter().find(|(name, _)| request.starts_with(&format!("GET /{name} ")))?;
        answer("200 OK", &format!("Content-Encoding: {encoding}\r\n"), bytes)
    })
    .await;
    let client = Client::new().await;
    for (encoding, size) in sizes {
        let response = client.send(get(&format!("{url}/{encoding}"))).await;
        assert_eq!((response.outcome, response.error.as_deref()), (Outcome::Completed, None), "{encoding}");
        assert_eq!((response.wire_size, response.body_size), (size, data.len() as i64), "{encoding}");
        assert!(client.body(&response).await == data, "{encoding}");
        let id = response.id;
        for (offset, length) in [(0, 10), (262_140, 10), (8_999_999, 100), (300_000, 600_000), (9_000_001, 5)]
        {
            let part = client.app.read(move |db| responses::read_body(db, id, offset, length)).await.unwrap();
            let end = data.len().min(offset as usize + length);
            assert!(part == data[offset as usize..end], "{offset}+{length}");
        }
    }
}

#[tokio::test]
async fn failures_are_results_with_a_reason() {
    let (silent, _) = server(|_| None).await;
    let (short, _) =
        server(|_| Some(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nonly this".to_vec())).await;
    let client = Client::new().await;

    let free = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
    let refused = client.send(get(&format!("http://{free}/?token=canary"))).await;
    assert_eq!((refused.outcome, refused.status), (Outcome::Failed, None));
    let error = refused.error.unwrap();
    assert!(
        error.starts_with(&format!("Could not connect to {free}: ")) && !error.contains("canary"),
        "{error}"
    );

    let mut content = get(&silent);
    content.settings.timeout_ms = Some(200);
    let late = client.send(content).await;
    assert_eq!(
        (late.outcome, late.error.as_deref()),
        (Outcome::Failed, Some("No complete response within 200 ms."))
    );

    let partial = client.send(get(&short)).await;
    assert_eq!((partial.outcome, partial.status), (Outcome::Partial, Some(200)));
    assert_eq!(client.body(&partial).await, b"only this");

    let id = client.request(get(" ")).await;
    assert!(http::send(&client.app, id, |_| {}).await.is_err());
}

#[tokio::test]
async fn a_running_request_can_be_cancelled_and_does_not_block_the_database() {
    let (silent, seen) = server(|_| None).await;
    let client = Client::new().await;
    let id = client.request(get(&silent)).await;
    let start = || {
        let app = Arc::clone(&client.app);
        tokio::spawn(async move { http::send(&app, id, |_| {}).await })
    };
    let arrived = async |count| {
        while seen.lock().unwrap().len() < count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let running = start();
    arrived(1).await;
    assert_eq!(http::send(&client.app, id, |_| {}).await.unwrap_err().code(), "already_sending");
    client.app.cancel_request(id);
    assert_eq!(running.await.unwrap().unwrap().outcome, Outcome::Cancelled);

    let running = start();
    arrived(2).await;
    client.app.relocate(client.folder.path().join("moved.db")).await.unwrap();
    assert_eq!(running.await.unwrap().unwrap().outcome, Outcome::Cancelled);
    let page = client.app.read(move |db| responses::history(db, id, None)).await.unwrap();
    assert_eq!(page.responses.len(), 2, "both are in the moved database");
}

#[tokio::test]
async fn the_history_is_read_in_pages_and_can_be_deleted() {
    let (url, _) = server(|_| answer("200 OK", "", b"body")).await;
    let client = Client::new().await;
    let id = client.request(get(&url)).await;
    let mut sent = Vec::new();
    for _ in 0..12 {
        sent.insert(0, http::send(&client.app, id, |_| {}).await.unwrap().id);
    }
    let first = client.app.read(move |db| responses::history(db, id, None)).await.unwrap();
    let last = first.responses.last().unwrap();
    let after = HistoryPosition { received_at: last.received_at, id: last.id };
    let second = client.app.read(move |db| responses::history(db, id, Some(after))).await.unwrap();
    assert_eq!((first.more, second.more), (true, false));
    let all: Vec<_> = first.responses.iter().chain(&second.responses).map(|r| r.id).collect();
    assert_eq!(all, sent);

    let newest = sent[0];
    client.app.write(move |db, _| responses::delete(db, newest)).await.unwrap();
    client.app.write(move |db, _| responses::clear_history(db, id)).await.unwrap();
    let count = |table: &'static str| {
        client.app.read(move |db| {
            Ok(db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0))?)
        })
    };
    assert_eq!((count("response").await.unwrap(), count("body_chunk").await.unwrap()), (0, 0));
}

impl Client {
    async fn protect(&self, text: &str) -> SecretOrText {
        let (vault, text) = (self.app.vault(), text.to_string());
        self.app.write(move |db, _| vault.protect(db, &text)).await.unwrap().value
    }
    /// Every file of the database, as an attacker would see it.
    fn files(&self) -> Vec<u8> {
        let files = std::fs::read_dir(self.folder.path()).unwrap();
        files.flat_map(|file| std::fs::read(file.unwrap().path()).unwrap_or_default()).collect()
    }
}

fn contains(data: &[u8], text: &str) -> bool {
    data.windows(text.len()).any(|part| part == text.as_bytes())
}

#[tokio::test]
async fn credentials_are_sent_but_never_stored() {
    let (url, seen) = server(|_| answer("200 OK", "", b"")).await;
    let client = Client::new().await;
    let secret = client.protect("canary-123").await;
    let variables = vec![
        Variable { name: "base".into(), value: SecretOrText::Text(url) },
        Variable { name: "password".into(), value: secret.clone() },
    ];
    let collection = client.collection;
    let content = Content::Collection(CollectionContent { variables, ..Default::default() });
    client.app.write(move |db, _| library::save_draft(db, collection, content)).await.unwrap();
    let variable = || SecretOrText::Text("{{password}}".into());
    let api_key = |placement| Auth::ApiKey { name: "x-custom".into(), value: secret.clone(), placement };
    for (auth, expected) in [
        (Auth::Bearer { token: variable() }, "Authorization: Bearer canary-123"),
        (
            Auth::Basic { username: "me".into(), password: variable() },
            "Authorization: Basic bWU6Y2FuYXJ5LTEyMw==",
        ),
        (api_key(ApiKeyPlacement::Header), "X-Custom: canary-123"),
        (api_key(ApiKeyPlacement::Query), "GET /p/canary-123?x-custom=canary-123 "),
        (
            Auth::JwtBearer { algorithm: "HS256".into(), claims: "{}".into(), key: variable() },
            "Authorization: Bearer eyJ",
        ),
        (
            Auth::OAuth1 {
                signature_method: "HMAC-SHA1".into(),
                consumer_key: "ck".into(),
                consumer_secret: variable(),
                token: String::new(),
                token_secret: SecretOrText::Text(String::new()),
            },
            "oauth_signature=",
        ),
    ] {
        let response = client.send(RequestContent { auth, ..get("{{base}}/p/{{password}}") }).await;
        assert_eq!(response.status, Some(200), "{:?}", response.error);
        let sent = seen.lock().unwrap().last().unwrap().clone();
        assert!(sent.contains(expected), "{sent}");
        assert!(!serde_json::to_string(&response).unwrap().contains("canary"));
    }
    assert!(!contains(&client.files(), "canary-123"));
    assert!(!contains(&client.files(), "bWU6Y2FuYXJ5LTEyMw"));
}

#[tokio::test]
async fn custom_credentials_stay_with_the_first_server() {
    let (second, seen) = server(|_| answer("200 OK", "", b"")).await;
    let (first, _) = server(move |_| answer("302 Found", &format!("Location: {second}/\r\n"), b"")).await;
    let client = Client::new().await;
    let value = client.protect("canary-123").await;
    let auth = Auth::ApiKey { name: "x-custom".into(), value, placement: ApiKeyPlacement::Header };
    assert_eq!(client.send(RequestContent { auth, ..get(&first) }).await.status, Some(200));
    assert!(!seen.lock().unwrap()[0].contains("canary"));
}

fn oauth2(url: &str, grant: OAuth2Grant, client_secret: Option<SecretOrText>) -> RequestContent {
    let auth = Auth::OAuth2 {
        grant,
        token_url: format!("{url}/token"),
        client_id: "app".into(),
        client_secret,
        scopes: vec!["read".into(), "write".into()],
    };
    RequestContent { auth, ..get(&format!("{url}/data")) }
}

#[tokio::test]
async fn client_credentials_are_fetched_when_needed() {
    let (url, seen) = server(|request| {
        if !request.starts_with("POST /token") {
            return answer("200 OK", "", b"");
        }
        // Like servers that only accept the secret in the body.
        if request.contains("Authorization: Basic") {
            return answer("401 Unauthorized", "", br#"{"error":"invalid_client"}"#);
        }
        answer("200 OK", "", br#"{"access_token":"canary-token","expires_in":"3600"}"#)
    })
    .await;
    let client = Client::new().await;
    let secret = client.protect("canary-secret").await;
    let content = oauth2(&url, OAuth2Grant::ClientCredentials, Some(secret));
    for _ in 0..2 {
        assert_eq!(client.send(content.clone()).await.status, Some(200));
    }
    let seen = seen.lock().unwrap().clone();
    let lines: Vec<_> = seen.iter().map(|request| request.lines().next().unwrap()).collect();
    assert_eq!(
        lines,
        ["POST /token HTTP/1.1", "POST /token HTTP/1.1", "GET /data HTTP/1.1", "GET /data HTTP/1.1"],
        "the token is reused"
    );
    assert!(seen[1].ends_with(
        "grant_type=client_credentials&scope=read+write&client_id=app&client_secret=canary-secret"
    ));
    assert!(seen[3].contains("Authorization: Bearer canary-token"));
    assert!(!contains(&client.files(), "canary-"));
}

#[tokio::test]
async fn signing_in_with_the_browser_and_renewing() {
    let (url, seen) = server(|request| {
        if request.contains("grant_type=authorization_code") {
            // Already expired, so that the first use renews it.
            return answer("200 OK", "", br#"{"access_token":"old","refresh_token":"r1","expires_in":1}"#);
        }
        if request.contains("refresh_token=r1") {
            return answer("200 OK", "", br#"{"access_token":"new","expires_in":3600}"#);
        }
        answer("200 OK", "", b"")
    })
    .await;
    let client = Client::new().await;
    let grant = OAuth2Grant::AuthorizationCode {
        authorization_url: "https://login.test/authorize?tenant=1".into(),
        redirect_port: None,
    };
    let id = client.request(oauth2(&url, grant, None)).await;
    let error = http::send(&client.app, id, |_| {}).await.unwrap_err();
    assert_eq!(error.code(), "sign_in_required");

    let page = Arc::new(Mutex::new(String::new()));
    let shown = Arc::clone(&page);
    let sign_in = http::sign_in(&client.app, id, move |step| *shown.lock().unwrap() = step.url);
    let browser = async {
        while page.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let page = page.lock().unwrap().clone();
        assert!(page.starts_with("https://login.test/authorize?tenant=1&"));
        assert!(page.contains("&response_type=code") && page.contains("&client_id=app"));
        assert!(page.contains("code_challenge_method=S256") && page.contains("scope=read+write"));
        let find = |name: &str| {
            let (_, rest) = page.split_once(&format!("{name}=")).unwrap();
            rest.split('&').next().unwrap().to_string()
        };
        let callback = find("redirect_uri").replace("%3A", ":").replace("%2F", "/");
        let address = callback.strip_prefix("http://").unwrap().split('/').next().unwrap().to_string();
        let mut socket = TcpStream::connect(address).await.unwrap();
        let request = format!("GET /callback?code=c1&state={} HTTP/1.1\r\n\r\n", find("state"));
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        socket.read_to_string(&mut answer).await.unwrap();
        assert!(answer.contains("Signed in."));
    };
    let (done, ()) = tokio::join!(sign_in, browser);
    done.unwrap();

    assert_eq!(http::send(&client.app, id, |_| {}).await.unwrap().status, Some(200));
    let seen = seen.lock().unwrap().clone();
    assert!(seen[0].contains("code=c1") && seen[0].contains("code_verifier="));
    assert!(seen[1].contains("grant_type=refresh_token"));
    assert!(seen[2].contains("Authorization: Bearer new"));
    let vault = client.app.vault();
    let status = client.app.read(move |db| http::token_status(db, &vault, id)).await.unwrap();
    assert!(status.available && status.renewable, "the refresh token is kept");
    let vault = client.app.vault();
    client.app.write(move |db, _| http::forget_token(db, &vault, id)).await.unwrap();
    assert!(http::send(&client.app, id, |_| {}).await.is_err());
}

#[tokio::test]
async fn signing_in_on_another_device() {
    let asked = Arc::new(Mutex::new(0));
    let count = Arc::clone(&asked);
    let (url, _) = server(move |request| {
        if request.starts_with("POST /device") {
            let body = br#"{"device_code":"d","user_code":"ABCD","verification_uri":"https://x.test/go","interval":0}"#;
            return answer("200 OK", "", body);
        }
        *count.lock().unwrap() += 1;
        match *count.lock().unwrap() {
            1 => answer("400 Bad Request", "", br#"{"error":"authorization_pending"}"#),
            2 => answer("200 OK", "", br#"{"access_token":"t"}"#),
            _ => answer("200 OK", "", b""),
        }
    })
    .await;
    let client = Client::new().await;
    let grant = OAuth2Grant::DeviceCode { device_authorization_url: format!("{url}/device") };
    let id = client.request(oauth2(&url, grant, None)).await;
    let codes = Mutex::new(Vec::new());
    http::sign_in(&client.app, id, |step| codes.lock().unwrap().push(step.code)).await.unwrap();
    assert_eq!(*codes.lock().unwrap(), [Some("ABCD".to_string())]);
    assert_eq!(http::send(&client.app, id, |_| {}).await.unwrap().status, Some(200));
}

#[tokio::test]
async fn files_are_sent_from_the_database_and_from_disk() {
    let (url, seen) = server(|_| answer("200 OK", "", b"")).await;
    let client = Client::new().await;
    let id = client.request(get(&url)).await;
    let path = client.folder.path().join("a.csv");
    // More than one chunk, and ending in the middle of one.
    let text = "0123456789".repeat(60_000);
    std::fs::write(&path, &text).unwrap();
    let stored = files::add(&client.app, id, path.clone(), None).await.unwrap();
    let linked = files::add(&client.app, id, path.clone(), Some(false)).await.unwrap();
    assert!(stored.content.is_some() && linked.content.is_none());

    let part = |name: &str, content| Part { name: name.into(), enabled: true, content };
    let parts = vec![
        part("note", PartContent::Text { value: "hello".into() }),
        part("stored", PartContent::File { file: stored.clone() }),
        part("linked", PartContent::File { file: linked.clone() }),
    ];
    for body in [Body::Binary { file: stored }, Body::Binary { file: linked }, Body::Multipart { parts }] {
        let content = RequestContent { method: "POST".into(), body, ..get(&url) };
        client.app.write(move |db, _| library::save_draft(db, id, &content)).await.unwrap();
        let response = http::send(&client.app, id, |_| {}).await.unwrap();
        assert_eq!(response.status, Some(200), "{:?}", response.error);
    }
    let requests = seen.lock().unwrap().clone();
    for request in &requests[..2] {
        assert!(request.contains("Content-Type: text/csv") && request.contains("Content-Length: 600000"));
        assert!(!request.contains("Transfer-Encoding"));
        assert_eq!(request.split_once("\r\n\r\n").unwrap().1, text);
    }
    let expected =
        format!("name=\"linked\"; filename=\"a.csv\"\r\nContent-Type: text/csv\r\n\r\n{text}\r\n--");
    assert!(requests[2].contains("name=\"note\"\r\n\r\nhello\r\n") && requests[2].contains(&expected));

    // A copy keeps the files, also when the original is gone for good.
    let copy = client.app.write(move |db, c| library::apply(db, c, Action::Copy { id })).await.unwrap().id;
    client.app.write(move |db, c| library::apply(db, c, Action::Delete { id })).await.unwrap();
    client.app.write(|db, _| library::empty_trash(db)).await.unwrap();
    client.app.close().await;
    client.app.open().await.unwrap();
    assert_eq!(http::send(&client.app, copy, |_| {}).await.unwrap().status, Some(200));

    std::fs::remove_file(path).unwrap();
    let error = http::send(&client.app, copy, |_| {}).await.unwrap_err().to_string();
    assert!(error.contains("“a.csv” is not on this computer"), "{error}");
}

#[tokio::test]
async fn saved_responses_survive_cleaning_up() {
    let (url, _) = server(|_| answer("200 OK", "", &[b'x'; 400_000])).await;
    let client = Client::new().await;
    let id = client.request(get(&url)).await;
    let mut ids = Vec::new();
    for _ in 0..2 {
        ids.push(http::send(&client.app, id, |_| {}).await.unwrap().id);
    }
    let keep = ids[0];
    let kept = client.app.write(move |db, _| responses::set_name(db, keep, Some(" Example "))).await.unwrap();
    assert_eq!(kept.name.as_deref(), Some("Example"));
    assert_eq!(client.app.read(move |db| responses::history(db, id, None)).await.unwrap().responses.len(), 1);
    let before = client.app.read(responses::storage).await.unwrap();
    assert_eq!((before.history_count, before.saved_count, before.saved_size), (1, 1, 400_000));
    client.app.write(|db, _| responses::delete_older(db, i64::MAX)).await.unwrap();
    client.app.database().await.unwrap().compact().await.unwrap();
    let after = client.app.read(responses::storage).await.unwrap();
    assert_eq!((after.history_count, after.saved_count, after.free), (0, 1, 0));
    assert_eq!(client.app.read(move |db| responses::saved(db, id)).await.unwrap().len(), 1);
}

#[tokio::test]
async fn long_texts_are_shown_in_parts() {
    // Characters of three bytes, so that a part would end inside of one.
    let text = "€".repeat(500_000);
    let body = text.clone().into_bytes();
    let (url, _) = server(move |_| answer("200 OK", "Content-Type: text/plain\r\n", &body)).await;
    let client = Client::new().await;
    let id = client.send(get(&url)).await.id;
    let mut shown = String::new();
    let mut offset = Some(0);
    while let Some(start) = offset {
        let part = client.app.read(move |db| http::view(db, id, start, false)).await.unwrap();
        shown += &part.text;
        offset = part.next;
    }
    assert!(shown == text);
    let whole = client.app.read(move |db| http::view(db, id, 0, true)).await.unwrap();
    assert!(whole.next.is_none() && whole.text == text);
}
