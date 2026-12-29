//! The JSON repository format: export, import and synchronization use the same
//! files. Described in `docs/architecture/04-repository-format.md`.

mod archive;
mod credentials;
pub(crate) mod export;
pub(crate) mod format;
pub(crate) mod import;

pub use credentials::{Credential, protect_credential};
pub use export::{
    ExportCheck, ExportOptions, ExportReport, MissingFile, ResponseChoice, check_export, export,
};

pub use import::{
    Choice, ImportItem, ImportPreview, ImportReport, ImportSource, ItemStatus, import, inspect_import,
};

use crate::domain::{ObjectKind, Response};
use crate::library::Object;
use std::collections::HashSet;
use uuid::Uuid;

/// Objects on their way in or out. Containers come before their contents.
#[derive(Default)]
pub(crate) struct Bundle {
    pub objects: Vec<Object>,
    pub responses: Vec<Response>,
    /// Containers that are only named, because just a part of them was exported.
    pub partial: HashSet<Uuid>,
    /// Plain text that has to become a secret: everything in `auth`, and these variables.
    pub foreign: bool,
    pub secret_variables: HashSet<(Uuid, String)>,
    /// What could not be taken over.
    pub notes: Vec<String>,
}

pub(crate) fn kind_name(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Project => "project",
        ObjectKind::Collection => "collection",
        ObjectKind::Request => "request",
        ObjectKind::Response => "response",
    }
}
