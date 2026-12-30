use serde::Serialize;
use std::path::PathBuf;
use ts_rs::TS;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("No database file exists at {0}.")]
    DatabaseMissing(PathBuf),
    #[error("{0} is already in use by another ApiOTeam window.")]
    DatabaseInUse(PathBuf),
    #[error("{0} was created by a newer version of ApiOTeam. Update the application to open it.")]
    DatabaseTooNew(PathBuf),
    #[error("{0} is not an ApiOTeam database.")]
    NotOurDatabase(PathBuf),
    #[error("The database is closed.")]
    DatabaseClosed,
    #[error("{0} is on a network drive. SQLite databases can be damaged there, so choose a local folder.")]
    NetworkLocation(PathBuf),
    #[error("{0} already exists. Choose a new file name.")]
    TargetExists(PathBuf),
    #[error("Not enough free space: {needed} bytes needed, {available} bytes available.")]
    NotEnoughSpace { needed: u64, available: u64 },
    #[error("The copied database failed verification: {0}. The original is still in use.")]
    CopyDamaged(String),
    #[error("The settings file {path} cannot be read: {reason}")]
    BootstrapUnreadable { path: PathBuf, reason: String },
    #[error("An internal operation failed unexpectedly. No data was changed.")]
    Panicked,
    #[error("This item no longer exists.")]
    NotFound,
    #[error("Enter a name.")]
    NameMissing,
    #[error("The folder {0} does not exist or is not connected.")]
    FolderMissing(PathBuf),
    #[error("The item cannot be placed there.")]
    InvalidPlace,
    #[error("“{0}” is in the trash as well. Restore it first.")]
    ParentDeleted(String),
    #[error("The place of this item was deleted on all computers, so it can only be deleted as well.")]
    PlaceDeleted,
    #[error("The saved request changed while you were editing it. Your draft is kept.")]
    DraftOutdated,
    /// The request cannot be sent as it is; the text says what to change.
    #[error("{0}")]
    InvalidRequest(String),
    #[error("Sign in first: open Authentication and choose “Sign in”.")]
    SignInRequired,
    #[error("This request is already being sent.")]
    AlreadySending,
    #[error("“{path}” cannot be used: {reason}. Nothing was changed.")]
    InvalidFile { path: String, reason: String },
    #[error("This was created by a newer version of ApiOTeam. Update the application to use it.")]
    FormatTooNew,
    #[error(transparent)]
    Sync(#[from] crate::sync::ProviderError),
    /// The remote is not the one that was synchronized before.
    #[error("{0} Nothing was changed.")]
    RepositoryChanged(String),
    #[error("Database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("File error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

impl Error {
    /// Stable identifier the user interface can react to.
    pub fn code(&self) -> &'static str {
        match self {
            Self::DatabaseMissing(_) => "database_missing",
            Self::DatabaseInUse(_) => "database_in_use",
            Self::DatabaseTooNew(_) => "database_too_new",
            Self::NotOurDatabase(_) => "not_our_database",
            Self::DatabaseClosed => "database_closed",
            Self::NetworkLocation(_) => "network_location",
            Self::TargetExists(_) => "target_exists",
            Self::NotEnoughSpace { .. } => "not_enough_space",
            Self::CopyDamaged(_) => "copy_damaged",
            Self::BootstrapUnreadable { .. } => "bootstrap_unreadable",
            Self::Panicked => "internal",
            Self::NotFound => "not_found",
            Self::NameMissing => "name_missing",
            Self::FolderMissing(_) => "folder_missing",
            Self::InvalidPlace | Self::PlaceDeleted => "invalid_place",
            Self::ParentDeleted(_) => "parent_deleted",
            Self::DraftOutdated => "draft_outdated",
            Self::InvalidRequest(_) => "invalid_request",
            Self::SignInRequired => "sign_in_required",
            Self::AlreadySending => "already_sending",
            Self::InvalidFile { .. } => "invalid_file",
            Self::FormatTooNew => "format_too_new",
            Self::Sync(
                crate::sync::ProviderError::Unauthorized | crate::sync::ProviderError::SignedOut(_),
            ) => "unauthorized",
            Self::Sync(_) => "sync",
            Self::RepositoryChanged(_) => "repository_changed",
            Self::Sqlite(_) => "sqlite",
            Self::Io(_) => "io",
            Self::Json(_) => "json",
        }
    }
}

/// An error as the user interface receives it.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "app.ts")]
pub struct ErrorInfo {
    pub code: String,
    pub message: String,
}

impl From<Error> for ErrorInfo {
    fn from(error: Error) -> Self {
        Self { code: error.code().into(), message: error.to_string() }
    }
}
