//! Turns what has to be published into a set of file changes.

use super::merge::Merged;
use super::provider::*;
use super::remote::{Remote, project_of_path};
use super::state::{Pending, State};
use crate::domain::{
    BlobRef, ClientEntry, IndexEntry, Manifest, ObjectKind, ProjectIndex, Response, now, to_millis,
};
use crate::library::Object;
use crate::repository::format::{asset_path, encode, hash_bytes, index_path, object_path};
use crate::repository::kind_name;
use crate::{Error, Result, bodies, files, responses};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::sync::Arc;
use uuid::Uuid;

/// Earlier commits that the manifest lists.
const HISTORY: usize = 100;
/// Unused assets are kept this long, because another client may be about to use them.
const ASSET_LIFE_MILLIS: i64 = 30 * 24 * 60 * 60 * 1000;

pub struct Prepared {
    pub changes: ChangeSet,
    pub pending: Pending,
    pub global_revision: u64,
    /// Assets that have to be read from the database first.
    pub assets: Vec<Asset>,
    pub unused: HashMap<String, i64>,
}

pub struct Asset {
    pub path: RepoPath,
    pub content: BlobRef,
    pub source: AssetSource,
}

#[derive(Clone, Copy)]
pub enum AssetSource {
    File(Uuid),
    Response(Uuid),
}

struct Item {
    kind: ObjectKind,
    parent: Option<Uuid>,
    revision: u64,
    hash: String,
    json: String,
    changed: bool,
    paths: Vec<RepoPath>,
}

fn repo_path(text: String) -> Result<RepoPath> {
    RepoPath::new(text).ok_or(Error::InvalidPlace)
}

fn encode_json(kind: ObjectKind, json: &str) -> Result<Vec<u8>> {
    let name = kind_name(kind);
    match kind {
        ObjectKind::Response => encode(name, &serde_json::from_str::<Response>(json)?),
        _ => encode(name, &Object::from_json(kind, json)?),
    }
}

/// `new_repository` is the ID to use if there is none yet.
pub fn prepare(
    remote: &Remote,
    merged: &Merged,
    state: &State,
    client_id: Uuid,
    new_repository: Uuid,
) -> Result<Prepared> {
    let mut after: BTreeMap<Uuid, Item> = BTreeMap::new();
    for (id, item) in remote.live.iter().chain(&remote.responses) {
        let item = Item {
            kind: item.kind,
            parent: item.parent,
            revision: item.revision,
            hash: item.hash.clone(),
            json: item.json.clone(),
            changed: false,
            paths: item.paths.clone(),
        };
        after.insert(*id, item);
    }
    let mut delete = [&remote.leftovers[..], &merged.obsolete].concat();
    for dead in &merged.push_deleted {
        delete.extend(after.remove(&dead.id).into_iter().flat_map(|item| item.paths));
    }
    for item in &merged.push {
        let parent = match item.kind {
            ObjectKind::Response => Some(serde_json::from_str::<Response>(&item.json)?.request_id),
            kind => Object::from_json(kind, &item.json)?.parent(),
        };
        let paths = after.remove(&item.id).map(|old| old.paths).unwrap_or_default();
        let (revision, hash, json) = (item.revision, item.hash.clone(), item.json.clone());
        let new = Item { kind: item.kind, parent, revision, hash, json, changed: true, paths };
        after.insert(item.id, new);
    }
    // Responses go along with their request.
    let gone: BTreeSet<Uuid> =
        remote.dead.keys().copied().chain(merged.push_deleted.iter().map(|dead| dead.id)).collect();
    after.retain(|_, item| {
        let leaves =
            item.kind == ObjectKind::Response && item.parent.is_some_and(|request| gone.contains(&request));
        if leaves {
            delete.append(&mut item.paths);
        }
        !leaves
    });

    // Files are kept by project. Moving a collection moves its requests as well.
    let project_of = |id: Uuid, item: &Item| -> Option<Uuid> {
        let (mut id, mut item) = (id, item);
        while let Some(parent) = item.parent {
            id = parent;
            item = after.get(&parent)?;
        }
        (item.kind == ObjectKind::Project).then_some(id)
    };
    let mut put = Vec::new();
    let mut assets: BTreeMap<RepoPath, Asset> = BTreeMap::new();
    let mut projects: BTreeMap<Uuid, BTreeMap<Uuid, IndexEntry>> = BTreeMap::new();
    let mut used = BTreeSet::new();
    let existing: BTreeSet<&RepoPath> = remote.listing.entries.iter().map(|entry| &entry.path).collect();
    for kind in [ObjectKind::Project, ObjectKind::Collection, ObjectKind::Request, ObjectKind::Response] {
        for (id, item) in after.iter().filter(|(_, item)| item.kind == kind) {
            let old_place = || item.paths.first().and_then(project_of_path);
            // Something incomplete stays where it is.
            let known_place = project_of(*id, item);
            let Some(project) = known_place.or_else(old_place) else { continue };
            let path = repo_path(object_path(project, kind, *id))?;
            // Only the first file is known to have this version. After an interrupted move, there can
            // be an older one in the right place.
            if item.changed || item.paths.first() != Some(&path) {
                put.push((path.clone(), Contents::Bytes(Arc::new(encode_json(kind, &item.json)?))));
            }
            delete.extend(item.paths.iter().filter(|old| **old != path).cloned());
            let entry = IndexEntry { kind, revision: item.revision, hash: Some(item.hash.clone()) };
            projects.entry(project).or_default().insert(*id, entry);

            for (source, content) in contents(*id, item)? {
                let Some(path) = asset_path(project, &content.hash) else { continue };
                let path = repo_path(path)?;
                used.insert(path.clone());
                if !existing.contains(&path) {
                    assets.entry(path.clone()).or_insert(Asset { path, content, source });
                }
            }
        }
    }
    // Contents before containers, so that nobody sees a deleted container with live contents.
    let order = |kind| match kind {
        ObjectKind::Response => 0,
        ObjectKind::Request => 1,
        ObjectKind::Collection => 2,
        ObjectKind::Project => 3,
    };
    let mut dead: Vec<_> = merged.push_deleted.iter().collect();
    dead.sort_by_key(|dead| order(dead.kind));
    for tombstone in dead {
        let path = repo_path(format!("tombstones/{}.json", tombstone.id))?;
        put.push((path, Contents::Bytes(Arc::new(encode("tombstone", tombstone)?))));
    }
    for tombstone in &merged.tombstones {
        if let Some(objects) = projects.get_mut(&tombstone.project_id) {
            let entry = IndexEntry { kind: tombstone.kind, revision: tombstone.revision, hash: None };
            objects.insert(tombstone.id, entry);
        }
    }

    let old = remote.manifest.as_ref();
    let mut hashes = BTreeMap::new();
    for (project_id, objects) in projects {
        let bytes = encode("index", &ProjectIndex { project_id, objects })?;
        let hash = hash_bytes(&bytes);
        let path = repo_path(index_path(project_id))?;
        let is_same = old.and_then(|old| old.projects.get(&project_id)) == Some(&hash);
        if !is_same || !existing.contains(&path) {
            put.push((path, Contents::Bytes(Arc::new(bytes))));
        }
        hashes.insert(project_id, hash);
    }
    for (project, hash) in old.into_iter().flat_map(|old| &old.projects) {
        if hashes.contains_key(project) {
            continue;
        }
        if state.skipped.contains(project) {
            hashes.insert(*project, hash.clone());
        } else {
            delete.extend(RepoPath::new(index_path(*project)).filter(|path| existing.contains(path)));
        }
    }

    let time = now();
    let mut unused = HashMap::new();
    for path in remote.listing.entries.iter().map(|entry| &entry.path) {
        let is_asset = path.as_str().contains("/assets/");
        if !is_asset
            || used.contains(path)
            || project_of_path(path).is_none_or(|project| state.skipped.contains(&project))
        {
            continue;
        }
        let since = state.unused.get(path.as_str()).copied().unwrap_or(to_millis(time));
        if to_millis(time) - since > ASSET_LIFE_MILLIS && remote.unreadable.is_empty() {
            delete.push(path.clone());
        } else {
            unused.insert(path.as_str().to_owned(), since);
        }
    }
    delete.sort();
    delete.dedup();
    delete.retain(|path| !put.iter().any(|(new, _)| new == path));

    let global_revision = old.map_or(0, |old| old.global_revision) + 1;
    let commit = Uuid::now_v7();
    let mut recent_commits: Vec<Uuid> = old.map(|old| old.commit_id).into_iter().collect();
    recent_commits.extend(old.into_iter().flat_map(|old| &old.recent_commits));
    recent_commits.truncate(HISTORY);
    let mut clients = old.map(|old| old.clients.clone()).unwrap_or_default();
    let name = Some(state.client_name.clone()).filter(|name| !name.is_empty());
    clients
        .insert(client_id, ClientEntry { name, last_synced_revision: global_revision, last_seen_at: time });
    let manifest = Manifest {
        repository_id: old.map_or(new_repository, |old| old.repository_id),
        global_revision,
        commit_id: commit,
        recent_commits,
        updated_at: time,
        projects: hashes,
        clients,
        extra: old.map(|old| old.extra.clone()).unwrap_or_default(),
    };
    Ok(Prepared {
        changes: ChangeSet {
            put,
            delete,
            manifest: Arc::new(encode("repository", &manifest)?),
            based_on: Arc::clone(&remote.listing),
            client_id,
            summary: summary(merged),
        },
        pending: Pending {
            commit,
            at: to_millis(time),
            items: merged.push.clone(),
            deleted: merged.push_deleted.iter().map(|dead| dead.id).collect(),
        },
        global_revision,
        assets: assets.into_values().collect(),
        unused,
    })
}

/// The first line of a commit in Git. Names may be private, so there are only numbers.
fn summary(merged: &Merged) -> String {
    let count = |number: usize, what: &str| (number > 0).then(|| format!("{number} {what}"));
    let parts: Vec<String> =
        [count(merged.push.len(), "changed"), count(merged.push_deleted.len(), "deleted")]
            .into_iter()
            .flatten()
            .collect();
    if parts.is_empty() {
        "ApiOTeam: new repository".into()
    } else {
        format!("ApiOTeam: {}", parts.join(", "))
    }
}

fn contents(id: Uuid, item: &Item) -> Result<Vec<(AssetSource, BlobRef)>> {
    Ok(match item.kind {
        ObjectKind::Response => {
            let response: Response = serde_json::from_str(&item.json)?;
            response.body.into_iter().map(|body| (AssetSource::Response(id), body)).collect()
        }
        ObjectKind::Request => match Object::from_json(item.kind, &item.json)? {
            Object::Request(request) => request
                .content
                .body
                .files()
                .into_iter()
                .filter_map(|file| Some((AssetSource::File(file.asset_id), file.content.clone()?)))
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    })
}

/// Copies an asset into a temporary file. `None` if this computer does not have it.
pub fn copy_asset(
    connection: &Connection,
    source: AssetSource,
    content: &BlobRef,
) -> Result<Option<Contents>> {
    let body = match source {
        AssetSource::File(id) => match files::source(connection, id)?.map(|source| source.place) {
            Some(files::Place::Database(body)) => Some(body),
            _ => None,
        },
        AssetSource::Response(id) => responses::body_id(connection, id).unwrap_or(None),
    };
    let Some(body) = body else { return Ok(None) };
    let mut file = tempfile::NamedTempFile::new()?;
    bodies::write(connection, body, &mut file)?;
    file.flush()?;
    let size = file.as_file().metadata()?.len();
    if size != content.size {
        return Ok(None);
    }
    Ok(Some(Contents::File(Arc::new(file.into_temp_path()))))
}
