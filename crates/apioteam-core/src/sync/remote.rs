//! Reads the state of a remote. Only files that changed are downloaded.

use super::files::MANIFEST;
use super::provider::*;
use super::state::State;
use crate::domain::{Manifest, ObjectKind, ProjectIndex, Response, Tombstone, content_hash};
use crate::library::Object;
use crate::repository::format::{asset_path, decode};
use crate::repository::import::parse_object;
use crate::repository::kind_name;
use crate::{Error, Result};
use futures_util::{StreamExt, TryStreamExt, stream};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::io::AsyncWrite;
use uuid::Uuid;

const MAX_JSON: u64 = 64 * 1024 * 1024;
/// Downloads at the same time.
const PARALLEL: usize = 8;

#[derive(Debug, Clone)]
pub struct RemoteItem {
    pub kind: ObjectKind,
    pub parent: Option<Uuid>,
    pub revision: u64,
    pub hash: String,
    pub json: String,
    /// More than one if moving it was interrupted. The first one counts.
    pub paths: Vec<RepoPath>,
}

pub struct Remote {
    pub listing: Arc<Listing>,
    pub manifest: Option<Manifest>,
    /// Projects, collections and requests.
    pub live: BTreeMap<Uuid, RemoteItem>,
    pub responses: BTreeMap<Uuid, RemoteItem>,
    /// Without content if the deletion is known here already.
    pub dead: BTreeMap<Uuid, Option<Tombstone>>,
    /// Files of deleted objects that are still there.
    pub leftovers: Vec<RepoPath>,
    /// Other versions of an object. A program that copies files between computers
    /// puts them next to it, like `<UUID> 2.json`, or they are in another project.
    pub copies: Vec<(Uuid, RemoteItem)>,
    /// Files that cannot be understood. They are left alone.
    pub unreadable: BTreeSet<Uuid>,
    /// Content hash of each file that was read.
    pub hashes: HashMap<RepoPath, String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    Object(Uuid, ObjectKind, Uuid),
    Tombstone(Uuid),
    Copy(Uuid, ObjectKind, Uuid),
    /// Another version of a file that contains nothing of its own.
    Redundant,
    Other,
}

/// Whether a name is like `original 2`, `original-COMPUTER` or `original (conflicted copy)`.
fn is_copy_of(name: &str, original: &str) -> bool {
    let rest = name.strip_suffix(".json").and_then(|name| name.strip_prefix(original));
    rest.is_some_and(|rest| rest.starts_with([' ', '-', '_', '(']))
}

fn copied_name(name: &str) -> Option<Uuid> {
    let id = name.get(..36)?;
    Uuid::parse_str(id).ok().filter(|_| is_copy_of(name, id))
}

pub fn is_manifest_copy(name: &str) -> bool {
    is_copy_of(name, "repository")
}

/// UUIDs say when they were created.
pub fn at_the_same_time(a: Uuid, b: Uuid) -> bool {
    let seconds = |id: Uuid| id.get_timestamp().map(|time| time.to_unix().0);
    let (Some(first), Some(second)) = (seconds(a), seconds(b)) else { return false };
    a != b && first.abs_diff(second) < 3600
}

/// Copies of files that only describe others can go. Anything else stays.
async fn is_redundant(provider: &dyn StorageProvider, entry: &RemoteEntry, id: Option<Uuid>) -> Result<bool> {
    let bytes = match fetch(provider, entry).await {
        Err(Error::Sync(error)) => return Err(Error::Sync(error)),
        Err(_) => return Ok(false),
        Ok(bytes) => bytes,
    };
    let path = entry.path.as_str();
    Ok(if path.starts_with("tombstones/") {
        decode::<Tombstone>(path, "tombstone", &bytes).is_ok()
    } else if path.starts_with("projects/") {
        decode::<ProjectIndex>(path, "index", &bytes).is_ok()
    } else {
        decode::<Manifest>(path, "repository", &bytes).is_ok_and(|copy| {
            id.is_some_and(|id| id == copy.repository_id || at_the_same_time(id, copy.repository_id))
        })
    })
}

fn place(path: &RepoPath) -> Place {
    let id = |text: &str| Uuid::parse_str(text.strip_suffix(".json")?).ok();
    let parts: Vec<&str> = path.as_str().split('/').collect();
    let found = match parts[..] {
        ["tombstones", name] => {
            id(name).map(Place::Tombstone).or_else(|| copied_name(name).map(|_| Place::Redundant))
        }
        [name] if is_manifest_copy(name) => Some(Place::Redundant),
        ["projects", project, name] if Uuid::parse_str(project).is_ok() && is_copy_of(name, "index") => {
            Some(Place::Redundant)
        }
        ["projects", project, name] if is_copy_of(name, "project") => {
            Uuid::parse_str(project).ok().map(|project| Place::Copy(project, ObjectKind::Project, project))
        }
        ["projects", project, "project.json"] => {
            Uuid::parse_str(project).ok().map(|project| Place::Object(project, ObjectKind::Project, project))
        }
        ["projects", project, folder, name] => {
            let kind = match folder {
                "collections" => Some(ObjectKind::Collection),
                "requests" => Some(ObjectKind::Request),
                "responses" => Some(ObjectKind::Response),
                _ => None,
            };
            let project = Uuid::parse_str(project).ok();
            project.zip(kind).and_then(|(project, kind)| {
                let copy = || copied_name(name).map(|id| Place::Copy(project, kind, id));
                id(name).map(|id| Place::Object(project, kind, id)).or_else(copy)
            })
        }
        _ => None,
    };
    found.unwrap_or(Place::Other)
}

/// The project a path belongs to.
pub fn project_of_path(path: &RepoPath) -> Option<Uuid> {
    let mut parts = path.as_str().split('/');
    (parts.next() == Some("projects")).then(|| parts.next())?.and_then(|id| Uuid::parse_str(id).ok())
}

/// Not every service says how large a file is, so the limit also holds while reading.
struct Bounded {
    bytes: Vec<u8>,
    exceeded: bool,
}

impl AsyncWrite for Bounded {
    fn poll_write(mut self: Pin<&mut Self>, _: &mut Context<'_>, part: &[u8]) -> Poll<io::Result<usize>> {
        if (self.bytes.len() + part.len()) as u64 > MAX_JSON {
            self.exceeded = true;
            return Poll::Ready(Err(io::ErrorKind::FileTooLarge.into()));
        }
        self.bytes.extend_from_slice(part);
        Poll::Ready(Ok(part.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

async fn fetch(provider: &dyn StorageProvider, entry: &RemoteEntry) -> Result<Vec<u8>> {
    let mut target = Bounded { bytes: Vec::new(), exceeded: entry.size > MAX_JSON };
    if !target.exceeded {
        let result = provider.read(entry, &mut target).await;
        if !target.exceeded {
            result?;
            return Ok(target.bytes);
        }
    }
    Err(Error::InvalidFile { path: entry.path.to_string(), reason: "it is too large".into() })
}

fn parse(path: &RepoPath, kind: ObjectKind, id: Uuid, bytes: &[u8]) -> Result<RemoteItem> {
    let invalid = |reason: &str| Error::InvalidFile { path: path.to_string(), reason: reason.into() };
    if kind == ObjectKind::Response {
        let response: Response = decode(path.as_str(), kind_name(kind), bytes)?;
        if response.id != id {
            return Err(invalid("its name and its ID are different"));
        }
        return Ok(RemoteItem {
            kind,
            parent: Some(response.request_id),
            revision: 1,
            hash: content_hash(&response)?,
            json: serde_json::to_string(&response)?,
            paths: vec![path.clone()],
        });
    }
    let object = parse_object(path.as_str(), kind, bytes)?;
    if object.meta().id != id {
        return Err(invalid("its name and its ID are different"));
    }
    if object.name().trim().is_empty() || object.meta().deleted {
        return Err(invalid("it has no name or is marked as deleted"));
    }
    Ok(RemoteItem {
        kind,
        parent: object.parent(),
        revision: object.meta().revision.max(1),
        hash: content_hash(&object)?,
        json: serde_json::to_string(&object)?,
        paths: vec![path.clone()],
    })
}

pub async fn read(provider: &dyn StorageProvider, listing: Listing, state: &State) -> Result<Remote> {
    let manifest = match listing.entries.iter().find(|entry| entry.path.as_str() == MANIFEST) {
        Some(entry) => Some(decode::<Manifest>(MANIFEST, "repository", &fetch(provider, entry).await?)?),
        None => None,
    };
    let mut remote = Remote {
        manifest,
        live: BTreeMap::new(),
        responses: BTreeMap::new(),
        dead: BTreeMap::new(),
        copies: Vec::new(),
        leftovers: Vec::new(),
        unreadable: BTreeSet::new(),
        hashes: HashMap::new(),
        notes: Vec::new(),
        listing: Arc::new(listing),
    };
    let listing = Arc::clone(&remote.listing);

    let mut objects = Vec::new();
    let mut tombstones = Vec::new();
    let mut copies = Vec::new();
    for entry in &listing.entries {
        match place(&entry.path) {
            Place::Tombstone(id) if state.dead.contains_key(&id) => {
                remote.dead.insert(id, None);
            }
            Place::Tombstone(id) => tombstones.push((id, entry.clone())),
            Place::Object(project, kind, id) if !state.skipped.contains(&project) => {
                objects.push((kind, id, entry.clone()));
            }
            Place::Copy(project, kind, id) if !state.skipped.contains(&project) => {
                copies.push((kind, id, entry));
            }
            Place::Redundant => {
                let id = remote.manifest.as_ref().map(|manifest| manifest.repository_id);
                if is_redundant(provider, entry, id).await? {
                    remote.leftovers.push(entry.path.clone());
                }
            }
            _ => {}
        }
    }

    let read: Vec<(Uuid, Result<Tombstone>)> = stream::iter(tombstones)
        .map(|(id, entry)| async move {
            let bytes = match fetch(provider, &entry).await {
                Err(Error::Sync(error)) => return Err(Error::Sync(error)),
                bytes => bytes,
            };
            Ok((id, bytes.and_then(|bytes| decode(entry.path.as_str(), "tombstone", &bytes))))
        })
        .buffered(PARALLEL)
        .try_collect()
        .await?;
    for (id, tombstone) in read {
        match usable(tombstone, &mut remote.notes)? {
            Some(tombstone) if tombstone.id == id => {
                remote.dead.insert(id, Some(tombstone));
            }
            _ => {
                remote.unreadable.insert(id);
            }
        }
    }

    for (kind, id, entry) in copies {
        let item = match fetch(provider, entry).await {
            Err(Error::Sync(error)) => return Err(Error::Sync(error)),
            bytes => bytes.and_then(|bytes| parse(&entry.path, kind, id, &bytes)),
        };
        if let Some(item) = usable(item, &mut remote.notes)? {
            remote.copies.push((id, item));
        }
    }

    // A deleted UUID never returns, whatever else is there.
    objects.retain(|(_, id, entry)| {
        let dead = remote.dead.contains_key(id);
        if dead {
            remote.leftovers.push(entry.path.clone());
        }
        !dead
    });
    let read: Vec<(Uuid, RepoPath, Result<RemoteItem>)> = stream::iter(objects)
        .map(|(kind, id, entry)| async move {
            // What was seen in this version and is the base does not have to be read again.
            if let Some(base) = state.bases.get(&id)
                && let Some(json) = &base.json
                && let Some((version, Some(hash))) = state.files.get(entry.path.as_str())
                && *version == entry.version.0
                && *hash == base.hash
            {
                let parent = match kind {
                    ObjectKind::Response => Some(serde_json::from_str::<Response>(json)?.request_id),
                    _ => Object::from_json(kind, json)?.parent(),
                };
                let paths = vec![entry.path.clone()];
                let (revision, hash, json) = (base.revision, hash.clone(), json.clone());
                let item = RemoteItem { kind, parent, revision, hash, json, paths };
                return Ok((id, entry.path.clone(), Ok(item)));
            }
            let bytes = match fetch(provider, &entry).await {
                Err(Error::Sync(error)) => return Err(Error::Sync(error)),
                bytes => bytes,
            };
            let item = bytes.and_then(|bytes| parse(&entry.path, kind, id, &bytes));
            Ok((id, entry.path.clone(), item))
        })
        .buffered(PARALLEL)
        .try_collect()
        .await?;
    for (id, path, item) in read {
        let Some(mut item) = usable(item, &mut remote.notes)? else {
            remote.unreadable.insert(id);
            continue;
        };
        remote.hashes.insert(path, item.hash.clone());
        let items = if item.kind == ObjectKind::Response { &mut remote.responses } else { &mut remote.live };
        if let Some(other) = items.remove(&id) {
            // The newer one, and otherwise always the same one.
            let (mut first, second) = if (other.revision, &other.paths) >= (item.revision, &item.paths) {
                (other, item)
            } else {
                (item, other)
            };
            if provider.guarantees().copied && second.hash != first.hash {
                // Changed on one computer and moved to another project on another one.
                remote.copies.push((id, second));
            } else {
                first.paths.extend(second.paths);
            }
            item = first;
        }
        items.insert(id, item);
    }
    for id in &remote.unreadable {
        remote.live.remove(id);
        remote.responses.remove(id);
    }
    Ok(remote)
}

/// Damaged files are reported and skipped; everything else stops.
fn usable<T>(result: Result<T>, notes: &mut Vec<String>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::InvalidFile { path, reason }) => {
            notes.push(format!("{path} was skipped: {reason}."));
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

impl Remote {
    /// What the published index files say. Differs from the files themselves
    /// if clients wrote at the same time.
    pub async fn published(&self, provider: &dyn StorageProvider) -> Result<HashMap<Uuid, Option<String>>> {
        let mut published = HashMap::new();
        for entry in self.listing.entries.iter().filter(|entry| entry.path.as_str().ends_with("/index.json"))
        {
            let bytes = fetch(provider, entry).await?;
            if let Ok(index) = decode::<ProjectIndex>(entry.path.as_str(), "index", &bytes) {
                published.extend(index.objects.into_iter().map(|(id, entry)| (id, entry.hash)));
            }
        }
        Ok(published)
    }

    /// Where a content can be read, in whatever project it is.
    pub fn asset(&self, hash: &str) -> Option<&RemoteEntry> {
        let name = asset_path(Uuid::nil(), hash)?;
        let name = name.rsplit('/').next()?;
        self.listing.entries.iter().find(|entry| {
            entry.path.as_str().strip_suffix(name).is_some_and(|folder| folder.ends_with("/assets/"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Like a service that does not say how large its files are.
    struct Endless;

    #[async_trait::async_trait]
    impl StorageProvider for Endless {
        fn guarantees(&self) -> Guarantees {
            unreachable!()
        }
        async fn version(&self) -> super::super::provider::Result<Option<Version>> {
            unreachable!()
        }
        async fn list(&self) -> super::super::provider::Result<Listing> {
            unreachable!()
        }
        async fn read(&self, _: &RemoteEntry, target: Target<'_>) -> super::super::provider::Result<()> {
            loop {
                tokio::io::AsyncWriteExt::write_all(target, &[b' '; 1 << 20]).await?;
            }
        }
        async fn commit(&self, _: ChangeSet) -> super::super::provider::Result<CommitOutcome> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn endless_files_are_refused() {
        let path = RepoPath::new(MANIFEST).unwrap();
        let entry = RemoteEntry { path, version: Version(String::new()), size: 0 };
        assert!(matches!(fetch(&Endless, &entry).await, Err(Error::InvalidFile { .. })));
    }

    #[test]
    fn paths_say_what_a_file_is() {
        let (p, r) = (Uuid::now_v7(), Uuid::now_v7());
        let at = |path: String| place(&RepoPath::new(path).unwrap());
        assert_eq!(at(format!("projects/{p}/project.json")), Place::Object(p, ObjectKind::Project, p));
        assert_eq!(at(format!("projects/{p}/requests/{r}.json")), Place::Object(p, ObjectKind::Request, r));
        assert_eq!(at(format!("tombstones/{r}.json")), Place::Tombstone(r));
        for other in
            ["repository.json", "projects/x/project.json", "projects/a/b/c/d.json", "tombstones/x.json"]
        {
            assert_eq!(at(other.into()), Place::Other);
        }
        for name in [" 2", " (1)", "-LAPTOP", " (Alex's conflicted copy 2026-12-29)"] {
            let path = format!("projects/{p}/requests/{r}{name}.json");
            assert_eq!(at(path), Place::Copy(p, ObjectKind::Request, r));
        }
        assert_eq!(at(format!("projects/{p}/requests/{r}2.json")), Place::Other);
        assert_eq!(at(format!("projects/{p}/index.json")), Place::Other);
        assert_eq!(project_of_path(&RepoPath::new(format!("projects/{p}/index.json")).unwrap()), Some(p));
    }
}
