//! Everything ApiOTeam does that is not user interface. Independent of Tauri.

pub mod app;
pub mod db;
pub mod domain;
mod error;
pub mod library;
pub mod preferences;

pub use error::{Error, ErrorInfo, Result};
