//! Thin adapters between the user interface and `apioteam-core`.

use apioteam_core::ErrorInfo;
use apioteam_core::app::{App, DatabaseInfo, MovedDatabase};
use apioteam_core::backup::{self, Backup, BackupSettings};
use apioteam_core::domain::{Content, FileRef, RequestContent};
use apioteam_core::files::{self, FileInfo};
use apioteam_core::http::{self, BodyView, DefaultHeader, Progress, Scope, SignInStep, TokenStatus};
use apioteam_core::library::{self, Action, Applied, OpenTabs, TrashItem, TreeNode};
use apioteam_core::preferences::Preferences;
use apioteam_core::repository::{
    self, Choice, ExportCheck, ExportOptions, ExportReport, ImportPreview, ImportReport, ImportSource,
};
use apioteam_core::responses::{self, HistoryPage, HistoryPosition, ResponseInfo, Storage};
use apioteam_core::secrets::Protected;
use apioteam_core::sync::{
    self, Comparison, Conflict, ConnectRepository, Connected, Repository, RepositorySettings, Resolution,
    SyncReport,
};
use std::collections::HashMap;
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

#[tauri::command]
pub async fn send_request(
    app: State<'_, AppState>,
    id: Uuid,
    progress: Channel<Progress>,
) -> Result<ResponseInfo> {
    let report = move |state| drop(progress.send(state));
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
pub async fn view_response(app: State<'_, AppState>, id: Uuid, offset: u64, whole: bool) -> Result<BodyView> {
    Ok(app.read(move |db| http::view(db, id, offset, whole)).await?)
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
    Ok(http::sign_in(&app, id, open_and_show(steps)).await?)
}

fn open_and_show(steps: Channel<SignInStep>) -> impl Fn(SignInStep) + Send {
    move |step| {
        // The address was checked to be a web page. If no browser opens, the
        // interface still shows it.
        let _ = tauri_plugin_opener::open_url(&step.url, None::<&str>);
        let _ = steps.send(step);
    }
}

#[tauri::command]
pub async fn forget_token(app: State<'_, AppState>, id: Uuid) -> Result<()> {
    let vault = app.vault();
    Ok(app.write(move |db, _| http::forget_token(db, &vault, id)).await?)
}

/// The user chose `path` in a dialog or dropped the file.
#[tauri::command]
pub async fn add_file(
    app: State<'_, AppState>,
    request: Uuid,
    path: PathBuf,
    copy: Option<bool>,
) -> Result<FileRef> {
    Ok(files::add(&app, request, path, copy).await?)
}

/// A file that was written in the HEX editor.
#[tauri::command]
pub async fn add_file_bytes(
    app: State<'_, AppState>,
    request: Uuid,
    name: String,
    media_type: Option<String>,
    data: Vec<u8>,
) -> Result<FileRef> {
    Ok(files::store(&app, request, name, media_type, std::io::Cursor::new(data)).await?)
}

/// Nothing, if this computer does not have the file.
#[tauri::command]
pub async fn file_info(app: State<'_, AppState>, id: Uuid) -> Result<Option<FileInfo>> {
    Ok(app.read(move |db| files::info(db, id)).await?)
}

/// The most the HEX view asks for at once.
const MAX_READ: usize = 1024 * 1024;

#[tauri::command]
pub async fn read_file(
    app: State<'_, AppState>,
    id: Uuid,
    offset: u64,
    length: usize,
) -> Result<tauri::ipc::Response> {
    let data = app.read(move |db| files::read(db, id, offset, length.min(MAX_READ))).await?;
    Ok(tauri::ipc::Response::new(data))
}

#[tauri::command]
pub async fn read_response(
    app: State<'_, AppState>,
    id: Uuid,
    offset: u64,
    length: usize,
) -> Result<tauri::ipc::Response> {
    let data = app.read(move |db| responses::read_body(db, id, offset, length.min(MAX_READ))).await?;
    Ok(tauri::ipc::Response::new(data))
}

#[tauri::command]
pub async fn saved_responses(app: State<'_, AppState>, request: Uuid) -> Result<Vec<ResponseInfo>> {
    Ok(app.read(move |db| responses::saved(db, request)).await?)
}

/// Keeps a response under a name, or returns it to the history.
#[tauri::command]
pub async fn name_response(app: State<'_, AppState>, id: Uuid, name: Option<String>) -> Result<ResponseInfo> {
    Ok(app.write(move |db, _| responses::set_name(db, id, name.as_deref())).await?)
}

#[tauri::command]
pub async fn storage(app: State<'_, AppState>) -> Result<Storage> {
    Ok(app.read(responses::storage).await?)
}

/// Removes history entries older than `before`, in milliseconds since 1970.
#[tauri::command]
pub async fn delete_history(app: State<'_, AppState>, before: i64) -> Result<()> {
    Ok(app.write(move |db, _| responses::delete_older(db, before)).await?)
}

/// Gives unused space in the file back to the disk.
#[tauri::command]
pub async fn compact_database(app: State<'_, AppState>) -> Result<()> {
    Ok(app.database().await?.compact().await?)
}

/// `root` is a project, collection or request; nothing means everything.
#[tauri::command]
pub async fn check_export(app: State<'_, AppState>, root: Option<Uuid>) -> Result<ExportCheck> {
    Ok(app.read(move |db| repository::check_export(db, root)).await?)
}

/// Encrypts a readable credential that `check_export` found.
#[tauri::command]
pub async fn protect_credential(app: State<'_, AppState>, item: Uuid, place: String) -> Result<()> {
    Ok(repository::protect_credential(&app, item, place).await?)
}

#[tauri::command]
pub async fn export_items(
    app: State<'_, AppState>,
    root: Option<Uuid>,
    options: ExportOptions,
    target: PathBuf,
) -> Result<ExportReport> {
    Ok(repository::export(&app, root, options, target).await?)
}

#[tauri::command]
pub async fn inspect_import(app: State<'_, AppState>, source: ImportSource) -> Result<ImportPreview> {
    Ok(repository::inspect_import(&app, source).await?)
}

#[tauri::command]
pub async fn import_items(
    app: State<'_, AppState>,
    source: ImportSource,
    choices: HashMap<Uuid, Choice>,
) -> Result<ImportReport> {
    Ok(repository::import(&app, source, choices).await?)
}

#[tauri::command]
pub async fn repositories(app: State<'_, AppState>) -> Result<Vec<Repository>> {
    Ok(app.read(sync::repositories).await?)
}

/// Suggested as the name of this computer. Other people only see it if the user agrees.
#[tauri::command]
pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::fs::read_to_string("/etc/hostname"))
        .map(|name| name.trim().to_owned())
        .unwrap_or_default()
}

#[tauri::command]
pub async fn connect_repository(
    app: State<'_, AppState>,
    new: ConnectRepository,
    steps: Channel<SignInStep>,
) -> Result<Connected> {
    Ok(sync::connect(&app, new, open_and_show(steps)).await?)
}

#[tauri::command]
pub async fn sign_in_repository(
    app: State<'_, AppState>,
    id: Uuid,
    steps: Channel<SignInStep>,
) -> Result<()> {
    Ok(sync::sign_in_again(&app, id, open_and_show(steps)).await?)
}

#[tauri::command]
pub fn cancel_repository_sign_in(app: State<'_, AppState>) {
    sync::cancel_sign_in(&app);
}

#[tauri::command]
pub async fn update_repository(
    app: State<'_, AppState>,
    id: Uuid,
    settings: RepositorySettings,
) -> Result<()> {
    Ok(sync::update(&app, id, settings).await?)
}

#[tauri::command]
pub async fn disconnect_repository(app: State<'_, AppState>, id: Uuid) -> Result<()> {
    Ok(sync::disconnect(&app, id).await?)
}

#[tauri::command]
pub async fn synchronize(app: State<'_, AppState>, id: Uuid, thorough: bool) -> Result<SyncReport> {
    Ok(sync::synchronize(&app, id, thorough).await?)
}

#[tauri::command]
pub async fn accept_repository(app: State<'_, AppState>, id: Uuid) -> Result<()> {
    Ok(sync::accept(&app, id).await?)
}

#[tauri::command]
pub async fn assign_project(app: State<'_, AppState>, project: Uuid, repository: Option<Uuid>) -> Result<()> {
    Ok(sync::assign_project(&app, project, repository).await?)
}

#[tauri::command]
pub async fn share_responses(app: State<'_, AppState>, project: Uuid, share: bool) -> Result<()> {
    Ok(app.write(move |connection, _| sync::set_share_responses(connection, project, share)).await?)
}

#[tauri::command]
pub async fn conflicts(app: State<'_, AppState>) -> Result<Vec<Conflict>> {
    Ok(app.read(sync::conflicts).await?)
}

#[tauri::command]
pub async fn compare_versions(app: State<'_, AppState>, id: Uuid) -> Result<Comparison> {
    Ok(app.read(move |connection| sync::compare(connection, id)).await?)
}

#[tauri::command]
pub async fn resolve_conflict(app: State<'_, AppState>, id: Uuid, resolution: Resolution) -> Result<()> {
    Ok(app.write(move |connection, client| sync::resolve(connection, client, id, &resolution)).await?)
}

#[tauri::command]
pub async fn backup(app: State<'_, AppState>) -> Result<Option<Backup>> {
    Ok(app.read(backup::backup).await?)
}

#[tauri::command]
pub async fn set_backup(app: State<'_, AppState>, settings: Option<BackupSettings>) -> Result<()> {
    Ok(app.write(move |connection, _| backup::set_backup(connection, settings)).await?)
}

#[tauri::command]
pub async fn run_backup(app: State<'_, AppState>, requested: bool) -> Result<Option<PathBuf>> {
    Ok(backup::run_backup(&app, requested).await?)
}

/// The program that copies this folder to other computers, if it is a known one.
#[tauri::command]
pub fn synced_by(path: PathBuf) -> Option<&'static str> {
    apioteam_core::db::location::synced_by(&path)
}
