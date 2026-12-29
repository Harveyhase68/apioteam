//! GitHub and GitLab over their REST interfaces: one synchronization is one commit.

use super::files::MANIFEST;
use super::provider::*;
use async_trait::async_trait;
use aws_lc_rs::digest::{Context, SHA1_FOR_LEGACY_USE_ONLY};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::TryStreamExt;
use reqwest::header::{self, HeaderMap};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, Url};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// More than this many files are cheaper as one archive than one by one.
const SINGLE_READS: usize = 100;
/// Texts are sent together in parts of this size.
const PART: usize = 4_000_000;
/// Larger files are read on their own, piece by piece.
const MAX_ARCHIVED: u64 = 100_000_000;
const README: &str = "# ApiOTeam repository\n\nThis branch is written by \
    [ApiOTeam](https://github.com/Harveyhase68/apioteam). Every synchronization is one commit.\n";

/// What to know before connecting.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Access {
    /// Everybody can read it.
    pub public: bool,
}

/// How Git names contents: the same bytes always have the same name.
pub(super) fn blob_id(bytes: &[u8]) -> String {
    let mut context = Context::new(&SHA1_FOR_LEGACY_USE_ONLY);
    context.update(format!("blob {}\0", bytes.len()).as_bytes());
    context.update(bytes);
    context.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

struct Rest {
    client: Client,
    base: Url,
    token: String,
    headers: HeaderMap,
    reads: Mutex<Reads>,
    downloading: tokio::sync::Mutex<()>,
}

/// Remembers how much was read, and an archive with everything once it is worth it.
#[derive(Default)]
struct Reads {
    head: Option<String>,
    count: usize,
    archive: Option<zip::ZipArchive<std::fs::File>>,
    tried: bool,
}

impl Rest {
    fn new(base: &str, token: String, headers: HeaderMap) -> Result<Self> {
        let unexpected = |error: &dyn std::fmt::Display| ProviderError::Unexpected(error.to_string());
        let base = Url::parse(base).map_err(|error| unexpected(&error))?;
        let local = matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if base.scheme() != "https" && !local {
            return Err(ProviderError::Forbidden("a token is only sent over https".into()));
        }
        let client = Client::builder()
            .user_agent("ApiOTeam")
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(60))
            .build()
            .map_err(|error| unexpected(&error))?;
        let (reads, downloading) = Default::default();
        Ok(Self { client, base, token, headers, reads, downloading })
    }

    /// `path` is made of parts, which are encoded.
    fn request(&self, method: Method, path: &[&str]) -> RequestBuilder {
        let mut url = self.base.clone();
        if let Ok(mut parts) = url.path_segments_mut() {
            parts.pop_if_empty().extend(path);
        }
        self.client.request(method, url).bearer_auth(&self.token).headers(self.headers.clone())
    }

    fn reads(&self) -> std::sync::MutexGuard<'_, Reads> {
        self.reads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn listed(&self, head: &str) {
        let mut reads = self.reads();
        if reads.head.as_deref() != Some(head) {
            *reads = Reads { head: Some(head.into()), ..Default::default() };
        }
    }

    /// Reads a file from the archive, if there is one or if it is time to get it.
    async fn read_archived(
        &self,
        entry: &RemoteEntry,
        archive: impl Fn(&str) -> RequestBuilder,
    ) -> Result<Option<Vec<u8>>> {
        let count = {
            let mut reads = self.reads();
            reads.count += 1;
            reads.count
        };
        if count <= SINGLE_READS {
            return Ok(None);
        }
        let _one_at_a_time = self.downloading.lock().await;
        let head = {
            let mut reads = self.reads();
            let first = !std::mem::replace(&mut reads.tried, true);
            reads.head.clone().filter(|_| first)
        };
        if let Some(head) = head {
            let mut answer = send(archive(&head).timeout(Duration::from_secs(1800))).await?.bytes_stream();
            let mut file = tokio::fs::File::from_std(tempfile::tempfile()?);
            while let Some(part) = answer.try_next().await.map_err(network)? {
                file.write_all(&part).await?;
            }
            file.flush().await?;
            let mut file = file.into_std().await;
            file.seek(SeekFrom::Start(0))?;
            // Without a usable archive, everything is read one by one.
            self.reads().archive = zip::ZipArchive::new(file).ok();
        }
        let mut reads = self.reads();
        let Some(archive) = &mut reads.archive else { return Ok(None) };
        // Everything is inside of one folder with a name of its own.
        let first = archive.name_for_index(0).and_then(|name| name.ok());
        let Some(name) = first
            .as_deref()
            .and_then(|first| first.split('/').next())
            .map(|folder| format!("{folder}/{}", entry.path))
        else {
            return Ok(None);
        };
        let Ok(mut file) = archive.by_name(&name) else { return Ok(None) };
        let mut bytes = Vec::new();
        file.by_ref().take(MAX_ARCHIVED).read_to_end(&mut bytes)?;
        // Attributes of the repository can change what is in archives.
        Ok((blob_id(&bytes) == entry.version.0).then_some(bytes))
    }
}

#[allow(clippy::needless_pass_by_value)]
fn network(error: reqwest::Error) -> ProviderError {
    let mut text = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        text = cause.to_string();
        source = cause.source();
    }
    ProviderError::Network(text)
}

async fn attempt(request: RequestBuilder) -> Result<Response> {
    request.send().await.map_err(|error| network(error.without_url()))
}

async fn send(request: RequestBuilder) -> Result<Response> {
    let response = attempt(request).await?;
    if response.status().is_success() { Ok(response) } else { Err(failure(response).await) }
}

async fn send_json(request: RequestBuilder) -> Result<Value> {
    send(request).await?.json().await.map_err(|error| network(error.without_url()))
}

async fn failure(response: Response) -> ProviderError {
    let status = response.status();
    let number = |name: &str| response.headers().get(name)?.to_str().ok()?.parse::<u64>().ok();
    let retry_after = number("retry-after").map(Duration::from_secs);
    let exhausted = number("x-ratelimit-remaining") == Some(0);
    let body = response.text().await.unwrap_or_default();
    let message = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|body| {
            let message = body.get("message").or_else(|| body.get("error"))?;
            Some(message.as_str().map_or_else(|| message.to_string(), Into::into))
        })
        .unwrap_or_else(|| status.to_string());
    let message: String = message.chars().take(200).collect();
    match status {
        StatusCode::UNAUTHORIZED => ProviderError::Unauthorized,
        StatusCode::TOO_MANY_REQUESTS => ProviderError::RateLimited { retry_after },
        StatusCode::FORBIDDEN if exhausted || retry_after.is_some() => {
            ProviderError::RateLimited { retry_after }
        }
        StatusCode::FORBIDDEN => ProviderError::Forbidden(message),
        StatusCode::NOT_FOUND => ProviderError::NotFound(message),
        StatusCode::INSUFFICIENT_STORAGE => ProviderError::QuotaExceeded,
        _ => ProviderError::Unexpected(format!("{message} ({})", status.as_u16())),
    }
}

fn text(value: &Value, pointer: &str) -> Result<String> {
    let text = value.pointer(pointer).and_then(Value::as_str);
    text.map(Into::into).ok_or_else(|| ProviderError::Unexpected("an incomplete answer".into()))
}

/// Files of a Git tree. Whatever else is in the repository is not ours.
fn entries(tree: &[Value], id: &str) -> Vec<RemoteEntry> {
    let entry = |item: &Value| {
        let path = RepoPath::new(item.get("path")?.as_str()?)?;
        let version = Version(item.get(id)?.as_str()?.into());
        let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
        (item.get("type")? == "blob").then_some(RemoteEntry { path, version, size })
    };
    let mut entries: Vec<RemoteEntry> = tree.iter().filter_map(entry).collect();
    entries.sort();
    entries
}

async fn copy(response: Response, target: Target<'_>) -> Result<()> {
    let mut stream = response.bytes_stream();
    while let Some(part) = stream.try_next().await.map_err(network)? {
        target.write_all(&part).await?;
    }
    Ok(())
}

pub struct GitHub {
    rest: Rest,
    owner: String,
    name: String,
    branch: String,
}

impl GitHub {
    /// `repository` is `owner/name`.
    pub fn new(base: &str, repository: &str, branch: &str, token: String) -> Result<Self> {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, header::HeaderValue::from_static("application/vnd.github+json"));
        headers.insert("x-github-api-version", header::HeaderValue::from_static("2022-11-28"));
        let (owner, name) = repository
            .split_once('/')
            .filter(|(owner, name)| !owner.is_empty() && !name.is_empty() && !name.contains('/'))
            .ok_or_else(|| ProviderError::NotFound("the repository is written as owner/name".into()))?;
        let rest = Rest::new(base, token, headers)?;
        Ok(Self { rest, owner: owner.into(), name: name.into(), branch: branch.into() })
    }

    fn request(&self, method: Method, path: &[&str]) -> RequestBuilder {
        let start = ["repos", &self.owner, &self.name];
        self.rest.request(method, &[&start, path].concat())
    }

    fn get(&self, path: &[&str]) -> RequestBuilder {
        self.request(Method::GET, path)
    }

    async fn post(&self, path: &[&str], body: Value) -> Result<Value> {
        send_json(self.request(Method::POST, path).json(&body)).await
    }

    pub async fn check(&self) -> Result<Access> {
        let answer = send_json(self.get(&[])).await?;
        if answer.pointer("/permissions/push") == Some(&Value::Bool(false)) {
            return Err(ProviderError::Forbidden("the token cannot write to this repository".into()));
        }
        Ok(Access { public: answer.get("private") == Some(&Value::Bool(false)) })
    }

    /// `None` if the repository is empty.
    async fn head(&self) -> Result<Option<String>> {
        let path = [&["git", "ref", "heads"][..], &self.branch.split('/').collect::<Vec<_>>()].concat();
        let response = attempt(self.get(&path).header(header::CACHE_CONTROL, "no-cache")).await?;
        if response.status() == StatusCode::CONFLICT {
            return Ok(None);
        }
        if response.status() == StatusCode::NOT_FOUND {
            // Tells whether the repository or only the branch is missing.
            send(self.get(&[])).await?;
            return Err(ProviderError::NotFound(format!("the branch {}", self.branch)));
        }
        if !response.status().is_success() {
            return Err(failure(response).await);
        }
        let answer: Value = response.json().await.map_err(network)?;
        text(&answer, "/object/sha").map(Some)
    }

    /// Creates the first commit, which the other interfaces need.
    async fn start(&self) -> Result<Option<String>> {
        let body = json!({ "message": "ApiOTeam: first commit", "content": BASE64.encode(README) });
        let answer = attempt(self.request(Method::PUT, &["contents", "README.md"]).json(&body)).await?;
        match answer.status() {
            // Someone else just did it.
            StatusCode::CONFLICT | StatusCode::UNPROCESSABLE_ENTITY => return Ok(None),
            status if !status.is_success() => return Err(failure(answer).await),
            _ => {}
        }
        // It is on the default branch, which can have another name.
        self.head().await
    }
}

#[async_trait]
impl StorageProvider for GitHub {
    fn guarantees(&self) -> Guarantees {
        Guarantees { atomic: true, exclusive: true, copied: false, max_file_size: Some(100_000_000) }
    }

    async fn version(&self) -> Result<Option<Version>> {
        Ok(self.head().await?.map(Version))
    }

    async fn list(&self) -> Result<Listing> {
        let Some(head) = self.head().await? else {
            return Ok(Listing { version: None, entries: Vec::new() });
        };
        self.rest.listed(&head);
        let tree = send_json(self.get(&["git", "trees", &head]).query(&[("recursive", "1")])).await?;
        if tree.get("truncated") == Some(&Value::Bool(true)) {
            return Err(ProviderError::Unexpected("the repository has too many files for GitHub".into()));
        }
        let files = tree.get("tree").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        Ok(Listing { version: Some(Version(head)), entries: entries(files, "sha") })
    }

    async fn read(&self, entry: &RemoteEntry, target: Target<'_>) -> Result<()> {
        let archive = |head: &str| self.get(&["zipball", head]);
        if let Some(bytes) = self.rest.read_archived(entry, archive).await? {
            return Ok(target.write_all(&bytes).await?);
        }
        let mut request = self.get(&["git", "blobs", &entry.version.0]).build().map_err(network)?;
        let raw = header::HeaderValue::from_static("application/vnd.github.raw+json");
        request.headers_mut().insert(header::ACCEPT, raw);
        let request = RequestBuilder::from_parts(self.rest.client.clone(), request);
        copy(send(request).await?, target).await
    }

    async fn commit(&self, changes: ChangeSet) -> Result<CommitOutcome> {
        let head = self.head().await?;
        if head.as_deref() != changes.based_on.version.as_ref().map(|version| version.0.as_str()) {
            return Ok(CommitOutcome::Stale);
        }
        let head = match head {
            Some(head) => head,
            None => match self.start().await? {
                Some(head) => head,
                None => return Ok(CommitOutcome::Stale),
            },
        };
        let commit = send_json(self.get(&["git", "commits", &head])).await?;
        let mut tree = text(&commit, "/tree/sha")?;

        let mut files = Vec::new();
        let mut parts = vec![(0, Vec::new())];
        let manifest = (RepoPath::new(MANIFEST), Contents::Bytes(changes.manifest));
        let put = changes.put.into_iter().map(|(path, contents)| (Some(path), contents));
        for (path, contents) in put.chain([manifest]) {
            let Some(path) = path else { continue };
            let is_text = path.as_str().ends_with(".json");
            let bytes = contents.bytes().await?;
            let id = blob_id(&bytes);
            files.push((path.clone(), Version(id.clone())));
            let mut item = json!({ "path": path.as_str(), "mode": "100644", "type": "blob" });
            let mut size = 100;
            // Texts are sent with the tree, because the number of requests is limited.
            match String::from_utf8(bytes) {
                Ok(text) if is_text => {
                    size += text.len();
                    item["content"] = text.into();
                }
                other => {
                    let bytes = other.map_or_else(std::string::FromUtf8Error::into_bytes, String::into_bytes);
                    let body = json!({ "content": BASE64.encode(bytes), "encoding": "base64" });
                    self.post(&["git", "blobs"], body).await?;
                    item["sha"] = id.into();
                }
            }
            if parts[parts.len() - 1].0 + size > PART {
                parts.push((0, Vec::new()));
            }
            let last = parts.len() - 1;
            parts[last].0 += size;
            parts[last].1.push(item);
        }
        let last = parts.len() - 1;
        // Deleting what is not there is an error.
        let existing: HashSet<&RepoPath> = changes.based_on.entries.iter().map(|entry| &entry.path).collect();
        for path in changes.delete.iter().filter(|path| existing.contains(path)) {
            parts[last]
                .1
                .push(json!({ "path": path.as_str(), "mode": "100644", "type": "blob", "sha": null }));
        }
        for (_, items) in parts {
            let body = json!({ "base_tree": tree, "tree": items });
            tree = text(&self.post(&["git", "trees"], body).await?, "/sha")?;
        }

        let body = json!({ "message": changes.summary, "tree": tree, "parents": [head] });
        let new = text(&self.post(&["git", "commits"], body).await?, "/sha")?;
        let path = [&["git", "refs", "heads"][..], &self.branch.split('/').collect::<Vec<_>>()].concat();
        let body = json!({ "sha": new, "force": false });
        let answer = attempt(self.request(Method::PATCH, &path).json(&body)).await?;
        if matches!(answer.status(), StatusCode::CONFLICT | StatusCode::UNPROCESSABLE_ENTITY) {
            // Rejected because someone was faster, or because of a rule for this branch.
            let error = failure(answer).await;
            return if self.head().await?.as_ref() == Some(&head) {
                Err(error)
            } else {
                Ok(CommitOutcome::Stale)
            };
        }
        if !answer.status().is_success() {
            return Err(failure(answer).await);
        }
        Ok(CommitOutcome::Committed { version: Version(new), files })
    }
}

pub struct GitLab {
    rest: Rest,
    project: String,
    branch: String,
}

impl GitLab {
    /// `project` is its path with all groups, or its number.
    pub fn new(address: &str, project: &str, branch: &str, token: String) -> Result<Self> {
        let base = format!("{}/api/v4", address.trim_end_matches('/'));
        let rest = Rest::new(&base, token, HeaderMap::new())?;
        Ok(Self { rest, project: project.trim_matches('/').into(), branch: branch.into() })
    }

    fn request(&self, method: Method, path: &[&str]) -> RequestBuilder {
        self.rest.request(method, &[&["projects", &self.project][..], path].concat())
    }

    fn get(&self, path: &[&str]) -> RequestBuilder {
        self.request(Method::GET, path)
    }

    pub async fn check(&self) -> Result<Access> {
        let answer = send_json(self.get(&[])).await?;
        Ok(Access { public: answer.get("visibility").and_then(Value::as_str) == Some("public") })
    }

    /// `None` if the repository is empty.
    async fn head(&self) -> Result<Option<String>> {
        let response = attempt(self.get(&["repository", "branches", &self.branch])).await?;
        if response.status() == StatusCode::NOT_FOUND {
            let project = send_json(self.get(&[])).await?;
            if project.get("empty_repo") == Some(&Value::Bool(true)) {
                return Ok(None);
            }
            return Err(ProviderError::NotFound(format!("the branch {}", self.branch)));
        }
        if !response.status().is_success() {
            return Err(failure(response).await);
        }
        let answer: Value = response.json().await.map_err(network)?;
        text(&answer, "/commit/id").map(Some)
    }

    /// The last commit that changed the manifest. Every synchronization changes it.
    async fn manifest_commit(&self, head: &str) -> Result<String> {
        let path = ["repository", "files", MANIFEST];
        text(&send_json(self.get(&path).query(&[("ref", head)])).await?, "/last_commit_id")
    }
}

#[async_trait]
impl StorageProvider for GitLab {
    fn guarantees(&self) -> Guarantees {
        // A commit is one request of at most 300 MB, and base64 needs a third more.
        Guarantees { atomic: true, exclusive: true, copied: false, max_file_size: Some(100_000_000) }
    }

    async fn version(&self) -> Result<Option<Version>> {
        Ok(self.head().await?.map(Version))
    }

    async fn list(&self) -> Result<Listing> {
        let Some(head) = self.head().await? else {
            return Ok(Listing { version: None, entries: Vec::new() });
        };
        self.rest.listed(&head);
        let first =
            [("ref", head.as_str()), ("recursive", "true"), ("per_page", "100"), ("pagination", "keyset")];
        let mut next = Some(self.get(&["repository", "tree"]).query(&first));
        let mut files: Vec<Value> = Vec::new();
        while let Some(request) = next {
            let response = send(request).await?;
            let link = response.headers().get(header::LINK).and_then(|link| link.to_str().ok());
            next = match link.and_then(next_page) {
                // The token only goes to the server it belongs to.
                Some(url) if url.origin() == self.rest.base.origin() => {
                    Some(self.rest.client.get(url).bearer_auth(&self.rest.token))
                }
                Some(_) => return Err(ProviderError::Unexpected("a link to another server".into())),
                None => None,
            };
            let page: Vec<Value> = response.json().await.map_err(network)?;
            files.extend(page);
        }
        Ok(Listing { version: Some(Version(head)), entries: entries(&files, "id") })
    }

    async fn read(&self, entry: &RemoteEntry, target: Target<'_>) -> Result<()> {
        let archive = |head: &str| self.get(&["repository", "archive.zip"]).query(&[("sha", head)]);
        if let Some(bytes) = self.rest.read_archived(entry, archive).await? {
            return Ok(target.write_all(&bytes).await?);
        }
        let path = ["repository", "blobs", &entry.version.0, "raw"];
        copy(send(self.get(&path)).await?, target).await
    }

    async fn commit(&self, changes: ChangeSet) -> Result<CommitOutcome> {
        let head = self.head().await?;
        if head.as_deref() != changes.based_on.version.as_ref().map(|version| version.0.as_str()) {
            return Ok(CommitOutcome::Stale);
        }
        let existing: HashSet<&RepoPath> = changes.based_on.entries.iter().map(|entry| &entry.path).collect();
        let Some(manifest) = RepoPath::new(MANIFEST) else { return Ok(CommitOutcome::Stale) };
        // GitLab checks this commit when it writes, so that nobody can be faster unnoticed.
        let known = match &head {
            Some(head) if existing.contains(&manifest) => Some(self.manifest_commit(head).await?),
            _ => None,
        };
        // Written to a file, because the contents can be large.
        let mut body = std::io::BufWriter::new(tempfile::tempfile()?);
        let start = json!({ "branch": self.branch, "commit_message": changes.summary, "stats": false });
        let start = start.to_string();
        write!(body, "{},\"actions\":[", &start[..start.len() - 1])?;
        let mut files = Vec::new();
        let last = (manifest.clone(), Contents::Bytes(changes.manifest));
        for (path, contents) in changes.put.into_iter().chain([last]) {
            let bytes = contents.bytes().await?;
            let action = if existing.contains(&path) { "update" } else { "create" };
            let mut item = json!({
                "action": action, "file_path": path.as_str(), "encoding": "base64", "content": BASE64.encode(&bytes),
            });
            if path == manifest
                && let Some(known) = &known
            {
                item["last_commit_id"] = known.as_str().into();
            }
            write!(body, "{}{item}", if files.is_empty() { "" } else { "," })?;
            files.push((path, Version(blob_id(&bytes))));
        }
        for path in changes.delete.iter().filter(|path| existing.contains(path)) {
            write!(body, ",{}", json!({ "action": "delete", "file_path": path.as_str() }))?;
        }
        write!(body, "]}}")?;
        let mut body = body.into_inner().map_err(std::io::IntoInnerError::into_error)?;
        let size = body.stream_position()?;
        body.seek(SeekFrom::Start(0))?;
        let stream = tokio_util::io::ReaderStream::new(tokio::fs::File::from_std(body));
        let request = self
            .request(Method::POST, &["repository", "commits"])
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, size)
            .body(reqwest::Body::wrap_stream(stream));
        let answer = attempt(request).await?;
        if matches!(answer.status(), StatusCode::BAD_REQUEST | StatusCode::CONFLICT) {
            // Rejected because someone was faster, or because of a rule for this branch.
            let error = failure(answer).await;
            return if self.head().await? == head { Err(error) } else { Ok(CommitOutcome::Stale) };
        }
        if !answer.status().is_success() {
            return Err(failure(answer).await);
        }
        let answer: Value = answer.json().await.map_err(network)?;
        Ok(CommitOutcome::Committed { version: Version(text(&answer, "/id")?), files })
    }
}

fn next_page(link: &str) -> Option<Url> {
    let next = link.split(',').find(|part| part.contains("rel=\"next\""))?;
    Url::parse(next.split_once('<')?.1.split_once('>')?.0).ok()
}
