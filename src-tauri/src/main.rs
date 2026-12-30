// No console window next to the application on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod content;
mod folders;

use apioteam_core::app::App;
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::open_database,
            commands::open_other_database,
            commands::create_database,
            commands::move_database,
            commands::check_database,
            commands::get_preferences,
            commands::set_preferences,
            commands::load_tree,
            commands::apply_action,
            commands::get_content,
            commands::save_draft,
            commands::commit_item,
            commands::discard_draft,
            commands::list_trash,
            commands::empty_trash,
            commands::get_open_tabs,
            commands::set_open_tabs,
            commands::flush_database,
            commands::default_headers,
            commands::send_request,
            commands::cancel_request,
            commands::response_history,
            commands::view_response,
            commands::save_response_body,
            commands::delete_response,
            commands::clear_history,
            commands::scope,
            commands::protect_secret,
            commands::reveal_secret,
            commands::token_status,
            commands::sign_in,
            commands::forget_token,
            commands::add_file,
            commands::add_file_bytes,
            commands::file_info,
            commands::read_file,
            commands::read_response,
            commands::saved_responses,
            commands::name_response,
            commands::storage,
            commands::delete_history,
            commands::compact_database,
            commands::check_export,
            commands::protect_credential,
            commands::export_items,
            commands::inspect_import,
            commands::import_items,
            commands::repositories,
            commands::connect_repository,
            commands::sign_in_repository,
            commands::cancel_repository_sign_in,
            commands::update_repository,
            commands::disconnect_repository,
            commands::synchronize,
            commands::accept_repository,
            commands::assign_project,
            commands::share_responses,
            commands::conflicts,
            commands::compare_versions,
            commands::resolve_conflict,
            commands::computer_name,
            commands::backup,
            commands::set_backup,
            commands::run_backup,
            commands::synced_by,
        ])
        .register_asynchronous_uri_scheme_protocol("content", content::serve)
        .setup(|app| {
            let folders = folders::choose(app.handle())?;
            let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title("ApiOTeam")
                .inner_size(1280.0, 800.0)
                .min_inner_size(720.0, 480.0)
                // It would remember typed tokens in plain text.
                .general_autofill_enabled(false);
            if let Some(folder) = folders.webview {
                window = window.data_directory(folder);
            }
            app.manage(App::new(folders.paths));
            window.build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("ApiOTeam could not start");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            tauri::async_runtime::block_on(handle.state::<commands::AppState>().close());
        }
    });
}
