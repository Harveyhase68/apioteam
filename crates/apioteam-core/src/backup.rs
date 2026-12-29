//! Regular exports of everything into a folder. They are never merged with
//! anything; the normal import with its preview brings them back.

use crate::app::App;
use crate::domain::{now, to_millis};
use crate::repository::{ExportOptions, ResponseChoice, export};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use time::macros::format_description;
use ts_rs::TS;
use uuid::Uuid;

const INTERVAL_MILLIS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "backup.ts")]
pub struct BackupSettings {
    pub folder: String,
    /// How many files are kept. Older ones are deleted.
    pub keep: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "backup.ts")]
pub struct Backup {
    pub settings: BackupSettings,
    #[ts(type = "number | null")]
    pub last_backup_at: Option<i64>,
}

/// How this is stored. The fingerprint tells whether something changed since the last backup.
#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(flatten)]
    settings: BackupSettings,
    fingerprint: Option<String>,
}

fn load(connection: &Connection) -> Result<Option<(Stored, Option<i64>)>> {
    let row: Option<(String, Option<i64>)> = connection
        .query_row("SELECT config, last_synced_at FROM repository WHERE purpose = 'backup'", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    row.map(|(config, at)| Ok((serde_json::from_str(&config)?, at))).transpose()
}

pub fn backup(connection: &Connection) -> Result<Option<Backup>> {
    let stored = load(connection)?;
    Ok(stored.map(|(stored, last_backup_at)| Backup { settings: stored.settings, last_backup_at }))
}

/// `None` turns backups off. Existing files stay.
pub fn set_backup(connection: &Connection, settings: Option<BackupSettings>) -> Result<()> {
    let Some(settings) = settings else {
        connection.execute("DELETE FROM repository WHERE purpose = 'backup'", [])?;
        return Ok(());
    };
    if !Path::new(&settings.folder).is_dir() {
        return Err(Error::FolderMissing(settings.folder.into()));
    }
    let settings = BackupSettings { keep: settings.keep.max(1), ..settings };
    let old = load(connection)?;
    // A new folder has no backup yet.
    let old = old.filter(|(old, _)| old.settings.folder == settings.folder);
    let (fingerprint, at) = old.map_or((None, None), |(old, at)| (old.fingerprint, at));
    connection.execute("DELETE FROM repository WHERE purpose = 'backup'", [])?;
    connection.execute(
        "INSERT INTO repository (id, name, provider, config, purpose, last_synced_at)
         VALUES (?1, 'Backup', 'folder', ?2, 'backup', ?3)",
        params![Uuid::now_v7().to_string(), serde_json::to_string(&Stored { settings, fingerprint })?, at],
    )?;
    Ok(())
}

/// Changes with everything that a backup contains.
fn fingerprint(connection: &Connection) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    let mut statement = connection.prepare(
        "SELECT id || ifnull(content_hash, name) FROM project WHERE deleted = 0
         UNION ALL SELECT id || ifnull(content_hash, name) FROM collection WHERE deleted = 0
         UNION ALL SELECT id || ifnull(content_hash, name) FROM request WHERE deleted = 0
         UNION ALL SELECT object_id || definition FROM draft
         UNION ALL SELECT id || ifnull(name, '') FROM response WHERE kind = 'saved'
         ORDER BY 1",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        hasher.update(row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?.as_bytes());
        hasher.update(b"\n");
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Writes a backup and returns its path. Unless `requested`, only if the last
/// one is a day old and something changed since.
pub async fn run_backup(app: &App, requested: bool) -> Result<Option<PathBuf>> {
    let client = app.database().await?.client_id();
    let (stored, current) = app
        .read(|connection| {
            let stored = load(connection)?;
            Ok((stored, fingerprint(connection)?))
        })
        .await?;
    let Some((stored, at)) = stored else { return Ok(None) };
    let time = now();
    // A clock that was set back must not stop backups for long.
    let is_due = at.is_none_or(|at| (to_millis(time) - at).abs() >= INTERVAL_MILLIS)
        && stored.fingerprint.as_ref() != Some(&current);
    if !requested && !is_due {
        return Ok(None);
    }
    let BackupSettings { folder, keep } = stored.settings.clone();
    let folder = PathBuf::from(folder);
    if !folder.is_dir() {
        return Err(Error::FolderMissing(folder));
    }
    // Several computers can use the same folder.
    let prefix = format!("apioteam-{}-", &client.simple().to_string()[..8]);
    let stamp = time
        .format(format_description!("[year][month][day]T[hour][minute][second]Z"))
        .map_err(|_| Error::InvalidPlace)?;
    let target = folder.join(format!("{prefix}{stamp}.zip"));
    let options = ExportOptions { unsaved: true, responses: ResponseChoice::Kept, zip: true };
    export(app, None, options, target.clone()).await?;
    tokio::task::spawn_blocking(move || prune(&folder, &prefix, keep as usize))
        .await
        .map_err(|_| Error::Panicked)??;
    app.write(move |connection, _| {
        let settings = stored.settings;
        let config = serde_json::to_string(&Stored { settings, fingerprint: Some(current) })?;
        connection.execute(
            "UPDATE repository SET config = ?1, last_synced_at = ?2 WHERE purpose = 'backup'",
            params![config, to_millis(time)],
        )?;
        Ok(())
    })
    .await?;
    Ok(Some(target))
}

/// Deletes the oldest files that this computer wrote, and nothing else.
fn prune(folder: &Path, prefix: &str, keep: usize) -> Result<()> {
    let is_ours = |name: &str| {
        let stamp = name.strip_prefix(prefix).and_then(|name| name.strip_suffix("Z.zip"));
        stamp.is_some_and(|stamp| {
            stamp.len() == 15 && stamp.bytes().all(|byte| byte.is_ascii_digit() || byte == b'T')
        })
    };
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        names.extend(entry?.file_name().into_string().ok().filter(|name| is_ours(name)));
    }
    names.sort();
    names.truncate(names.len().saturating_sub(keep));
    for name in names {
        fs::remove_file(folder.join(name))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_own_old_backups_are_deleted() {
        let folder = tempfile::tempdir().unwrap();
        let names = [
            "apioteam-12345678-20260101T000000Z.zip",
            "apioteam-12345678-20260102T000000Z.zip",
            "apioteam-12345678-20260103T000000Z.zip",
            "apioteam-12345678-important000000Z.zip",
            "apioteam-87654321-20250101T000000Z.zip",
            "other.zip",
        ];
        names.iter().for_each(|name| fs::write(folder.path().join(name), "").unwrap());
        prune(folder.path(), "apioteam-12345678-", 2).unwrap();
        let left = |name: &&&str| folder.path().join(name).exists();
        assert_eq!(names.iter().filter(left).copied().collect::<Vec<_>>(), &names[1..]);
    }
}
