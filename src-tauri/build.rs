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
        ]),
    ))
    .expect("the Tauri configuration is invalid");
}
