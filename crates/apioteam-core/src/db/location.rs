//! Where the database lives, and whether that place is suitable.
//!
//! The path cannot be stored in the database itself. It is kept in
//! `bootstrap.json` in the configuration folder.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

const FORMAT_VERSION: u32 = 1;
pub const DATABASE_FILE: &str = "apioteam.db";

#[derive(Debug, Serialize, Deserialize)]
struct Bootstrap {
    format_version: u32,
    database_path: PathBuf,
}

/// Folders chosen by the application at start.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn default_database(&self) -> PathBuf {
        self.data_dir.join(DATABASE_FILE)
    }

    fn bootstrap_file(&self) -> PathBuf {
        self.config_dir.join("bootstrap.json")
    }

    /// The remembered location, or `None` on the first start.
    pub fn remembered_database(&self) -> Result<Option<PathBuf>> {
        let path = self.bootstrap_file();
        let unreadable = |reason: String| Error::BootstrapUnreadable { path: path.clone(), reason };
        let json = match std::fs::read(&path) {
            Ok(json) => json,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(unreadable(error.to_string())),
        };
        let bootstrap: Bootstrap = serde_json::from_slice(&json).map_err(|e| unreadable(e.to_string()))?;
        if bootstrap.format_version > FORMAT_VERSION {
            return Err(unreadable("it was written by a newer version of ApiOTeam".into()));
        }
        // Relative paths keep a portable folder movable.
        Ok(Some(self.config_dir.join(bootstrap.database_path)))
    }

    /// Replaces the remembered location in one step.
    pub fn remember_database(&self, database: &Path) -> Result<()> {
        std::fs::create_dir_all(&self.config_dir)?;
        let database_path = database.strip_prefix(&self.config_dir).unwrap_or(database).to_path_buf();
        let json = serde_json::to_vec_pretty(&Bootstrap { format_version: FORMAT_VERSION, database_path })?;
        let target = self.bootstrap_file();
        let temporary = target.with_extension("json.tmp");
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(&json)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, &target)?;
        Ok(())
    }
}

/// Name of the synchronization service that manages this folder, if known.
/// Such a service can copy a database while it is being written.
pub fn synced_by(path: &Path) -> Option<&'static str> {
    path.components().find_map(|part| {
        let name = part.as_os_str().to_string_lossy().to_lowercase();
        if name == "onedrive" || name.starts_with("onedrive - ") {
            Some("OneDrive")
        } else if name == "dropbox" || name.starts_with("dropbox (") {
            Some("Dropbox")
        } else if name == "google drive"
            || name == "my drive"
            || name == "meine ablage"
            || name.starts_with("googledrive-")
        {
            Some("Google Drive")
        } else if name == "iclouddrive" || name == "com~apple~clouddocs" {
            Some("iCloud Drive")
        } else {
            None
        }
    })
}

/// The path itself, or its closest ancestor that exists.
fn existing_ancestor(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let existing = absolute.ancestors().find(|p| p.exists()).unwrap_or(&absolute);
    // Follow links, so that a link to a share is recognised.
    existing.canonicalize().unwrap_or_else(|_| existing.into())
}

#[cfg(windows)]
mod system {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Path, Prefix};
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW};

    const DRIVE_REMOTE: u32 = 4;

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    pub fn is_network_path(path: &Path) -> bool {
        let Some(Component::Prefix(prefix)) = path.components().next() else { return false };
        match prefix.kind() {
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
                // SAFETY: `root` is a valid, null-terminated string.
                unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
            }
            _ => false,
        }
    }

    pub fn available_space(folder: &Path) -> std::io::Result<u64> {
        let mut available = 0;
        // SAFETY: the path is null-terminated, and null is allowed for unused results.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide(folder).as_ptr(),
                &mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(available) }
    }
}

#[cfg(unix)]
mod system {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    #[cfg(target_os = "linux")]
    pub fn is_network_path(path: &Path) -> bool {
        std::fs::read_to_string("/proc/self/mounts").is_ok_and(|mounts| is_network_mount(&mounts, path))
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn is_network_mount(mounts: &str, path: &Path) -> bool {
        const NETWORK: [&str; 13] = [
            "nfs",
            "nfs4",
            "cifs",
            "smb3",
            "smbfs",
            "9p",
            "afs",
            "ceph",
            "davfs",
            "fuse.sshfs",
            "fuse.rclone",
            "fuse.davfs2",
            "fuse.glusterfs",
        ];
        mounts
            .lines()
            .filter_map(|line| {
                let mut fields = line.split(' ').skip(1);
                let folder = fields.next()?.replace("\\040", " ");
                let kind = fields.next()?;
                path.starts_with(&folder).then_some((folder.len(), kind))
            })
            // Later mounts cover earlier ones at the same place.
            .max_by_key(|(length, _)| *length)
            .is_some_and(|(_, kind)| NETWORK.contains(&kind))
    }

    #[cfg(not(target_os = "linux"))]
    pub fn is_network_path(path: &Path) -> bool {
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else { return false };
        // SAFETY: a zeroed `statfs` is valid, and the path is null-terminated.
        unsafe {
            let mut info: libc::statfs = std::mem::zeroed();
            libc::statfs(path.as_ptr(), &mut info) == 0 && info.f_flags & libc::MNT_LOCAL as u32 == 0
        }
    }

    // The field types differ between systems.
    #[allow(clippy::unnecessary_cast)]
    pub fn available_space(folder: &Path) -> std::io::Result<u64> {
        let path = CString::new(folder.as_os_str().as_bytes())?;
        // SAFETY: a zeroed `statvfs` is valid, and the path is null-terminated.
        let info = unsafe {
            let mut info: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(path.as_ptr(), &mut info) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            info
        };
        Ok(info.f_bavail as u64 * info.f_frsize as u64)
    }
}

/// SQLite's write-ahead log needs memory shared on one computer.
pub fn is_network_path(path: &Path) -> bool {
    system::is_network_path(path) || system::is_network_path(&existing_ancestor(path))
}

/// Free space in the folder that contains `path`.
pub fn available_space(path: &Path) -> Result<u64> {
    let mut folder = existing_ancestor(path);
    if folder.is_file() {
        folder.pop();
    }
    Ok(system::available_space(&folder)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn remembers_the_location_and_stays_movable() {
        let folder = tempdir().unwrap();
        let paths = Paths { config_dir: folder.path().join("a"), data_dir: folder.path().join("a") };
        assert_eq!(paths.remembered_database().unwrap(), None);
        paths.remember_database(&paths.default_database()).unwrap();
        assert_eq!(paths.remembered_database().unwrap(), Some(paths.default_database()));

        std::fs::rename(folder.path().join("a"), folder.path().join("b")).unwrap();
        let moved = Paths { config_dir: folder.path().join("b"), data_dir: folder.path().join("b") };
        assert_eq!(moved.remembered_database().unwrap(), Some(moved.default_database()));
    }

    #[test]
    fn a_damaged_bootstrap_file_is_reported() {
        let folder = tempdir().unwrap();
        let paths = Paths { config_dir: folder.path().into(), data_dir: folder.path().into() };
        for content in ["{", r#"{"format_version":99,"database_path":"x"}"#] {
            std::fs::write(folder.path().join("bootstrap.json"), content).unwrap();
            assert!(matches!(paths.remembered_database(), Err(Error::BootstrapUnreadable { .. })));
        }
    }

    #[test]
    fn local_folders_are_accepted() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("not/yet/there.db");
        assert!(!is_network_path(&path));
        assert!(available_space(&path).unwrap() > 0);
    }

    #[cfg(windows)]
    #[test]
    fn network_shares_are_recognised() {
        assert!(is_network_path(Path::new(r"\\server\share\a.db")));
        assert!(is_network_path(Path::new(r"\\?\UNC\server\share\a.db")));
    }

    #[cfg(unix)]
    #[test]
    fn network_mounts_are_recognised() {
        let mounts = "/dev/sda1 / ext4 rw 0 0\nnas:/x /mnt/my\\040nas nfs4 rw 0 0\n/dev/sdb /mnt/my\\040nas/usb ext4 rw 0 0\n";
        let check = |path: &str| system::is_network_mount(mounts, Path::new(path));
        assert!(check("/mnt/my nas/a.db"));
        assert!(!check("/mnt/my nas/usb/a.db"));
        assert!(!check("/home/a.db"));
    }

    #[test]
    fn synced_folders_are_recognised() {
        let folder = |name: &str| Path::new("x").join(name).join("a.db");
        assert_eq!(synced_by(&folder("OneDrive - Company")), Some("OneDrive"));
        assert_eq!(synced_by(&folder("Dropbox")), Some("Dropbox"));
        assert_eq!(synced_by(&folder("com~apple~CloudDocs")), Some("iCloud Drive"));
        assert_eq!(synced_by(&folder("Documents")), None);
    }
}
