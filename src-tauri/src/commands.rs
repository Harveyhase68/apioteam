//! Thin adapters between the user interface and `apioteam-core`.

use apioteam_core::ErrorInfo;
use apioteam_core::app::{App, DatabaseInfo, MovedDatabase};
use apioteam_core::preferences::Preferences;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;

pub type AppState = Arc<App>;

type Result<T> = std::result::Result<T, ErrorInfo>;

#[tauri::command]
pub async fn open_database(app: State<'_, AppState>) -> Result<DatabaseInfo> {
    Ok(app.open().await?)
}

#[tauri::command]
pub async fn open_other_database(app: State<'_, AppState>, path: PathBuf) -> Result<DatabaseInfo> {
    Ok(app.open_other(path).await?)
}

#[tauri::command]
pub async fn create_database(app: State<'_, AppState>) -> Result<DatabaseInfo> {
    Ok(app.create_new().await?)
}

#[tauri::command]
pub async fn move_database(app: State<'_, AppState>, path: PathBuf) -> Result<MovedDatabase> {
    Ok(app.relocate(path).await?)
}

/// Returns a description of the damage, or nothing if the database is intact.
#[tauri::command]
pub async fn check_database(app: State<'_, AppState>) -> Result<Option<String>> {
    Ok(app.database().await?.check().await?)
}

#[tauri::command]
pub async fn get_preferences(app: State<'_, AppState>) -> Result<Preferences> {
    Ok(app.preferences().await?)
}

#[tauri::command]
pub async fn set_preferences(app: State<'_, AppState>, preferences: Preferences) -> Result<()> {
    Ok(app.set_preferences(preferences).await?)
}
