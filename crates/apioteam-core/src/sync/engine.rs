//! One synchronization: reads the remote, merges, publishes.

use super::merge::{self, Merged, Situation};
use super::provider::*;
use super::push::{self, Prepared};
use super::remote::{self, Remote};
use super::state::{self, State};
use crate::app::App;
use crate::{Error, Result, bodies, files};
use rusqlite::{Connection, Transaction};
use serde::Serialize;
use std::collections::HashMap;
use std::time::Duration;
use ts_rs::TS;
use uuid::Uuid;

/// How often a run starts again because another client was faster.
const ATTEMPTS: u32 = 8;

/// Where synchronization keeps its state. The simulator uses databases in memory.
pub trait Store: Send + Sync {
    fn client(&self) -> impl Future<Output = Result<Uuid>> + Send;
    fn read<T, F>(&self, work: F) -> impl Future<Output = Result<T>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static;
    fn write<T, F>(&self, work: F) -> impl Future<Output = Result<T>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static;
    /// Downloads an asset into a body that nothing refers to yet.
    fn store_asset(
        &self,
        provider: &dyn StorageProvider,
        entry: &RemoteEntry,
        hash: &str,
    ) -> impl Future<Output = Result<Option<i64>>> + Send;
}

impl Store for App {
    async fn client(&self) -> Result<Uuid> {
        Ok(self.database().await?.client_id())
    }

    async fn read<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        Self::read(self, work).await
    }

    async fn write<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        Self::write(self, move |transaction, _| work(transaction)).await
    }

    async fn store_asset(
        &self,
        provider: &dyn StorageProvider,
        entry: &RemoteEntry,
        hash: &str,
    ) -> Result<Option<i64>> {
        let temporary = tempfile::NamedTempFile::new()?;
        let mut file = tokio::fs::File::from_std(temporary.reopen()?);
        provider.read(entry, &mut file).await?;
        tokio::io::AsyncWriteExt::flush(&mut file).await?;
        let (body, content) =
            files::store_body(self, move |send| files::send_all(&mut temporary.reopen()?, send)).await?;
        if content.hash == hash {
            return Ok(Some(body));
        }
        Self::write(self, move |db, _| bodies::remove(db, body)).await?;
        Ok(None)
    }
}

/// What a run did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[ts(export, export_to = "sync.ts")]
pub struct SyncReport {
    pub received: usize,
    pub deleted: usize,
    pub sent: usize,
    pub conflicts: usize,
    /// Saved changes that could not be sent.
    pub waiting: usize,
    pub notes: Vec<String>,
}

/// Synchronizes one repository. Without `thorough`, a remote that did not
/// change is not looked at in detail.
pub async fn run(
    store: &impl Store,
    provider: &dyn StorageProvider,
    repository: Uuid,
    thorough: bool,
) -> Result<SyncReport> {
    let mut report = SyncReport::default();
    let client = store.client().await?;
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            // Different for every client, so that two do not keep meeting.
            let part = u64::from(client.as_bytes()[(attempt as usize) % 16]);
            tokio::time::sleep(Duration::from_millis((400 + part * 6) * u64::from(attempt))).await;
        }
        match attempt_run(store, provider, repository, client, thorough, &mut report).await {
            Ok(true) => return Ok(report),
            Ok(false) | Err(Error::Sync(ProviderError::Busy)) => {}
            Err(error) => return Err(error),
        }
    }
    Err(ProviderError::Busy.into())
}

fn changed(text: &str) -> Error {
    Error::RepositoryChanged(text.into())
}

/// Returns `false` if it has to start again.
async fn attempt_run(
    store: &impl Store,
    provider: &dyn StorageProvider,
    repository: Uuid,
    client: Uuid,
    thorough: bool,
    report: &mut SyncReport,
) -> Result<bool> {
    let (mut state, waiting, incomplete) = store
        .read(move |db| {
            let state = state::load(db, repository)?;
            Ok((state, merge::waiting(db, repository)?, !missing_assets(db, repository)?.is_empty()))
        })
        .await?;
    if !thorough && waiting == 0 && !incomplete && state.pending.is_none() && state.version.is_some() {
        let version = provider.version().await?;
        if version == state.version {
            return Ok(true);
        }
    }

    let listing = provider.list().await?;
    let remote = remote::read(provider, listing, &state).await?;
    let guarantees = provider.guarantees();
    if guarantees.copied
        && let Some(manifest) = &remote.manifest
        && Some(manifest.repository_id) == state.remote_id
        && manifest.global_revision < state.global_revision
    {
        // Two computers published at the same time, and the program kept the other manifest.
        store.write(move |db| state::forget(db, repository)).await?;
        return Ok(false);
    }
    check_identity(&state, &remote, guarantees)?;
    if let Some(pending) = state.pending.take() {
        let manifest = remote.manifest.as_ref();
        let arrived = manifest.is_some_and(|manifest| {
            manifest.commit_id == pending.commit || manifest.recent_commits.contains(&pending.commit)
        });
        let revision = manifest.map_or(0, |manifest| manifest.global_revision);
        store
            .write(move |db| match arrived {
                true => state::finish_push(db, repository, &pending, revision),
                false => state::set_pending(db, repository, None),
            })
            .await?;
        state = store.read(move |db| state::load(db, repository)).await?;
    }

    let missing = merge::missing(&state, &remote);
    if !missing.is_empty() {
        // Listings of some services lag behind, so look twice.
        tokio::time::sleep(Duration::from_secs(1)).await;
        if provider.list().await? != *remote.listing {
            return Ok(false);
        }
        if missing.len() > 5 && missing.len() * 2 > state.bases.len() {
            return Err(changed("Most of the files in the repository are missing."));
        }
    }
    let published = if !guarantees.atomic && merge::unsettled(&state, &remote) {
        Some(remote.published(provider).await?)
    } else {
        None
    };

    let (remote, merged) = store
        .write(move |db| {
            let published = published.as_ref();
            let situation = Situation { repository, client, guarantees, remote: &remote, published };
            let merged = merge::merge(db, &situation)?;
            Ok((remote, merged))
        })
        .await?;
    report.received += merged.received;
    report.deleted += merged.deleted;
    report.conflicts = merged.conflicts;
    report.notes.clone_from(&merged.notes);

    fetch_assets(store, provider, repository, &remote, report).await?;
    // Files of deleted items can be left over when two clients write at the same time.
    let has_something_to_push = remote.manifest.is_none()
        || !merged.push.is_empty()
        || !merged.push_deleted.is_empty()
        || !remote.leftovers.is_empty()
        || !merged.obsolete.is_empty();
    if has_something_to_push
        && !publish(store, provider, repository, client, &remote, &merged, report).await?
    {
        return Ok(false);
    }
    report.waiting = store.read(move |db| merge::waiting(db, repository)).await?;
    Ok(true)
}

/// Stops if this is not the repository that was synchronized before.
fn check_identity(state: &State, remote: &Remote, guarantees: Guarantees) -> Result<()> {
    let Some(known) = state.remote_id else { return Ok(()) };
    match &remote.manifest {
        None => Err(changed("The repository is no longer there.")),
        // Without exclusive writes, two clients can create it at the same time. One of them wins,
        // and what the other one wrote is still there.
        Some(manifest)
            if !guarantees.exclusive && remote::at_the_same_time(manifest.repository_id, known) =>
        {
            Ok(())
        }
        Some(manifest) if manifest.repository_id != known => {
            Err(changed("There is a different repository now."))
        }
        Some(manifest) if manifest.global_revision < state.global_revision => {
            Err(changed("The repository is older than before. It was probably restored from a backup."))
        }
        Some(_) => Ok(()),
    }
}

/// Returns `false` if another client was faster.
async fn publish(
    store: &impl Store,
    provider: &dyn StorageProvider,
    repository: Uuid,
    client: Uuid,
    remote: &Remote,
    merged: &Merged,
    report: &mut SyncReport,
) -> Result<bool> {
    let state = store.read(move |db| state::load(db, repository)).await?;
    let new_repository = Uuid::now_v7();
    let Prepared { mut changes, pending, global_revision, assets, unused } =
        push::prepare(remote, merged, &state, client, new_repository)?;

    let mut uploads = Vec::new();
    for asset in assets {
        let limit = provider.guarantees().max_file_size;
        if limit.is_some_and(|limit| asset.content.size > limit) {
            report.notes.push(format!(
                "A file of {} MB is too large for this service and was not sent.",
                asset.content.size / 1_000_000
            ));
            continue;
        }
        let (source, content) = (asset.source, asset.content);
        let contents = store.read(move |db| push::copy_asset(db, source, &content)).await?;
        uploads.extend(contents.map(|contents| (asset.path, contents)));
    }
    // Assets first: what refers to them comes later.
    changes.put.splice(0..0, uploads);

    let mark = pending.clone();
    store.write(move |db| state::set_pending(db, repository, Some(&mark))).await?;
    let sent = pending.items.len() + pending.deleted.len();
    let deleted = changes.delete.clone();
    let CommitOutcome::Committed { version, files } = provider.commit(changes).await? else {
        // Nothing arrived, so there is nothing to remember.
        store.write(move |db| state::set_pending(db, repository, None)).await?;
        return Ok(false);
    };
    let hashes: HashMap<Uuid, String> =
        pending.items.iter().map(|item| (item.id, item.hash.clone())).collect();
    let repository_id = remote.manifest.as_ref().map_or(new_repository, |old| old.repository_id);
    store
        .write(move |db| {
            state::finish_push(db, repository, &pending, global_revision)?;
            db.execute(
                "UPDATE repository SET remote_id = ?2, last_global_revision = ?3, last_commit_id = ?4,
                                       last_version = ?5 WHERE id = ?1",
                rusqlite::params![
                    repository.to_string(),
                    repository_id.to_string(),
                    global_revision as i64,
                    pending.commit.to_string(),
                    version.0,
                ],
            )?;
            for path in deleted {
                db.execute(
                    "DELETE FROM remote_file WHERE repository_id = ?1 AND path = ?2",
                    [repository.to_string(), path.to_string()],
                )?;
            }
            let id_of = |path: &RepoPath| {
                let name = path.as_str().rsplit('/').next()?;
                match name {
                    "project.json" => remote::project_of_path(path),
                    _ => Uuid::parse_str(name.strip_suffix(".json")?).ok(),
                }
            };
            state::set_files(
                db,
                repository,
                files.iter().map(|(path, version)| {
                    let hash = id_of(path).and_then(|id| hashes.get(&id)).map(String::as_str);
                    (path.as_str(), version.0.as_str(), hash, None)
                }),
            )?;
            for (path, since) in unused {
                db.execute(
                    "UPDATE remote_file SET unused_since = ?3 WHERE repository_id = ?1 AND path = ?2",
                    rusqlite::params![repository.to_string(), path, since],
                )?;
            }
            Ok(())
        })
        .await?;
    report.sent += sent;
    Ok(true)
}

/// A content that something refers to, but that is not here.
#[derive(Debug, Clone)]
enum MissingAsset {
    File { hash: String, request: Uuid, asset: Uuid, name: String },
    Response { hash: String, id: Uuid },
}

fn missing_assets(connection: &Connection, repository: Uuid) -> Result<Vec<MissingAsset>> {
    let mut missing = Vec::new();
    let mut statement = connection.prepare_cached(
        "SELECT r.id, j.value FROM request r JOIN collection c ON c.id = r.collection_id
         JOIN project p ON p.id = c.project_id, json_tree(r.definition, '$.body') j
         WHERE p.repository_id = ?1 AND r.deleted = 0 AND instr(r.definition, '\"asset_id\"') > 0
           AND j.type = 'object' AND json_extract(j.value, '$.asset_id') IS NOT NULL
           AND json_extract(j.value, '$.content.hash') IS NOT NULL
           AND json_extract(j.value, '$.asset_id') NOT IN (SELECT id FROM request_asset)",
    )?;
    let rows = statement.query_map([repository.to_string()], |row| {
        Ok((state::parse_id(row, 0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (request, json) = row?;
        let file: crate::domain::FileRef = serde_json::from_str(&json)?;
        if let Some(content) = file.content {
            let (hash, asset) = (content.hash, file.asset_id);
            missing.push(MissingAsset::File { hash, request, asset, name: file.file_name });
        }
    }
    let mut statement = connection.prepare_cached(
        "SELECT s.id, s.body_hash FROM response s JOIN sync_base b ON b.object_id = s.id
         WHERE b.repository_id = ?1 AND s.body_id IS NULL AND s.body_hash IS NOT NULL",
    )?;
    let rows = statement.query_map([repository.to_string()], |row| {
        Ok(MissingAsset::Response { id: state::parse_id(row, 0)?, hash: row.get(1)? })
    })?;
    missing.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
    Ok(missing)
}

/// Contents are fetched after the objects that use them. If this is
/// interrupted, the next run continues.
async fn fetch_assets(
    store: &impl Store,
    provider: &dyn StorageProvider,
    repository: Uuid,
    remote: &Remote,
    report: &mut SyncReport,
) -> Result<()> {
    let missing = store.read(move |db| missing_assets(db, repository)).await?;
    let mut by_hash: HashMap<String, Vec<MissingAsset>> = HashMap::new();
    for item in missing {
        let (MissingAsset::File { hash, .. } | MissingAsset::Response { hash, .. }) = &item;
        by_hash.entry(hash.clone()).or_default().push(item);
    }
    for (hash, users) in by_hash {
        let Some(entry) = remote.asset(&hash) else { continue };
        let Some(body) = store.store_asset(provider, entry, &hash).await? else {
            report.notes.push(format!("{} was skipped: its content is damaged.", entry.path));
            continue;
        };
        store
            .write(move |db| {
                for user in users {
                    match user {
                        MissingAsset::File { request, asset, name, .. } => {
                            files::attach(db, asset, request, &name, body)?;
                        }
                        MissingAsset::Response { id, .. } => {
                            db.execute(
                                "UPDATE response SET body_id = ?2 WHERE id = ?1",
                                rusqlite::params![id.to_string(), body],
                            )?;
                        }
                    }
                }
                bodies::remove(db, body)
            })
            .await?;
    }
    Ok(())
}
