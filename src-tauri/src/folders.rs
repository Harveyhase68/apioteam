use apioteam_core::db::location::Paths;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

pub struct Folders {
    pub paths: Paths,
    /// Web view files, only set if they must not go to the user's profile.
    pub webview: Option<PathBuf>,
}

/// Uses the system's folders, or `data` next to the executable if a file named
/// `portable.flag` is there.
pub fn choose(app: &AppHandle) -> tauri::Result<Folders> {
    let executable = std::env::current_exe()?;
    if let Some(folder) = executable.parent()
        && folder.join("portable.flag").exists()
    {
        let data = folder.join("data");
        let paths = Paths { config_dir: data.clone(), data_dir: data.clone() };
        return Ok(Folders { paths, webview: Some(data.join("webview")) });
    }
    let paths =
        Paths { config_dir: app.path().app_config_dir()?, data_dir: app.path().app_local_data_dir()? };
    Ok(Folders { paths, webview: None })
}
