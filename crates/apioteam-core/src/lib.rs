//! Everything ApiOTeam does that is not user interface. Independent of Tauri.

pub mod app;
pub mod db;
pub mod domain;
mod error;
pub mod http;
pub mod library;
pub mod preferences;
pub mod responses;

pub use error::{Error, ErrorInfo, Result};
