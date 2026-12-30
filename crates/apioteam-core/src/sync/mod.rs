//! Synchronization with a repository elsewhere, as described in
//! `docs/architecture/05-synchronization.md`.

mod conflicts;
mod dropbox;
#[cfg(test)]
mod dropbox_server;
mod engine;
mod files;
mod folder;
mod git;
#[cfg(test)]
mod git_server;
mod manage;
mod merge;
mod provider;
mod push;
mod remote;
#[cfg(test)]
mod simulator;
mod state;
#[cfg(test)]
mod tests;
mod web;

pub use conflicts::{
    ChangedBy, Comparison, Conflict, ConflictReason, FieldDifference, Resolution, compare, conflicts, resolve,
};
pub use engine::SyncReport;
pub use manage::{
    ConnectRepository, Connected, Place, Repository, RepositorySettings, accept, assign_project,
    cancel_sign_in, connect, disconnect, repositories, set_share_responses, sign_in_again, synchronize,
    update,
};
pub use provider::ProviderError;
