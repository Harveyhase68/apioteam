//! Everything ApiOTeam does that is not user interface. Independent of Tauri.

pub mod app;
pub mod backup;
pub mod bodies;
pub mod db;
pub mod domain;
mod error;
pub mod files;
pub mod http;
pub mod interop;
pub mod library;
pub mod preferences;
pub mod repository;
pub mod responses;
pub mod secrets;
pub mod sync;

pub use error::{Error, ErrorInfo, Result};
