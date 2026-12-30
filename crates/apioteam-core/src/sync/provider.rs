//! What synchronization needs from a storage service.

use async_trait::async_trait;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempPath;
use tokio::io::AsyncWrite;
use uuid::Uuid;

/// Relative path with forward slashes that cannot leave the repository.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepoPath(String);

impl RepoPath {
    pub fn new(path: impl Into<String>) -> Option<Self> {
        let path = path.into();
        let valid = |part: &str| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with([' ', '.'])
                && !part.contains(|c: char| c.is_control() || r#"\:*?"<>|"#.contains(c))
        };
        path.split('/').all(valid).then_some(Self(path))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RepoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// ETag, commit ID, time and size, or similar. Only compared for equality.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guarantees {
    /// All files of a change appear at once, or none.
    pub atomic: bool,
    /// Never two clients write at the same time.
    pub exclusive: bool,
    /// Another program copies the files between computers, one by one and in any order.
    pub copied: bool,
    pub max_file_size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RemoteEntry {
    pub path: RepoPath,
    pub version: Version,
    pub size: u64,
}

/// Everything that is stored, except locks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// Changes whenever something is published; `None` if there is no repository yet.
    pub version: Option<Version>,
    /// Sorted by path.
    pub entries: Vec<RemoteEntry>,
}

/// Contents to upload. Can be read again if an attempt fails.
#[derive(Debug, Clone)]
pub enum Contents {
    Bytes(Arc<Vec<u8>>),
    File(Arc<TempPath>),
}

impl Contents {
    /// Only for providers that need everything at once.
    pub async fn bytes(&self) -> Result<Vec<u8>> {
        Ok(match self {
            Self::Bytes(bytes) => bytes.to_vec(),
            Self::File(path) => {
                let path = Arc::clone(path);
                blocking(move || Ok(std::fs::read(&*path)?)).await?
            }
        })
    }
}

#[derive(Debug, Clone)]
pub struct ChangeSet {
    /// In upload order.
    pub put: Vec<(RepoPath, Contents)>,
    /// After all uploads.
    pub delete: Vec<RepoPath>,
    /// `repository.json`, always last.
    pub manifest: Arc<Vec<u8>>,
    /// The state that the change was made for.
    pub based_on: Arc<Listing>,
    pub client_id: Uuid,
    /// Commit message for Git providers.
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOutcome {
    Committed {
        version: Version,
        /// Versions of the uploaded files, as far as they are known.
        files: Vec<(RepoPath, Version)>,
    },
    /// Something changed since `based_on`. Nothing has been published.
    Stale,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("The access token is missing, wrong or expired. Enter a new one.")]
    Unauthorized,
    #[error("{0} no longer accepts the sign-in. Open the settings of this repository and sign in again.")]
    SignedOut(&'static str),
    #[error("Access denied: {0}")]
    Forbidden(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("The service asks to wait. Try again later.")]
    RateLimited { retry_after: Option<Duration> },
    #[error("The storage is full.")]
    QuotaExceeded,
    #[error("Another computer is synchronizing. Try again in a moment.")]
    Busy,
    #[error("The connection was too slow, and another computer may be writing now. Try again.")]
    LockLost,
    #[error("No connection: {0}")]
    Network(String),
    #[error("Unexpected answer: {0}")]
    Unexpected(String),
    #[error("File error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, ProviderError>;

pub type Target<'a> = &'a mut (dyn AsyncWrite + Send + Unpin);

#[async_trait]
pub trait StorageProvider: Send + Sync {
    fn guarantees(&self) -> Guarantees;

    /// A quick look for changes. `None` if there is no repository yet.
    async fn version(&self) -> Result<Option<Version>>;

    /// An incomplete listing must be an error.
    async fn list(&self) -> Result<Listing>;

    async fn read(&self, entry: &RemoteEntry, target: Target<'_>) -> Result<()>;

    async fn commit(&self, changes: ChangeSet) -> Result<CommitOutcome>;
}

/// Runs file operations without blocking other tasks.
pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let failed = |_| ProviderError::Unexpected("an internal operation failed".into());
    tokio::task::spawn_blocking(work).await.map_err(failed)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_cannot_leave_the_repository() {
        for path in ["", "/a", "a/", "a//b", "../a", "a/../b", "a\\b", "C:/a", ".git/config", "a ", "a./b"] {
            assert_eq!(RepoPath::new(path), None, "{path}");
        }
        assert!(RepoPath::new("projects/019b/project.json").is_some());
        assert!(RepoPath::new("requests/019b (Kopie in Übersee).json").is_some());
    }
}
