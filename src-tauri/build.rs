fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "open_database",
            "open_other_database",
            "create_database",
            "move_database",
            "check_database",
            "get_preferences",
            "set_preferences",
            "load_tree",
            "apply_action",
            "get_request",
            "save_draft",
            "commit_request",
            "discard_draft",
            "list_trash",
            "empty_trash",
            "get_open_tabs",
            "set_open_tabs",
            "flush_database",
        ]),
    ))
    .expect("the Tauri configuration is invalid");
}
