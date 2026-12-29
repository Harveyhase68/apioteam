//! What the database knows about a repository.

use super::provider::Version;
use crate::domain::{ObjectKind, Tombstone, from_millis, to_millis};
use crate::repository::kind_name;
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

/// The version of an object that this client and the remote last agreed on.
#[derive(Debug, Clone, PartialEq)]
pub struct Base {
    pub kind: ObjectKind,
    pub revision: u64,
    pub hash: String,
    pub json: Option<String>,
    /// Set if the version came from here.
    pub pushed: Option<Pushed>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pushed {
    pub commit: Uuid,
    pub at: i64,
    /// Hash and JSON of the version before.
    pub previous: Option<(String, Option<String>)>,
}

/// A push that was started and may have arrived.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pending {
    pub commit: Uuid,
    pub at: i64,
    pub items: Vec<PushedItem>,
    pub deleted: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushedItem {
    pub id: Uuid,
    pub kind: ObjectKind,
    pub revision: u64,
    pub hash: String,
    pub json: String,
}

#[derive(Debug, Clone)]
pub struct State {
    pub remote_id: Option<Uuid>,
    pub global_revision: u64,
    pub commit: Option<Uuid>,
    pub version: Option<Version>,
    pub client_name: String,
    pub pending: Option<Pending>,
    pub bases: BTreeMap<Uuid, Base>,
    /// Path → version and content hash.
    pub files: HashMap<String, (String, Option<String>)>,
    /// Asset path → since when it is unused.
    pub unused: HashMap<String, i64>,
    /// Projects of the remote that are not synchronized with it here.
    pub skipped: BTreeSet<Uuid>,
    /// Everything that was deleted here, with the changed version that may be deleted as well.
    pub dead: BTreeMap<Uuid, Option<String>>,
}

pub fn parse_id(row: &Row<'_>, index: usize) -> rusqlite::Result<Uuid> {
    let text: String = row.get(index)?;
    Uuid::parse_str(&text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, error.into())
    })
}

pub fn parse_kind(name: &str) -> ObjectKind {
    match name {
        "project" => ObjectKind::Project,
        "collection" => ObjectKind::Collection,
        "request" => ObjectKind::Request,
        _ => ObjectKind::Response,
    }
}

pub fn load(connection: &Connection, repository: Uuid) -> Result<State> {
    let id = repository.to_string();
    let mut state = connection
        .query_row(
            "SELECT remote_id, last_global_revision, last_commit_id, last_version, client_name, pending
             FROM repository WHERE id = ?1",
            [&id],
            |row| {
                let uuid = |index| {
                    let text: Option<String> = row.get(index)?;
                    Ok::<_, rusqlite::Error>(text.and_then(|text| Uuid::parse_str(&text).ok()))
                };
                let pending: Option<String> = row.get(5)?;
                Ok(State {
                    remote_id: uuid(0)?,
                    global_revision: row.get::<_, i64>(1)?.unsigned_abs(),
                    commit: uuid(2)?,
                    version: row.get::<_, Option<String>>(3)?.map(Version),
                    client_name: row.get(4)?,
                    pending: pending.and_then(|json| serde_json::from_str(&json).ok()),
                    bases: BTreeMap::new(),
                    files: HashMap::new(),
                    unused: HashMap::new(),
                    skipped: BTreeSet::new(),
                    dead: BTreeMap::new(),
                })
            },
        )
        .optional()?
        .ok_or(Error::NotFound)?;

    let mut statement = connection.prepare_cached(
        "SELECT object_id, kind, revision, content_hash, definition, pushed_commit_id, pushed_at,
                previous_hash, previous_definition FROM sync_base WHERE repository_id = ?1",
    )?;
    let mut rows = statement.query([&id])?;
    while let Some(row) = rows.next()? {
        let commit: Option<String> = row.get(5)?;
        let previous: Option<String> = row.get(7)?;
        let json: Option<String> = row.get(8)?;
        let base = Base {
            kind: parse_kind(row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?),
            revision: row.get::<_, i64>(2)?.unsigned_abs(),
            hash: row.get(3)?,
            json: row.get(4)?,
            pushed: commit.and_then(|commit| Uuid::parse_str(&commit).ok()).map(|commit| Pushed {
                commit,
                at: row.get(6).unwrap_or(0),
                previous: previous.map(|hash| (hash, json)),
            }),
        };
        state.bases.insert(parse_id(row, 0)?, base);
    }

    let mut statement = connection.prepare_cached(
        "SELECT path, version, content_hash, unused_since FROM remote_file WHERE repository_id = ?1",
    )?;
    let mut rows = statement.query([&id])?;
    while let Some(row) = rows.next()? {
        let path: String = row.get(0)?;
        if let Some(since) = row.get(3)? {
            state.unused.insert(path.clone(), since);
        }
        state.files.insert(path, (row.get(1)?, row.get(2)?));
    }

    let mut statement = connection.prepare_cached(
        "SELECT project_id FROM excluded_project WHERE repository_id = ?1
         UNION SELECT id FROM project WHERE repository_id IS NOT NULL AND repository_id <> ?1 AND deleted = 0",
    )?;
    state.skipped = statement.query_map([&id], |row| parse_id(row, 0))?.collect::<rusqlite::Result<_>>()?;
    let mut statement = connection.prepare_cached("SELECT object_id, accepted_hash FROM tombstone")?;
    let rows = statement.query_map([], |row| Ok((parse_id(row, 0)?, row.get(1)?)))?;
    state.dead = rows.collect::<rusqlite::Result<_>>()?;
    Ok(state)
}

pub fn set_base(connection: &Connection, repository: Uuid, id: Uuid, base: &Base) -> Result<()> {
    let pushed = base.pushed.as_ref();
    let previous = pushed.and_then(|pushed| pushed.previous.as_ref());
    connection
        .prepare_cached(
            "INSERT OR REPLACE INTO sync_base (repository_id, object_id, kind, revision, content_hash,
                 definition, pushed_commit_id, pushed_at, previous_hash, previous_definition)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?
        .execute(params![
            repository.to_string(),
            id.to_string(),
            kind_name(base.kind),
            base.revision as i64,
            base.hash,
            base.json,
            pushed.map(|pushed| pushed.commit.to_string()),
            pushed.map(|pushed| pushed.at),
            previous.map(|(hash, _)| hash),
            previous.and_then(|(_, json)| json.as_ref()),
        ])?;
    Ok(())
}

pub fn remove_base(connection: &Connection, repository: Uuid, id: Uuid) -> Result<()> {
    connection
        .prepare_cached("DELETE FROM sync_base WHERE repository_id = ?1 AND object_id = ?2")?
        .execute([repository.to_string(), id.to_string()])?;
    Ok(())
}

/// Starts again with what the remote has. Whatever is different becomes a conflict.
pub fn forget(connection: &Connection, repository: Uuid) -> Result<()> {
    let id = repository.to_string();
    for table in ["sync_base", "remote_file"] {
        connection.execute(&format!("DELETE FROM {table} WHERE repository_id = ?1"), [&id])?;
    }
    connection.execute(
        "UPDATE repository SET remote_id = NULL, last_global_revision = 0, last_commit_id = NULL,
                               last_version = NULL, pending = NULL WHERE id = ?1",
        [&id],
    )?;
    Ok(())
}

/// The files that were seen. Contents that could not be used have no hash.
pub fn set_files<'a>(
    connection: &Connection,
    repository: Uuid,
    files: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>, Option<i64>)>,
) -> Result<()> {
    let mut statement = connection.prepare_cached(
        "INSERT OR REPLACE INTO remote_file (repository_id, path, version, content_hash, unused_since)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (path, version, hash, unused) in files {
        statement.execute(params![repository.to_string(), path, version, hash, unused])?;
    }
    Ok(())
}

pub fn set_pending(connection: &Connection, repository: Uuid, pending: Option<&Pending>) -> Result<()> {
    let json = pending.map(serde_json::to_string).transpose()?;
    connection
        .execute("UPDATE repository SET pending = ?2 WHERE id = ?1", params![repository.to_string(), json])?;
    Ok(())
}

/// Step 11: the remote now has what was pushed.
pub fn finish_push(
    connection: &Connection,
    repository: Uuid,
    pending: &Pending,
    global_revision: u64,
) -> Result<()> {
    let before = load(connection, repository)?.bases;
    for item in &pending.items {
        let old = before.get(&item.id);
        let previous = match old {
            Some(old) if old.hash == item.hash => old.pushed.as_ref().and_then(|p| p.previous.clone()),
            old => old.map(|old| (old.hash.clone(), old.json.clone())),
        };
        let pushed = Some(Pushed { commit: pending.commit, at: pending.at, previous });
        let base = Base {
            kind: item.kind,
            revision: item.revision,
            hash: item.hash.clone(),
            json: Some(item.json.clone()),
            pushed,
        };
        set_base(connection, repository, item.id, &base)?;
    }
    for id in &pending.deleted {
        remove_base(connection, repository, *id)?;
        connection.execute(
            "UPDATE tombstone SET global_revision = ?2 WHERE object_id = ?1",
            params![id.to_string(), global_revision as i64],
        )?;
    }
    set_pending(connection, repository, None)
}

pub fn tombstone(connection: &Connection, id: Uuid) -> Result<Option<Tombstone>> {
    Ok(connection
        .prepare_cached(
            "SELECT object_id, kind, project_id, revision, deleted_at, deleted_by FROM tombstone
             WHERE object_id = ?1",
        )?
        .query_row([id.to_string()], |row| {
            Ok(Tombstone {
                id: parse_id(row, 0)?,
                kind: parse_kind(row.get_ref(1)?.as_str()?),
                project_id: parse_id(row, 2)?,
                revision: row.get::<_, i64>(3)?.unsigned_abs(),
                deleted: true,
                deleted_at: from_millis(row.get(4)?),
                deleted_by: parse_id(row, 5)?,
            })
        })
        .optional()?)
}

/// The user wants to delete this version, whatever was known when deleting.
pub fn accept_deletion(connection: &Connection, id: Uuid, hash: &str) -> Result<()> {
    connection.execute(
        "UPDATE tombstone SET accepted_hash = ?2 WHERE object_id = ?1",
        params![id.to_string(), hash],
    )?;
    Ok(())
}

/// `global_revision` is set for deletions that the remote knows.
pub fn add_tombstone(
    connection: &Connection,
    tombstone: &Tombstone,
    global_revision: Option<u64>,
) -> Result<()> {
    connection
        .prepare_cached(
            "INSERT INTO tombstone (object_id, kind, project_id, revision, deleted_at, deleted_by, global_revision)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (object_id) DO UPDATE SET global_revision = coalesce(global_revision, ?7)",
        )?
        .execute(params![
            tombstone.id.to_string(),
            kind_name(tombstone.kind),
            tombstone.project_id.to_string(),
            tombstone.revision as i64,
            to_millis(tombstone.deleted_at),
            tombstone.deleted_by.to_string(),
            global_revision.map(|revision| revision as i64),
        ])?;
    Ok(())
}
