# 6. Storage providers

## 6.1 Interface

GitHub and GitLab can publish many files in one atomic commit; other providers write one file at a time. The interface
therefore works with whole change sets. The sync engine never needs to know which provider it is using.

```rust
use async_trait::async_trait;
use std::time::Duration;
use tokio::io::AsyncRead;
use uuid::Uuid;

/// Validated relative path with forward slashes and without "..".
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepoPath(String);

/// ETag, rev, commit SHA or similar. Only compared for equality.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version(pub String);

pub type ByteStream = Box<dyn AsyncRead + Send + Unpin>;

#[derive(Debug, Clone, Copy)]
pub struct Capabilities {
    pub commit: CommitGuarantee,
    pub lock: LockGuarantee,
    pub max_file_size: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitGuarantee {
    /// All files appear at once, or none.
    Atomic,
    /// Files appear one by one; the manifest is replaced only if unchanged.
    ConditionalManifest,
    /// The manifest is checked and then replaced; a small race remains.
    BestEffort,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockGuarantee { NotNeeded, Exclusive, BestEffort }

#[derive(Debug, Clone)]
pub struct RemoteEntry {
    pub path: RepoPath,
    pub version: Version,
    pub size: u64,
}

pub enum Change {
    Put { path: RepoPath, size: u64, content: ByteStream },
    Delete { path: RepoPath },
}

pub struct ChangeSet {
    /// In upload order.
    pub changes: Vec<Change>,
    pub manifest: Vec<u8>,
    /// Manifest version this change set is based on; `None` for a new repository.
    pub expected_manifest: Option<Version>,
    /// Commit message for Git providers.
    pub summary: String,
}

pub enum CommitOutcome {
    Committed { manifest: Version },
    /// Another client was faster. Nothing has been published.
    Stale,
}

pub enum LockOutcome {
    Acquired(LockToken),
    HeldBy { client_id: Uuid, expires_in: Option<Duration> },
}

pub struct LockToken { pub id: Uuid, pub version: Option<Version> }

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("sign-in required")]
    Unauthorized,
    #[error("access denied: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("provider asks to wait")]
    RateLimited { retry_after: Option<Duration> },
    #[error("storage is full")]
    QuotaExceeded,
    #[error("file too large for this provider: {0}")]
    TooLarge(String),
    #[error("lock was lost")]
    LockLost,
    #[error("network error: {0}")]
    Network(String),
    #[error("unexpected provider response: {0}")]
    Unexpected(String),
}

pub type Result<T> = std::result::Result<T, ProviderError>;

#[async_trait]
pub trait StorageProvider: Send + Sync {
    fn capabilities(&self) -> Capabilities;

    /// All files below a prefix. An incomplete listing must be an error.
    async fn list(&self, prefix: &RepoPath) -> Result<Vec<RemoteEntry>>;
    async fn read(&self, path: &RepoPath) -> Result<(Version, ByteStream)>;
    async fn commit(&self, changes: ChangeSet, lock: &LockToken) -> Result<CommitOutcome>;

    async fn acquire_lock(&self, client_id: Uuid) -> Result<LockOutcome>;
    async fn renew_lock(&self, token: &mut LockToken) -> Result<()>;
    async fn release_lock(&self, token: LockToken) -> Result<()>;
}
```

File-based providers share one helper that uploads the files in order, renews the lock and writes the manifest. All
providers must pass the **same contract test suite**. Cloud providers run it against recorded or simulated servers in CI and against real test
accounts before a release.

## 6.2 Guarantees by provider

| Provider | Publishing | Lock | Basis |
|---|---|---|---|
| Local folder | Temporary file, then atomic rename | Exclusive: file created with "create new" | OS |
| NAS / share | As local | Exclusive on SMB; depends on the server for NFS | Test on real devices |
| GitHub | Atomic: blobs, tree and commit, then non-forced ref update | Not needed | Documented |
| GitLab | Atomic: one commit with many actions; `last_commit_id` per file | Not needed | Documented; test the behaviour for *newly created* files |
| OneDrive | `If-Match`; mismatch returns 412 | Exclusive: create, fail if present | `If-Match` documented; test creation |
| Dropbox | `update(rev)` without autorename fails on mismatch | Exclusive: `add` with unique content | Vendor SDK docs and forum; test |
| Google Drive | Best effort | Best effort | No conditional write found in the v3 documentation |
| iCloud Drive | Best effort | Best effort | Folder synced by Apple's software; no public API found |

"Test" means that the contract suite must prove the behaviour before the provider ships. If it fails, the provider is
downgraded to best effort and labelled accordingly.

## 6.3 Provider notes

**GitHub and GitLab.** Uses the REST API, so Git need not be installed. One sync is one commit. The user picks the branch.
Self-hosted GitLab works through a configurable address. File size limits are read from the current documentation in
Phase 6; larger assets are skipped with a visible notice. Git history keeps old content, so **a deleted object remains
retrievable there**, and the UI says so. Creating a public repository from the app is not offered.

**Google Drive.** File names are not unique in a folder, so files are tracked by ID. For a lock, the client writes its own lock file, waits,
lists all lock files, and continues only if its own is the oldest. This narrows the race but cannot exclude it. The scope is
`drive.file`; see the team limitation in [01](01-analysis-and-decisions.md).

**Folders synced by another program** (iCloud, or OneDrive and Dropbox used as folders). A lock file may reach the other computer minutes
later, so it only protects against programs on the same machine. The provider also recognises files that are still being
downloaded and conflict copies such as `name 2.json`, and imports the latter as conflicts.

**What best effort means for the user.** If two people sync within the same few seconds, one upload can replace the other
on the remote. The client whose upload was replaced still has its version and detects the loss on its next sync, see "Lost
pushes" in [05](05-synchronization.md). Until then, the edit is missing for everyone else. The UI recommends GitHub, GitLab,
OneDrive or a NAS for teams.

## 6.4 Backup

A backup destination uses the same providers, one way only. Each backup is a ZIP export named by timestamp, with a configurable
number kept. Backups never read from or merge with a sync repository. Restoring uses the normal import with its preview.

## 6.5 Credentials

- Tokens are stored as secrets (D5) and requested with the smallest usable scope.
- Sign-in uses the system browser with PKCE, or a device code where supported.
- Provider requests share the application's proxy and certificate settings.
- Disconnecting deletes the local tokens and revokes them where the provider allows it.
