//! What GitHub and GitLab do, as far as the providers need it, and the
//! tests that every provider has to pass.

use super::files::{FileProvider, MANIFEST};
use super::folder::FolderStore;
use super::git::{GitHub, GitLab};
use super::provider::*;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::Url;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

type Files = BTreeMap<String, Vec<u8>>;

#[derive(Default)]
pub struct Host {
    head: Option<String>,
    commits: HashMap<String, (Vec<String>, Files)>,
    trees: HashMap<String, Files>,
    blobs: HashMap<String, Vec<u8>>,
    /// The last commit that changed the manifest.
    manifest: Option<String>,
    counter: usize,
    /// Another computer publishes something right before the next commit.
    pub interfere: bool,
    /// Answers everything with this status.
    pub broken: Option<(u16, &'static str)>,
    pub log: Vec<String>,
}

struct Answer(u16, String, Vec<u8>);

fn ok(value: &Value) -> Answer {
    Answer(200, String::new(), value.to_string().into_bytes())
}

fn error(status: u16, message: &str) -> Answer {
    Answer(status, String::new(), json!({ "message": message }).to_string().into_bytes())
}

impl Host {
    fn id(&mut self) -> String {
        self.counter += 1;
        format!("{:040x}", self.counter)
    }

    fn publish(&mut self, files: Files) -> String {
        let id = self.id();
        let old = self.head.as_ref().map(|head| self.commits[head].1.clone()).unwrap_or_default();
        if old.get(MANIFEST) != files.get(MANIFEST) {
            self.manifest = Some(id.clone());
        }
        for bytes in files.values() {
            self.blobs.insert(super::git::blob_id(bytes), bytes.clone());
        }
        self.commits.insert(id.clone(), (self.head.iter().cloned().collect(), files));
        self.head = Some(id.clone());
        id
    }

    fn interfere(&mut self) {
        if std::mem::take(&mut self.interfere) {
            let mut files = self.head.as_ref().map(|head| self.commits[head].1.clone()).unwrap_or_default();
            files.insert(MANIFEST.into(), b"{\"other\":1}".to_vec());
            self.publish(files);
        }
    }

    fn archive(&self, commit: &str) -> Answer {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.add_directory("name-123/", options).unwrap();
        for (path, bytes) in &self.commits[commit].1 {
            zip.start_file(format!("name-123/{path}"), options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        Answer(200, String::new(), zip.finish().unwrap().into_inner())
    }

    fn github(&mut self, method: &str, path: &[&str], body: &Value) -> Answer {
        let get = |body: &Value, key: &str| body[key].as_str().unwrap().to_owned();
        match (method, path) {
            ("GET", []) => ok(&json!({ "private": true, "permissions": { "push": true } })),
            ("GET", ["git", "ref", "heads", "main"]) => match &self.head {
                Some(head) => ok(&json!({ "object": { "sha": head } })),
                None => error(409, "Git Repository is empty."),
            },
            ("PUT", ["contents", name]) if self.head.is_none() => {
                let content = BASE64.decode(get(body, "content")).unwrap();
                let id = self.publish(Files::from([((*name).to_owned(), content)]));
                ok(&json!({ "commit": { "sha": id } }))
            }
            ("GET", ["git", "trees", commit]) => {
                let entry = |(path, bytes): (&String, &Vec<u8>)| {
                    let id = super::git::blob_id(bytes);
                    json!({ "path": path, "type": "blob", "sha": id, "size": bytes.len() })
                };
                let tree: Vec<Value> = self.commits[*commit].1.iter().map(entry).collect();
                ok(&json!({ "truncated": false, "tree": tree }))
            }
            ("GET", ["git", "blobs", id]) => Answer(200, String::new(), self.blobs[*id].clone()),
            ("GET", ["zipball", commit]) => self.archive(commit),
            ("GET", ["git", "commits", id]) => {
                self.trees.insert(format!("t{id}"), self.commits[*id].1.clone());
                ok(&json!({ "tree": { "sha": format!("t{id}") } }))
            }
            ("POST", ["git", "blobs"]) => {
                let bytes = BASE64.decode(get(body, "content")).unwrap();
                let id = super::git::blob_id(&bytes);
                self.blobs.insert(id.clone(), bytes);
                ok(&json!({ "sha": id }))
            }
            ("POST", ["git", "trees"]) => {
                let mut files = self.trees[body["base_tree"].as_str().unwrap()].clone();
                for item in body["tree"].as_array().unwrap() {
                    let path = get(item, "path");
                    if let Some(text) = item["content"].as_str() {
                        files.insert(path, text.into());
                    } else if let Some(id) = item["sha"].as_str() {
                        files.insert(path, self.blobs[id].clone());
                    } else if files.remove(&path).is_none() {
                        return error(422, "GitRPC::BadObjectState");
                    }
                }
                let id = self.id();
                self.trees.insert(id.clone(), files);
                ok(&json!({ "sha": id }))
            }
            ("POST", ["git", "commits"]) => {
                let id = self.id();
                let files = self.trees[body["tree"].as_str().unwrap()].clone();
                let parent = body["parents"][0].as_str().unwrap().to_owned();
                self.commits.insert(id.clone(), (vec![parent], files));
                ok(&json!({ "sha": id }))
            }
            ("PATCH", ["git", "refs", "heads", "main"]) => {
                assert_eq!(body["force"], json!(false));
                self.interfere();
                let id = get(body, "sha");
                if self.commits[&id].0.first() != self.head.as_ref() {
                    return error(422, "Update is not a fast forward");
                }
                for bytes in self.commits[&id].1.values() {
                    self.blobs.insert(super::git::blob_id(bytes), bytes.clone());
                }
                self.head = Some(id);
                ok(&json!({}))
            }
            _ => error(404, "Not Found"),
        }
    }

    fn gitlab(&mut self, method: &str, path: &[&str], url: &Url, body: &Value) -> Answer {
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        match (method, path) {
            ("GET", []) => ok(&json!({ "visibility": "private", "empty_repo": self.head.is_none() })),
            ("GET", ["repository", "branches", "main"]) => match &self.head {
                Some(head) => ok(&json!({ "commit": { "id": head } })),
                None => error(404, "404 Branch Not Found"),
            },
            ("GET", ["repository", "tree"]) => {
                let files = &self.commits[&query["ref"]].1;
                let start: usize = query.get("page_token").map_or(0, |token| token.parse().unwrap());
                let entry = |(path, bytes): (&String, &Vec<u8>)| json!({ "path": path, "type": "blob", "id": super::git::blob_id(bytes) });
                let page: Vec<Value> = files.iter().skip(start).take(100).map(entry).collect();
                let mut header = String::new();
                if files.len() > start + 100 {
                    let mut next = url.clone();
                    next.set_query(Some(&format!("ref={}&page_token={}", query["ref"], start + 100)));
                    header = format!("Link: <{next}>; rel=\"next\"\r\n");
                }
                Answer(200, header, Value::from(page).to_string().into_bytes())
            }
            ("GET", ["repository", "blobs", id, "raw"]) => {
                Answer(200, String::new(), self.blobs[*id].clone())
            }
            ("GET", ["repository", "archive.zip"]) => self.archive(&query["sha"]),
            ("GET", ["repository", "files", MANIFEST]) => ok(&json!({ "last_commit_id": self.manifest })),
            ("POST", ["repository", "commits"]) => {
                self.interfere();
                let mut files =
                    self.head.as_ref().map(|head| self.commits[head].1.clone()).unwrap_or_default();
                for action in body["actions"].as_array().unwrap() {
                    let path = action["file_path"].as_str().unwrap().to_owned();
                    let content = || BASE64.decode(action["content"].as_str().unwrap()).unwrap();
                    if action.get("last_commit_id").is_some_and(|id| id.as_str() != self.manifest.as_deref())
                    {
                        return error(400, "You are attempting to update a file that has changed.");
                    }
                    match action["action"].as_str().unwrap() {
                        "create" if files.contains_key(&path) => {
                            return error(400, "A file with this name already exists");
                        }
                        "create" => drop(files.insert(path, content())),
                        "update" => assert!(files.insert(path, content()).is_some()),
                        _ => assert!(files.remove(&path).is_some()),
                    }
                }
                let id = self.publish(files);
                ok(&json!({ "id": id }))
            }
            _ => error(404, "404 Not Found"),
        }
    }

    fn answer(&mut self, method: &str, url: &Url, body: &Value) -> Answer {
        if let Some((status, headers)) = self.broken {
            return Answer(status, headers.into(), b"{\"message\":\"no\"}".to_vec());
        }
        let path: Vec<String> = url.path_segments().unwrap().map(Into::into).collect();
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        match path[..] {
            ["repos", "me", "name", ref path @ ..] => self.github(method, path, body),
            ["api", "v4", "projects", "group%2Fname", ref path @ ..] => self.gitlab(method, path, url, body),
            _ => error(404, "Not Found"),
        }
    }
}

/// Returns the address.
pub async fn serve(host: Arc<Mutex<Host>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let base = Url::parse(&address).unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (host, base) = (Arc::clone(&host), base.clone());
            tokio::spawn(async move {
                let Some((head, body)) = receive(&mut socket).await else { return };
                let mut first = head.lines().next().unwrap().split(' ');
                let (method, path) = (first.next().unwrap(), first.next().unwrap());
                let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let answer = {
                    let mut host = host.lock().unwrap();
                    host.log.push(format!("{method} {path}"));
                    if head.to_lowercase().contains("authorization: bearer secret") {
                        host.answer(method, &base.join(path).unwrap(), &body)
                    } else {
                        error(401, "Bad credentials")
                    }
                };
                let Answer(status, headers, body) = answer;
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Length: {length}\r\n{headers}\r\n"
                );
                drop(socket.write_all(&[head.as_bytes(), &body].concat()).await);
            });
        }
    });
    address
}

pub async fn receive(socket: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut data = Vec::new();
    loop {
        if let Some(end) = data.windows(4).position(|part| part == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..end]).into_owned();
            let length = head
                .lines()
                .find_map(|line| line.to_lowercase().strip_prefix("content-length: ")?.parse::<usize>().ok());
            if data.len() >= end + 4 + length.unwrap_or(0) {
                return Some((head, data.split_off(end + 4)));
            }
        }
        if socket.read_buf(&mut data).await.ok()? == 0 {
            return None;
        }
    }
}

fn path(text: &str) -> RepoPath {
    RepoPath::new(text).unwrap()
}

pub fn change(based_on: &Listing, put: &[(&str, &[u8])], delete: &[&str], manifest: &str) -> ChangeSet {
    ChangeSet {
        put: put.iter().map(|(p, bytes)| (path(p), Contents::Bytes(Arc::new(bytes.to_vec())))).collect(),
        delete: delete.iter().map(|p| path(p)).collect(),
        manifest: Arc::new(manifest.into()),
        based_on: Arc::new(based_on.clone()),
        client_id: Uuid::new_v4(),
        summary: "test".into(),
    }
}

pub async fn contents(provider: &dyn StorageProvider) -> Files {
    let mut files = Files::new();
    for entry in provider.list().await.unwrap().entries {
        if entry.path.as_str() == "README.md" {
            continue;
        }
        let mut bytes = Vec::new();
        provider.read(&entry, &mut bytes).await.unwrap();
        files.insert(entry.path.to_string(), bytes);
    }
    files
}

/// Every provider behaves like this.
pub async fn contract(provider: &dyn StorageProvider) {
    let empty = provider.list().await.unwrap();
    assert_eq!(empty, Listing { version: None, entries: Vec::new() });
    assert_eq!(provider.version().await.unwrap(), None);

    // A new repository, with something that is not text.
    let binary = [0, 159, 146, 150];
    let asset = "projects/p/assets/a.bin";
    let changes = change(&empty, &[("projects/p/a.json", b"{}"), (asset, &binary)], &[], "{\"n\":1}");
    let CommitOutcome::Committed { version, files } = provider.commit(changes).await.unwrap() else {
        panic!("stale")
    };
    assert_eq!(provider.version().await.unwrap(), Some(version.clone()));
    let first = provider.list().await.unwrap();
    assert_eq!(first.version, Some(version));
    // The versions of a commit are the ones that a listing shows later.
    for (path, version) in files {
        assert_eq!(first.entries.iter().find(|entry| entry.path == path).unwrap().version, version, "{path}");
    }
    let expected = Files::from([
        ("projects/p/a.json".into(), b"{}".to_vec()),
        (asset.into(), binary.to_vec()),
        (MANIFEST.into(), b"{\"n\":1}".to_vec()),
    ]);
    assert_eq!(contents(provider).await, expected);

    // Changing, adding and deleting at once.
    let put: &[(&str, &[u8])] = &[("projects/p/a.json", b"{\"a\":1}"), ("projects/q/b.json", b"[]")];
    let changes = change(&first, put, &[asset, "projects/p/unknown.json"], "{\"n\":2}");
    assert!(matches!(provider.commit(changes).await.unwrap(), CommitOutcome::Committed { .. }));
    let expected = Files::from([
        ("projects/p/a.json".into(), b"{\"a\":1}".to_vec()),
        ("projects/q/b.json".into(), b"[]".to_vec()),
        (MANIFEST.into(), b"{\"n\":2}".to_vec()),
    ]);
    assert_eq!(contents(provider).await, expected);

    // Whoever knows an old state cannot publish.
    let changes = change(&first, &[("projects/p/a.json", b"old")], &[], "{\"n\":3}");
    assert_eq!(provider.commit(changes).await.unwrap(), CommitOutcome::Stale);
    assert_eq!(contents(provider).await, expected);

    // More than fits on one page.
    let names: Vec<String> = (0..250).map(|n| format!("projects/p/{n:03}.json")).collect();
    let put: Vec<(&str, &[u8])> = names.iter().map(|name| (name.as_str(), name.as_bytes())).collect();
    let changes = change(&provider.list().await.unwrap(), &put, &[], "{\"n\":4}");
    assert!(matches!(provider.commit(changes).await.unwrap(), CommitOutcome::Committed { .. }));
    let all = contents(provider).await;
    assert_eq!(all.len(), 253);
    assert!(names.iter().all(|name| all[name] == name.as_bytes()));
}

fn providers(address: &str, token: &str) -> [Box<dyn StorageProvider>; 2] {
    [
        Box::new(GitHub::new(address, "me/name", "main", token.into()).unwrap()),
        Box::new(GitLab::new(address, "group/name", "main", token.into()).unwrap()),
    ]
}

#[tokio::test]
async fn folders_fulfil_the_contract() {
    let folder = tempfile::tempdir().unwrap();
    contract(&FileProvider(FolderStore::new(folder.path().into(), false))).await;
}

#[tokio::test]
async fn git_services_fulfil_the_contract() {
    for index in 0..2 {
        let host = Arc::new(Mutex::new(Host::default()));
        let address = serve(Arc::clone(&host)).await;
        contract(&*providers(&address, "secret")[index]).await;
        let log = host.lock().unwrap().log.clone();
        // Many files come as one archive.
        assert_eq!(log.iter().filter(|line| line.contains("zip")).count(), 1);
        assert!(log.iter().filter(|line| line.contains("blobs/")).count() < 130, "{log:#?}");
    }
}

#[tokio::test]
async fn git_services_notice_a_faster_client() {
    for index in 0..2 {
        let host = Arc::new(Mutex::new(Host::default()));
        let address = serve(Arc::clone(&host)).await;
        let provider = &providers(&address, "secret")[index];
        let empty = provider.list().await.unwrap();
        provider.commit(change(&empty, &[], &[], "{}")).await.unwrap();
        let listing = provider.list().await.unwrap();
        host.lock().unwrap().interfere = true;
        let changes = change(&listing, &[("projects/p/a.json", b"{}")], &[], "{\"mine\":1}");
        assert_eq!(provider.commit(changes).await.unwrap(), CommitOutcome::Stale);
        assert_eq!(contents(&**provider).await[MANIFEST], b"{\"other\":1}");
    }
}

#[tokio::test]
async fn failures_say_what_to_do() {
    let host = Arc::new(Mutex::new(Host::default()));
    let address = serve(Arc::clone(&host)).await;
    for provider in providers(&address, "wrong") {
        assert!(matches!(provider.list().await, Err(ProviderError::Unauthorized)));
    }
    host.lock().unwrap().broken = Some((403, "Retry-After: 60\r\n"));
    for provider in providers(&address, "secret") {
        assert!(matches!(provider.list().await, Err(ProviderError::RateLimited { retry_after: Some(_) })));
    }
    host.lock().unwrap().broken = Some((403, ""));
    for provider in providers(&address, "secret") {
        assert!(matches!(provider.list().await, Err(ProviderError::Forbidden(_))));
    }
    // Tokens are never sent without encryption.
    assert!(GitLab::new("http://gitlab.example.com", "a/b", "main", "secret".into()).is_err());
    assert!(GitHub::new(&address, "https://example.com/a/b", "main", "secret".into()).is_err());
}
