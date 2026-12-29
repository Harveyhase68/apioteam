//! Synchronizes through services that store single files. A lock keeps clients
//! apart, and the manifest is written last.

use super::provider::*;
use crate::domain::now;
use crate::repository::format::{decode, encode};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use tokio::time::{Instant, sleep, sleep_until};
use uuid::Uuid;

pub const MANIFEST: &str = "repository.json";
const LOCK: &str = "locks/repository.lock";

/// Where files are copied later, a shared lock would arrive too late and only
/// cause conflicts of its own.
fn lock_path(copied: bool, client_id: Uuid) -> Result<RepoPath> {
    if copied { path(&format!("locks/{client_id}.lock")) } else { path(LOCK) }
}

const LOCK_LIFE: Duration = Duration::from_secs(5 * 60);
const RENEW_AFTER: Duration = Duration::from_secs(60);
/// An expired lock must stay unchanged for this long before it is taken over.
const OBSERVE: Duration = Duration::from_secs(75);

/// What must be true for a write to happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Condition {
    Missing,
    Is(Version),
}

#[async_trait]
pub trait FileStore: Send + Sync {
    /// Whether [`Condition::Missing`] and [`Condition::Is`] hold for the lock
    /// even if two clients write at the same moment.
    fn exclusive(&self) -> bool;
    /// See [`Guarantees::copied`].
    fn copied(&self) -> bool {
        false
    }
    fn max_file_size(&self) -> Option<u64> {
        None
    }
    /// The clock of the service, where it has one.
    fn now(&self) -> OffsetDateTime {
        now()
    }
    /// All files. Those that do not belong to a repository may be left out.
    async fn list(&self) -> Result<Vec<RemoteEntry>>;
    /// Writes the content into `target`. `None` if there is no such file.
    async fn read(&self, path: &RepoPath, target: Target<'_>) -> Result<Option<Version>>;
    /// `None` if the condition is not met. A file appears completely or not at all.
    async fn write(
        &self,
        path: &RepoPath,
        contents: &Contents,
        condition: Condition,
    ) -> Result<Option<Version>>;
    /// Deletes this version. `false` if there is another one by now; a missing file is no error.
    async fn delete(&self, path: &RepoPath, version: &Version) -> Result<bool>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Lock {
    id: Uuid,
    client_id: Uuid,
    operation: String,
    #[serde(with = "time::serde::rfc3339")]
    started_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    renewed_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    expires_at: OffsetDateTime,
}

struct Held {
    lock: Lock,
    version: Version,
    /// By our own clock, which nobody can change meanwhile.
    renewed: Instant,
}

pub struct FileProvider<S>(pub S);

fn path(text: &str) -> Result<RepoPath> {
    RepoPath::new(text).ok_or_else(|| ProviderError::Unexpected(format!("invalid path {text}")))
}

impl<S: FileStore> FileProvider<S> {
    async fn small(&self, path: &RepoPath) -> Result<Option<(Version, Vec<u8>)>> {
        let mut bytes = Vec::new();
        Ok(self.0.read(path, &mut bytes).await?.map(|version| (version, bytes)))
    }

    /// Whether another client may be writing.
    async fn is_locked(&self) -> Result<bool> {
        if self.0.copied() {
            return Ok(false);
        }
        let path = path(LOCK)?;
        let Some((version, bytes)) = self.small(&path).await? else { return Ok(false) };
        if let Ok(lock) = decode::<Lock>(LOCK, "lock", &bytes) {
            return Ok(lock.expires_at > self.0.now());
        }
        // Unreadable: it is being written, or its owner crashed while doing so.
        sleep(OBSERVE).await;
        Ok(self.small(&path).await?.is_some_and(|(now, _)| now != version))
    }

    async fn acquire(&self, client_id: Uuid) -> Result<Held> {
        let path = lock_path(self.0.copied(), client_id)?;
        let mut condition = Condition::Missing;
        if let Some((version, bytes)) = self.small(&path).await? {
            let expired =
                decode::<Lock>(LOCK, "lock", &bytes).map_or(true, |lock| lock.expires_at <= self.0.now());
            if !expired {
                return Err(ProviderError::Busy);
            }
            sleep(OBSERVE).await;
            match self.small(&path).await? {
                Some((now, _)) if now != version => return Err(ProviderError::Busy),
                Some(_) => condition = Condition::Is(version),
                None => {}
            }
        }
        let time = self.0.now();
        let lock = Lock {
            id: Uuid::now_v7(),
            client_id,
            operation: "synchronization".into(),
            started_at: time,
            renewed_at: time,
            expires_at: time + LOCK_LIFE,
        };
        let renewed = Instant::now();
        let version = self.write_lock(&lock, condition).await?.ok_or(ProviderError::Busy)?;
        Ok(Held { lock, version, renewed })
    }

    async fn write_lock(&self, lock: &Lock, condition: Condition) -> Result<Option<Version>> {
        let bytes = encode("lock", lock).map_err(|error| ProviderError::Unexpected(error.to_string()))?;
        let path = lock_path(self.0.copied(), lock.client_id)?;
        self.0.write(&path, &Contents::Bytes(Arc::new(bytes)), condition).await
    }

    async fn renew(&self, held: &mut Held) -> Result<()> {
        let started = Instant::now();
        // Too late if somebody could have taken it over already.
        if started - held.renewed >= LOCK_LIFE {
            return Err(ProviderError::LockLost);
        }
        held.lock.renewed_at = self.0.now();
        held.lock.expires_at = held.lock.renewed_at + LOCK_LIFE;
        let written = self.write_lock(&held.lock, Condition::Is(held.version.clone())).await?;
        held.version = written.ok_or(ProviderError::LockLost)?;
        held.renewed = started;
        Ok(())
    }

    /// Runs one operation of the lock's owner, and keeps the lock meanwhile.
    async fn guarded<T>(&self, held: &mut Held, work: impl Future<Output = Result<T>> + Send) -> Result<T> {
        if held.renewed.elapsed() >= RENEW_AFTER {
            self.renew(held).await?;
        }
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                result = &mut work => return result,
                () = sleep_until(held.renewed + RENEW_AFTER) => self.renew(held).await?,
            }
        }
    }

    async fn release(&self, held: &Held) -> Result<()> {
        let path = lock_path(self.0.copied(), held.lock.client_id)?;
        if let Some((version, bytes)) = self.small(&path).await?
            && decode::<Lock>(LOCK, "lock", &bytes).is_ok_and(|lock| lock.id == held.lock.id)
        {
            self.0.delete(&path, &version).await?;
        }
        Ok(())
    }

    async fn listing(&self) -> Result<Listing> {
        let mut entries = self.0.list().await?;
        entries.retain(|entry| !entry.path.as_str().starts_with("locks/"));
        entries.sort();
        let manifest = entries.iter().find(|entry| entry.path.as_str() == MANIFEST);
        let mut version = manifest.map(|entry| entry.version.clone());
        if self.0.copied() && version.is_some() {
            // The manifest can arrive before the files it describes.
            let mut hasher = blake3::Hasher::new();
            for entry in &entries {
                hasher.update(format!("{}\n{}\n", entry.path, entry.version.0).as_bytes());
            }
            version = Some(Version(hasher.finalize().to_hex().to_string()));
        }
        Ok(Listing { version, entries })
    }

    async fn publish(&self, changes: &ChangeSet, held: &mut Held) -> Result<CommitOutcome> {
        let current = self.guarded(held, self.listing()).await?;
        if current != *changes.based_on {
            return Ok(CommitOutcome::Stale);
        }
        let known: HashMap<_, _> =
            current.entries.into_iter().map(|entry| (entry.path, entry.version)).collect();
        let mut files = Vec::new();
        for (path, contents) in &changes.put {
            let condition = known.get(path).map_or(Condition::Missing, |v| Condition::Is(v.clone()));
            let written = self.guarded(held, self.0.write(path, contents, condition)).await?;
            // Uploads so far are complete files, which the next attempt finds.
            let Some(version) = written else { return Ok(CommitOutcome::Stale) };
            files.push((path.clone(), version));
        }
        for path in &changes.delete {
            let Some(version) = known.get(path) else { continue };
            if !self.guarded(held, self.0.delete(path, version)).await? {
                return Ok(CommitOutcome::Stale);
            }
        }
        // Proves that the lock is still ours.
        self.renew(held).await?;
        let manifest = path(MANIFEST)?;
        let condition = known.get(&manifest).map_or(Condition::Missing, |v| Condition::Is(v.clone()));
        let contents = Contents::Bytes(Arc::clone(&changes.manifest));
        Ok(match self.guarded(held, self.0.write(&manifest, &contents, condition)).await? {
            Some(version) => CommitOutcome::Committed { version, files },
            None => CommitOutcome::Stale,
        })
    }
}

#[async_trait]
impl<S: FileStore> StorageProvider for FileProvider<S> {
    fn guarantees(&self) -> Guarantees {
        Guarantees {
            atomic: false,
            exclusive: self.0.exclusive(),
            copied: self.0.copied(),
            max_file_size: self.0.max_file_size(),
        }
    }

    async fn version(&self) -> Result<Option<Version>> {
        if self.0.copied() {
            return Ok(self.listing().await?.version);
        }
        Ok(self.small(&path(MANIFEST)?).await?.map(|(version, _)| version))
    }

    async fn list(&self) -> Result<Listing> {
        // Otherwise files that are being moved could seem to be missing.
        if self.is_locked().await? {
            return Err(ProviderError::Busy);
        }
        let listing = self.listing().await?;
        if self.is_locked().await? || self.version().await? != listing.version {
            return Err(ProviderError::Busy);
        }
        Ok(listing)
    }

    async fn read(&self, entry: &RemoteEntry, target: Target<'_>) -> Result<()> {
        match self.0.read(&entry.path, target).await? {
            Some(version) if version == entry.version => Ok(()),
            // Changed or deleted since the listing.
            _ => Err(ProviderError::Busy),
        }
    }

    async fn commit(&self, changes: ChangeSet) -> Result<CommitOutcome> {
        let mut held = self.acquire(changes.client_id).await?;
        let result = self.publish(&changes, &mut held).await;
        // If this fails, the lock expires by itself.
        let _ = self.release(&held).await;
        result
    }
}
