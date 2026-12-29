//! Thin adapters between the user interface and `apioteam-core`.

use apioteam_core::ErrorInfo;
use apioteam_core::app::{App, DatabaseInfo, MovedDatabase};
use apioteam_core::domain::{Content, RequestContent};
use apioteam_core::http::{self, BodyView, DefaultHeader, Scope, SignInStep, TokenStatus};
use apioteam_core::library::{self, Action, Applied, OpenTabs, TrashItem, TreeNode};
use apioteam_core::preferences::Preferences;
use apioteam_core::responses::{self, HistoryPage, HistoryPosition, ResponseInfo};
use apioteam_core::secrets::Protected;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;
use tauri::ipc::Channel;
use uuid::Uuid;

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

/// Moves everything from the write-ahead log into the database file.
#[tauri::command]
pub async fn flush_database(app: State<'_, AppState>) -> Result<()> {
    Ok(app.database().await?.checkpoint().await?)
}

#[tauri::command]
pub async fn load_tree(app: State<'_, AppState>) -> Result<Vec<TreeNode>> {
    Ok(app.read(library::tree).await?)
}

#[tauri::command]
pub async fn apply_action(app: State<'_, AppState>, action: Action) -> Result<Applied> {
    Ok(app.write(move |db, client| library::apply(db, client, action)).await?)
}

#[tauri::command]
pub async fn get_content(app: State<'_, AppState>, id: Uuid) -> Result<Content> {
    Ok(app.read(move |db| library::content(db, id)).await?)
}

#[tauri::command]
pub async fn save_draft(app: State<'_, AppState>, id: Uuid, content: Content) -> Result<TreeNode> {
    Ok(app.write(move |db, _| library::save_draft(db, id, content)).await?)
}

#[tauri::command]
pub async fn commit_item(app: State<'_, AppState>, id: Uuid) -> Result<TreeNode> {
    Ok(app.write(move |db, client| library::commit(db, client, id)).await?)
}

#[tauri::command]
pub async fn discard_draft(app: State<'_, AppState>, id: Uuid) -> Result<TreeNode> {
    Ok(app.write(move |db, _| library::discard_draft(db, id)).await?)
}

#[tauri::command]
pub async fn list_trash(app: State<'_, AppState>) -> Result<Vec<TrashItem>> {
    Ok(app.read(library::trash).await?)
}

#[tauri::command]
pub async fn empty_trash(app: State<'_, AppState>) -> Result<()> {
    Ok(app.write(|db, _| library::empty_trash(db)).await?)
}

#[tauri::command]
pub async fn get_open_tabs(app: State<'_, AppState>) -> Result<OpenTabs> {
    Ok(app.read(library::open_tabs).await?)
}

#[tauri::command]
pub async fn set_open_tabs(app: State<'_, AppState>, tabs: OpenTabs) -> Result<()> {
    Ok(app.write(move |db, _| library::set_open_tabs(db, &tabs)).await?)
}

#[tauri::command]
pub async fn default_headers(
    app: State<'_, AppState>,
    id: Uuid,
    content: RequestContent,
) -> Result<Vec<DefaultHeader>> {
    let vault = app.vault();
    Ok(app.read(move |db| http::added_headers(db, &vault, id, &content)).await?)
}

/// `progress` receives the number of body bytes so far.
#[tauri::command]
pub async fn send_request(
    app: State<'_, AppState>,
    id: Uuid,
    progress: Channel<u64>,
) -> Result<ResponseInfo> {
    let report = move |bytes| drop(progress.send(bytes));
    Ok(http::send(&app, id, report).await?)
}

#[tauri::command]
pub fn cancel_request(app: State<'_, AppState>, id: Uuid) {
    app.cancel_request(id);
}

#[tauri::command]
pub async fn response_history(
    app: State<'_, AppState>,
    request: Uuid,
    after: Option<HistoryPosition>,
) -> Result<HistoryPage> {
    Ok(app.read(move |db| responses::history(db, request, after)).await?)
}

#[tauri::command]
pub async fn view_response(app: State<'_, AppState>, id: Uuid) -> Result<BodyView> {
    Ok(app.read(move |db| http::view(db, id)).await?)
}

/// The user chose `path` in a dialog, which also asked before replacing a file.
#[tauri::command]
pub async fn save_response_body(app: State<'_, AppState>, id: Uuid, path: PathBuf) -> Result<()> {
    Ok(app.read(move |db| responses::save_body(db, id, &path)).await?)
}

#[tauri::command]
pub async fn delete_response(app: State<'_, AppState>, id: Uuid) -> Result<()> {
    Ok(app.write(move |db, _| responses::delete(db, id)).await?)
}

#[tauri::command]
pub async fn clear_history(app: State<'_, AppState>, request: Uuid) -> Result<()> {
    Ok(app.write(move |db, _| responses::clear_history(db, request)).await?)
}

/// The variables a project, collection or request can use from its parents.
#[tauri::command]
pub async fn scope(app: State<'_, AppState>, id: Uuid) -> Result<Scope> {
    Ok(app.read(move |db| http::scope(db, id)).await?)
}

#[tauri::command]
pub async fn protect_secret(app: State<'_, AppState>, text: String) -> Result<Protected> {
    let vault = app.vault();
    Ok(app.write(move |db, _| vault.protect(db, &text)).await?)
}

/// Nothing, if this computer does not have the value.
#[tauri::command]
pub async fn reveal_secret(app: State<'_, AppState>, id: Uuid) -> Result<Option<String>> {
    let vault = app.vault();
    Ok(app.read(move |db| vault.reveal(db, id)).await?)
}

#[tauri::command]
pub async fn token_status(app: State<'_, AppState>, id: Uuid) -> Result<TokenStatus> {
    let vault = app.vault();
    Ok(app.read(move |db| http::token_status(db, &vault, id)).await?)
}

/// Opens the page to sign in and waits for the result. `steps` receives what
/// the interface should show meanwhile.
#[tauri::command]
pub async fn sign_in(app: State<'_, AppState>, id: Uuid, steps: Channel<SignInStep>) -> Result<()> {
    let show = move |step: SignInStep| {
        // The address was checked to be a web page. If no browser opens, the
        // interface still shows it.
        let _ = tauri_plugin_opener::open_url(&step.url, None::<&str>);
        let _ = steps.send(step);
    };
    Ok(http::sign_in(&app, id, show).await?)
}

#[tauri::command]
pub async fn forget_token(app: State<'_, AppState>, id: Uuid) -> Result<()> {
    let vault = app.vault();
    Ok(app.write(move |db, _| http::forget_token(db, &vault, id)).await?)
}
