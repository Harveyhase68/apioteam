//! What Dropbox does according to its documentation, as far as it is needed.

use super::dropbox::{Dropbox, TEST_SERVER};
use super::files::{Condition, FileProvider, FileStore, MANIFEST};
use super::git_server::{change, contents, contract, receive};
use super::provider::*;
use crate::http::SignInStep;
use aws_lc_rs::digest::{SHA256, digest};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine};
use reqwest::Url;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

const PAGE: usize = 100;

#[derive(Default)]
pub struct Service {
    pub files: BTreeMap<String, (String, Vec<u8>)>,
    counter: usize,
    /// The account that is signed in in the browser.
    pub account: String,
    /// Code, challenge, address of the application, account.
    codes: HashMap<String, (String, String, String)>,
    /// Refresh tokens and their accounts.
    pub sign_ins: HashMap<String, String>,
    access: HashMap<String, String>,
    /// The next answers, instead of doing something.
    pub refuse: Vec<(u16, &'static str, Value)>,
    /// Another computer replaces the manifest right before the next upload of it.
    pub interfere: bool,
    pub log: Vec<String>,
}

struct Answer {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

fn answer(status: u16, value: &Value) -> Answer {
    Answer { status, headers: String::new(), body: value.to_string().into_bytes() }
}

/// Errors contain all nested reasons, and a text for people.
fn refused(error: &Value) -> Answer {
    answer(409, &json!({ "error_summary": "text/for/people/..", "error": error }))
}

fn missing() -> Answer {
    refused(&json!({ ".tag": "path", "path": { ".tag": "not_found" } }))
}

impl Service {
    fn next(&mut self, prefix: &str) -> String {
        self.counter += 1;
        format!("{prefix}{:09x}", self.counter)
    }

    fn put(&mut self, path: &str, bytes: Vec<u8>) -> Value {
        let rev = self.next("");
        let size = bytes.len();
        self.files.insert(path.to_lowercase(), (rev.clone(), bytes));
        json!({ "path_lower": path.to_lowercase(), "path_display": path, "rev": rev, "size": size })
    }

    fn token(&mut self, form: &HashMap<String, String>) -> Answer {
        assert_eq!(form["client_id"], "pwcfnany5pt1hiy");
        assert!(!form.contains_key("client_secret"));
        let invalid = answer(400, &json!({ "error": "invalid_grant", "error_description": "no" }));
        let access = self.next("access");
        let mut tokens = json!({ "access_token": access, "token_type": "bearer", "expires_in": 14400 });
        let refresh = if form["grant_type"] == "authorization_code" {
            let Some((challenge, callback, account)) = self.codes.remove(&form["code"]) else {
                return invalid;
            };
            let hash = BASE64_URL_SAFE_NO_PAD.encode(digest(&SHA256, form["code_verifier"].as_bytes()));
            if hash != challenge || callback != form["redirect_uri"] {
                return invalid;
            }
            let refresh = self.next("refresh");
            tokens["refresh_token"] = refresh.clone().into();
            tokens["account_id"] = account.clone().into();
            self.sign_ins.insert(refresh.clone(), account);
            refresh
        } else {
            form["refresh_token"].clone()
        };
        if !self.sign_ins.contains_key(&refresh) {
            return invalid;
        }
        self.access.insert(access, refresh);
        answer(200, &tokens)
    }

    fn list(&self, start: usize) -> Answer {
        let mut entries = vec![json!({ ".tag": "folder", "path_lower": "/projects" })];
        entries.extend(self.files.iter().map(|(path, (rev, bytes))| {
            json!({ ".tag": "file", "path_lower": path, "rev": rev, "size": bytes.len() })
        }));
        let page: Vec<_> = entries.iter().skip(start).take(PAGE).collect();
        let next = start + PAGE;
        answer(200, &json!({ "entries": page, "cursor": next.to_string(), "has_more": next < entries.len() }))
    }

    fn upload(&mut self, argument: &Value, bytes: Vec<u8>) -> Answer {
        assert_eq!((&argument["autorename"], &argument["strict_conflict"]), (&json!(false), &json!(true)));
        let path = argument["path"].as_str().unwrap();
        if path.ends_with(MANIFEST) && std::mem::take(&mut self.interfere) {
            self.put(path, b"{\"other\":1}".to_vec());
        }
        let current = self.files.get(&path.to_lowercase()).map(|(rev, _)| rev.as_str());
        let expected = match argument["mode"].as_str() {
            Some("add") => None,
            _ => Some(argument["mode"]["update"].as_str().unwrap()),
        };
        if current != expected {
            let conflict = json!({ ".tag": "conflict", "conflict": { ".tag": "file" } });
            return refused(&json!({ ".tag": "path", "reason": conflict, "upload_session_id": "x" }));
        }
        let file = self.put(path, bytes);
        answer(200, &file)
    }

    fn delete(&mut self, argument: &Value) -> Answer {
        let path = argument["path"].as_str().unwrap().to_lowercase();
        let Some((rev, _)) = self.files.get(&path) else {
            return refused(&json!({ ".tag": "path_lookup", "path_lookup": { ".tag": "not_found" } }));
        };
        if argument["parent_rev"] != json!(rev) {
            let conflict = json!({ ".tag": "conflict", "conflict": { ".tag": "file" } });
            return refused(&json!({ ".tag": "path_write", "path_write": conflict }));
        }
        self.files.remove(&path);
        answer(200, &json!({ "metadata": {} }))
    }

    fn respond(&mut self, path: &str, head: &str, body: Vec<u8>) -> Answer {
        self.log.push(path.into());
        if path == "/oauth2/token" {
            let form = Url::parse(&format!("http://form/?{}", String::from_utf8(body).unwrap())).unwrap();
            return self.token(&form.query_pairs().into_owned().collect());
        }
        let find = |name: &str| {
            head.lines().find_map(|line| {
                let (key, value) = line.split_once(": ")?;
                key.eq_ignore_ascii_case(name).then(|| value.to_owned())
            })
        };
        let access = find("authorization").unwrap().replace("Bearer ", "");
        let Some(refresh) = self.access.get(&access).filter(|token| self.sign_ins.contains_key(*token))
        else {
            return answer(401, &json!({ "error": { ".tag": "invalid_access_token" } }));
        };
        if path == "/2/auth/token/revoke" {
            let refresh = refresh.clone();
            self.sign_ins.remove(&refresh);
            return answer(200, &Value::Null);
        }
        if let Some((status, headers, error)) = self.refuse.pop() {
            return Answer { headers: headers.into(), ..answer(status, &json!({ "error": error })) };
        }
        let argument = find("dropbox-api-arg").map_or(body.clone(), String::into_bytes);
        let argument: Value = serde_json::from_slice(&argument).unwrap();
        match path {
            "/2/files/list_folder" => {
                assert_eq!((&argument["path"], &argument["recursive"]), (&json!(""), &json!(true)));
                self.list(0)
            }
            "/2/files/list_folder/continue" => {
                self.list(argument["cursor"].as_str().unwrap().parse().unwrap())
            }
            "/2/files/download" => {
                assert!(body.is_empty());
                match self.files.get(argument["path"].as_str().unwrap()) {
                    Some((rev, bytes)) => Answer {
                        status: 200,
                        headers: format!("Dropbox-API-Result: {}\r\n", json!({ "rev": rev })),
                        body: bytes.clone(),
                    },
                    None => missing(),
                }
            }
            "/2/files/upload" => self.upload(&argument, body),
            "/2/files/delete_v2" => self.delete(&argument),
            _ => panic!("unknown address {path}"),
        }
    }
}

/// A server that is used by all providers of this test.
pub async fn serve() -> Arc<Mutex<Service>> {
    let service = Arc::new(Mutex::new(Service { account: "dbid:me".into(), ..Default::default() }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    TEST_SERVER.set(Some(format!("http://{}", listener.local_addr().unwrap())));
    let shared = Arc::clone(&service);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let service = Arc::clone(&shared);
            tokio::spawn(async move {
                let Some((head, body)) = receive(&mut socket).await else { return };
                let path = head.split(' ').nth(1).unwrap().to_owned();
                let Answer { status, headers, body } = service.lock().unwrap().respond(&path, &head, body);
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Length: {length}\r\n{headers}\r\n"
                );
                drop(socket.write_all(&[head.as_bytes(), &body].concat()).await);
            });
        }
    });
    service
}

/// The user signs in and agrees.
pub fn browser(service: &Arc<Mutex<Service>>) -> impl Fn(SignInStep) + Send + use<> {
    let service = Arc::clone(service);
    move |step| {
        let page = Url::parse(&step.url).unwrap();
        assert_eq!(page.path(), "/oauth2/authorize");
        let query: HashMap<_, _> = page.query_pairs().into_owned().collect();
        assert_eq!((&*query["token_access_type"], &*query["code_challenge_method"]), ("offline", "S256"));
        assert!(query["redirect_uri"].starts_with("http://localhost:"));
        let mut service = service.lock().unwrap();
        let code = service.next("code");
        let details =
            (query["code_challenge"].clone(), query["redirect_uri"].clone(), service.account.clone());
        service.codes.insert(code.clone(), details);
        let mut callback = Url::parse(&query["redirect_uri"].replace("localhost", "127.0.0.1")).unwrap();
        callback.query_pairs_mut().append_pair("code", &code).append_pair("state", &query["state"]);
        tokio::spawn(reqwest::get(callback));
    }
}

fn lock(service: &Mutex<Service>) -> MutexGuard<'_, Service> {
    service.lock().unwrap()
}

async fn signed_in() -> (Arc<Mutex<Service>>, FileProvider<Dropbox>) {
    let service = serve().await;
    lock(&service).sign_ins.insert("mine".into(), "dbid:me".into());
    (service, FileProvider(Dropbox::new("mine".into()).unwrap()))
}

#[tokio::test]
async fn dropbox_fulfils_the_contract() {
    let (service, provider) = signed_in().await;
    contract(&provider).await;
    let service = lock(&service);
    assert!(service.files.keys().all(|path| !path.starts_with("/locks/")), "a lock was left");
    assert_eq!(service.log.iter().filter(|path| *path == "/oauth2/token").count(), 1);
}

#[tokio::test]
async fn dropbox_notices_a_faster_client() {
    let (service, provider) = signed_in().await;
    let empty = provider.list().await.unwrap();
    provider.commit(change(&empty, &[], &[], "{}")).await.unwrap();
    let listing = provider.list().await.unwrap();
    lock(&service).interfere = true;
    let changes = change(&listing, &[("projects/p/a.json", b"{}")], &[], "{\"mine\":1}");
    assert_eq!(provider.commit(changes).await.unwrap(), CommitOutcome::Stale);
    assert_eq!(contents(&provider).await[MANIFEST], b"{\"other\":1}");
}

#[tokio::test]
async fn files_are_only_replaced_in_the_version_that_was_read() {
    let (_, FileProvider(store)) = signed_in().await;
    let path = RepoPath::new("projects/a.json").unwrap();
    let same = Contents::Bytes(Arc::new(b"same".to_vec()));
    let old = store.write(&path, &same, Condition::Missing).await.unwrap().unwrap();
    assert_eq!(store.write(&path, &same, Condition::Missing).await.unwrap(), None);
    let new = store.write(&path, &same, Condition::Is(old.clone())).await.unwrap().unwrap();
    assert_eq!(store.write(&path, &same, Condition::Is(old.clone())).await.unwrap(), None);
    assert!(!store.delete(&path, &old).await.unwrap());
    assert!(store.delete(&path, &new).await.unwrap());
    assert!(store.delete(&path, &new).await.unwrap());
    assert_eq!(store.write(&path, &same, Condition::Is(new)).await.unwrap(), None);

    // Large files are not kept in memory.
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), vec![7; 3_000_000]).unwrap();
    let large = Contents::File(Arc::new(file.into_temp_path()));
    store.write(&path, &large, Condition::Missing).await.unwrap().unwrap();
    let mut bytes = Vec::new();
    store.read(&path, &mut bytes).await.unwrap().unwrap();
    assert_eq!(bytes, vec![7; 3_000_000]);
}

#[tokio::test]
async fn dropbox_says_what_is_wrong() {
    let (service, provider) = signed_in().await;
    let refuse = |answers: Vec<(u16, &'static str, Value)>| lock(&service).refuse = answers;
    // What was not accepted yet is sent again.
    let busy = json!({ ".tag": "path", "reason": { ".tag": "too_many_write_operations" } });
    refuse(vec![
        (409, "", busy),
        (429, "Retry-After: 1\r\n", Value::Null),
        (401, "", json!({ ".tag": "expired_access_token" })),
    ]);
    provider.list().await.unwrap();
    assert!(lock(&service).refuse.is_empty());

    refuse(vec![(429, "Retry-After: 300\r\n", Value::Null)]);
    assert!(matches!(provider.list().await, Err(ProviderError::RateLimited { retry_after: Some(_) })));
    refuse(vec![(401, "", json!({ ".tag": "missing_scope", "required_scope": "files.content.read" }))]);
    assert!(matches!(provider.list().await, Err(ProviderError::Forbidden(_))));
    refuse(vec![(500, "", Value::Null)]);
    assert!(matches!(provider.list().await, Err(ProviderError::Unexpected(_))));
    let full = json!({ ".tag": "path", "reason": { ".tag": "insufficient_space" } });
    refuse(vec![(409, "", full)]);
    let (path, nothing) = (RepoPath::new("projects/a.json").unwrap(), Contents::Bytes(Arc::default()));
    let written = provider.0.write(&path, &nothing, Condition::Missing).await;
    assert!(matches!(written, Err(ProviderError::QuotaExceeded)));
    // The user removed the application in the settings of Dropbox.
    lock(&service).sign_ins.clear();
    assert!(matches!(provider.list().await, Err(ProviderError::SignedOut(_))));
    let again = FileProvider(Dropbox::new("mine".into()).unwrap());
    assert!(matches!(again.list().await, Err(ProviderError::SignedOut(_))));
}
