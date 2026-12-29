//! What the user has to decide, and what the decisions do.

use super::merge::Inside;
use super::state::{
    Base, accept_deletion, add_tombstone, parse_id, parse_kind, remove_base, set_base, tombstone,
};
use crate::domain::{Content, ObjectKind, Tombstone, content_hash, now, to_millis};
use crate::library::{self, Action, Object};
use crate::repository::kind_name;
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "sync.ts")]
#[serde(rename_all = "snake_case")]
pub enum ConflictReason {
    BothModified,
    DeletedRemotely,
    DeletedLocally,
    MissingRemotely,
    /// The saved version was replaced while there was a draft.
    DraftOutdated,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "sync.ts")]
pub struct Conflict {
    /// The item it is about.
    pub id: Uuid,
    pub repository: Uuid,
    pub kind: ObjectKind,
    pub name: String,
    pub reason: ConflictReason,
    /// Changed items inside of a deleted project or collection.
    pub inside: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "sync.ts")]
#[serde(rename_all = "snake_case")]
pub enum ChangedBy {
    Mine,
    Theirs,
    Both,
}

/// One field that is not the same on both sides, as readable text.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "sync.ts")]
pub struct FieldDifference {
    pub field: String,
    pub base: Option<String>,
    pub mine: Option<String>,
    pub theirs: Option<String>,
    pub changed_by: ChangedBy,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "sync.ts")]
pub struct Comparison {
    pub id: Uuid,
    pub kind: ObjectKind,
    pub name: String,
    pub reason: ConflictReason,
    pub fields: Vec<FieldDifference>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, TS)]
#[ts(export, export_to = "sync.ts")]
#[serde(tag = "type", rename_all = "snake_case")]
/// Versions that are not used any more go to the trash.
pub enum Resolution {
    Mine,
    Theirs,
    /// Theirs keeps its place, mine becomes a copy. Requests only.
    Both,
    /// Mine, but with these fields from the other side.
    Merge {
        theirs: Vec<String>,
    },
    /// For something that was deleted on one side.
    Delete,
    Keep,
}

struct Row {
    repository: Uuid,
    kind: ObjectKind,
    reason: ConflictReason,
    base: Option<String>,
    remote: Option<String>,
    remote_revision: u64,
    inside: BTreeMap<Uuid, Inside>,
}

fn open(connection: &Connection, id: Uuid) -> Result<Row> {
    let row = connection
        .prepare_cached(
            "SELECT repository_id, kind, reason, base, remote, remote_revision, inside
             FROM conflict WHERE object_id = ?1 AND resolved_at IS NULL",
        )?
        .query_row([id.to_string()], |row| {
            let reason: String = row.get(2)?;
            let inside: Option<String> = row.get(6)?;
            Ok(Row {
                repository: parse_id(row, 0)?,
                kind: parse_kind(row.get_ref(1)?.as_str()?),
                reason: parse_reason(&reason),
                base: row.get(3)?,
                remote: row.get(4)?,
                remote_revision: row.get::<_, Option<i64>>(5)?.unwrap_or(0).unsigned_abs(),
                inside: inside.and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default(),
            })
        })
        .optional()?;
    row.ok_or(Error::NotFound)
}

fn parse_reason(name: &str) -> ConflictReason {
    match name {
        "both_modified" => ConflictReason::BothModified,
        "deleted_remotely" => ConflictReason::DeletedRemotely,
        "deleted_locally" => ConflictReason::DeletedLocally,
        _ => ConflictReason::MissingRemotely,
    }
}

pub fn conflicts(connection: &Connection) -> Result<Vec<Conflict>> {
    let mut statement = connection.prepare_cached(
        "SELECT object_id, repository_id, kind, reason, coalesce(local, remote, base), inside
         FROM conflict WHERE resolved_at IS NULL ORDER BY detected_at, object_id",
    )?;
    let rows = statement.query_map([], |row| {
        let (reason, json, inside): (String, Option<String>, Option<String>) =
            (row.get(3)?, row.get(4)?, row.get(5)?);
        let object: Option<Value> = json.and_then(|json| serde_json::from_str(&json).ok());
        let name = object.and_then(|object| Some(object.get("name")?.as_str()?.to_owned()));
        let inside: Option<Map<String, Value>> = inside.and_then(|json| serde_json::from_str(&json).ok());
        Ok(Conflict {
            id: parse_id(row, 0)?,
            repository: parse_id(row, 1)?,
            kind: parse_kind(row.get_ref(2)?.as_str()?),
            name: name.unwrap_or_default(),
            reason: parse_reason(&reason),
            inside: inside.map_or(0, |inside| inside.len()),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The three versions of an item with an open conflict or an outdated draft.
struct Versions {
    kind: ObjectKind,
    reason: ConflictReason,
    base: Option<Map<String, Value>>,
    mine: Option<Object>,
    theirs: Option<Object>,
}

fn versions(connection: &Connection, id: Uuid) -> Result<Versions> {
    match open(connection, id) {
        Ok(row) => {
            let mine = match library::committed(connection, id) {
                Ok(object) => Some(object),
                Err(Error::NotFound) => None,
                Err(error) => return Err(error),
            };
            let theirs = row.remote.map(|json| Object::from_json(row.kind, &json)).transpose()?;
            let base = row.base.map(|json| serde_json::from_str(&json)).transpose()?;
            Ok(Versions { kind: row.kind, reason: row.reason, base, mine, theirs })
        }
        Err(Error::NotFound) if library::is_outdated(connection, id)? => {
            let theirs = library::committed(connection, id)?;
            let base: String = connection.query_row(
                "SELECT base_definition FROM draft WHERE object_id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )?;
            // Drafts only have content, so everything else is the same.
            let mut fields = fields(&theirs)?;
            fields.extend(serde_json::from_str::<Map<String, Value>>(&base)?);
            Ok(Versions {
                kind: theirs.kind(),
                reason: ConflictReason::DraftOutdated,
                base: Some(fields),
                mine: Some(library::current(connection, id)?),
                theirs: Some(theirs),
            })
        }
        Err(error) => Err(error),
    }
}

/// What users can compare: everything but the bookkeeping.
fn fields(object: &Object) -> Result<Map<String, Value>> {
    let Value::Object(mut fields) = serde_json::to_value(object)? else { return Ok(Map::new()) };
    for name in ["id", "revision", "created_at", "updated_at", "updated_by", "deleted"] {
        fields.remove(name);
    }
    Ok(fields)
}

pub fn compare(connection: &Connection, id: Uuid) -> Result<Comparison> {
    let versions = versions(connection, id)?;
    let object = versions.mine.as_ref().or(versions.theirs.as_ref());
    let name = object.map(|object| object.name().to_owned()).unwrap_or_default();
    let mut comparison =
        Comparison { id, kind: versions.kind, name, reason: versions.reason, fields: Vec::new() };
    // Without both sides, there is nothing to choose field by field.
    if let (Some(mine), Some(theirs)) = (&versions.mine, &versions.theirs) {
        let (mine, theirs) = (fields(mine)?, fields(theirs)?);
        let base = versions.base.unwrap_or_default();
        let names: BTreeSet<&String> = mine.keys().chain(theirs.keys()).collect();
        for field in names {
            let (base, mine, theirs) = (base.get(field), mine.get(field), theirs.get(field));
            if mine == theirs {
                continue;
            }
            let changed_by = match (mine == base, theirs == base) {
                (true, _) => ChangedBy::Theirs,
                (_, true) => ChangedBy::Mine,
                _ => ChangedBy::Both,
            };
            let text = |value: Option<&Value>| value.map(|value| readable(connection, field, value));
            comparison.fields.push(FieldDifference {
                field: field.clone(),
                base: text(base),
                mine: text(mine),
                theirs: text(theirs),
                changed_by,
            });
        }
    }
    Ok(comparison)
}

fn readable(connection: &Connection, field: &str, value: &Value) -> String {
    if matches!(field, "project_id" | "collection_id")
        && let Some(id) = value.as_str().and_then(|id| Uuid::parse_str(id).ok())
        && let Ok(node) = library::node(connection, id)
    {
        return node.name;
    }
    if field == "body"
        && let Some(lines) = value.get("text").and_then(Value::as_array)
    {
        return lines.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
    }
    let is_empty = |value: &Value| value.as_array().is_some_and(Vec::is_empty);
    match value {
        Value::String(text) => text.clone(),
        value if is_empty(value) => String::new(),
        Value::Array(items) if items.iter().all(|item| item.get("name").is_some()) => {
            items.iter().map(name_and_value).collect::<Vec<_>>().join("\n")
        }
        value => serde_json::to_string_pretty(value).unwrap_or_default(),
    }
}

/// One line for a header, query parameter or variable.
fn name_and_value(item: &Value) -> String {
    let text = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default();
    let value = match item.get("value") {
        Some(Value::Object(_)) => "••••••",
        _ => text("value"),
    };
    let off = if item.get("enabled") == Some(&Value::Bool(false)) { " (off)" } else { "" };
    format!("{}: {value}{off}", text("name"))
}

/// Applies a decision here. The next synchronization publishes it.
pub fn resolve(connection: &Connection, client: Uuid, id: Uuid, resolution: &Resolution) -> Result<()> {
    let row = match open(connection, id) {
        Ok(row) => row,
        Err(Error::NotFound) => return resolve_draft(connection, client, id, resolution),
        Err(error) => return Err(error),
    };
    let repository = row.repository;
    let remote = row.remote.as_ref().map(|json| Object::from_json(row.kind, json)).transpose()?;
    // From now on, both sides are compared with what the other side has.
    let accept_remote = || -> Result<()> {
        let (Some(remote), Some(json)) = (&remote, &row.remote) else { return Err(Error::InvalidPlace) };
        let hash = content_hash(remote)?;
        let (kind, revision, json) = (row.kind, row.remote_revision, Some(json.clone()));
        set_base(connection, repository, id, &Base { kind, revision, hash, json, pushed: None })
    };
    match (row.reason, resolution) {
        (ConflictReason::BothModified, Resolution::Mine) => {
            library::keep_version_in_trash(connection, client, remote.as_ref().ok_or(Error::InvalidPlace)?)?;
            accept_remote()?;
            raise_revision(connection, row.kind, id, row.remote_revision)?;
        }
        (ConflictReason::BothModified, Resolution::Merge { theirs }) => {
            let (Some(remote), mine) = (&remote, library::committed(connection, id)?) else {
                return Err(Error::InvalidPlace);
            };
            let merged = merge_fields(&mine, remote, theirs)?;
            check_parent(connection, &merged)?;
            accept_remote()?;
            library::keep_in_trash(connection, client, id)?;
            library::keep_version_in_trash(connection, client, remote)?;
            library::overwrite(connection, &merged)?;
            raise_revision(connection, row.kind, id, row.remote_revision)?;
        }
        (ConflictReason::BothModified, Resolution::Theirs | Resolution::Both) => {
            let Some(mut remote) = remote.clone() else { return Err(Error::InvalidPlace) };
            check_parent(connection, &remote)?;
            keep_mine(connection, client, row.kind, id, resolution)?;
            connection.execute("DELETE FROM draft WHERE object_id = ?1", [id.to_string()])?;
            remote.meta_mut().revision = row.remote_revision;
            library::overwrite(connection, &remote)?;
            accept_remote()?;
        }
        (ConflictReason::DeletedRemotely | ConflictReason::MissingRemotely, Resolution::Delete) => {
            library::apply(connection, client, Action::Delete { id })?;
        }
        (ConflictReason::DeletedRemotely, Resolution::Keep) => {
            library::replace_with_copy(connection, client, id)?;
        }
        (ConflictReason::MissingRemotely, Resolution::Keep) => {
            // Publishes it again, with everything inside that is missing as well.
            let mut ids = library::subtree(connection, Some(id))?;
            ids.retain(|inside| *inside == id || open(connection, *inside).is_ok());
            for inside in ids {
                remove_base(connection, repository, inside)?;
                close(connection, inside, "keep")?;
            }
            return Ok(());
        }
        (ConflictReason::DeletedLocally, Resolution::Delete) => {
            let remote = remote.as_ref().ok_or(Error::InvalidPlace)?;
            accept_deletion(connection, id, &content_hash(remote)?)?;
            // With the same time, so that taking the deletion back takes back all of it.
            let deleted_at = tombstone(connection, id)?.ok_or(Error::NotFound)?.deleted_at;
            for (id, inside) in &row.inside {
                let tombstone = Tombstone {
                    id: *id,
                    kind: inside.kind,
                    project_id: inside.project,
                    revision: inside.revision + 1,
                    deleted: true,
                    deleted_at,
                    deleted_by: client,
                };
                // Something moved here remotely can still be somewhere else locally.
                if library::node(connection, *id).is_ok() {
                    library::apply(connection, client, Action::Delete { id: *id })?;
                }
                add_tombstone(connection, &tombstone, None)?;
                accept_deletion(connection, *id, &inside.hash)?;
            }
        }
        (ConflictReason::DeletedLocally, Resolution::Keep) => {
            // Its container was deleted for everybody, so there is no place for it any more.
            if let Some(remote) = &remote
                && let Some(parent) = remote.parent()
                && connection
                    .prepare_cached(
                        "SELECT 1 FROM tombstone WHERE object_id = ?1 AND global_revision IS NOT NULL",
                    )?
                    .exists([parent.to_string()])?
            {
                return Err(Error::PlaceDeleted);
            }
            take_back(connection, client, repository, id)?;
        }
        _ => return Err(Error::InvalidPlace),
    }
    let name = match resolution {
        Resolution::Mine => "mine",
        Resolution::Theirs => "theirs",
        Resolution::Both => "both",
        Resolution::Merge { .. } => "merge",
        Resolution::Delete => "delete",
        Resolution::Keep => "keep",
    };
    close(connection, id, name)
}

fn close(connection: &Connection, id: Uuid, resolution: &str) -> Result<()> {
    connection.execute(
        "UPDATE conflict SET resolved_at = ?2, resolution = ?3 WHERE object_id = ?1 AND resolved_at IS NULL",
        params![id.to_string(), to_millis(now()), resolution],
    )?;
    Ok(())
}

fn raise_revision(connection: &Connection, kind: ObjectKind, id: Uuid, remote: u64) -> Result<()> {
    let table = kind_name(kind);
    connection.execute(
        &format!("UPDATE {table} SET revision = max(revision, ?2) + 1 WHERE id = ?1"),
        params![id.to_string(), remote as i64],
    )?;
    Ok(())
}

fn check_parent(connection: &Connection, object: &Object) -> Result<()> {
    match object.parent() {
        Some(parent) => library::node(connection, parent).map(|_| ()).map_err(|error| match error {
            Error::NotFound => Error::ParentDeleted(object.name().into()),
            error => error,
        }),
        None => Ok(()),
    }
}

/// Before the other version takes its place.
fn keep_mine(
    connection: &Connection,
    client: Uuid,
    kind: ObjectKind,
    id: Uuid,
    resolution: &Resolution,
) -> Result<()> {
    if *resolution != Resolution::Both {
        return library::keep_in_trash(connection, client, id);
    }
    if kind != ObjectKind::Request {
        return Err(Error::InvalidPlace);
    }
    library::apply(connection, client, Action::Copy { id })?;
    Ok(())
}

fn merge_fields(mine: &Object, theirs: &Object, take: &[String]) -> Result<Object> {
    let (Value::Object(mut merged), others) = (serde_json::to_value(mine)?, fields(theirs)?) else {
        return Err(Error::InvalidPlace);
    };
    let known = fields(mine)?;
    for name in take {
        match others.get(name) {
            Some(value) => {
                merged.insert(name.clone(), value.clone());
            }
            None if known.contains_key(name) => {
                merged.remove(name);
            }
            None => return Err(Error::InvalidPlace),
        }
    }
    Object::from_json(mine.kind(), &Value::Object(merged).to_string())
}

/// Undoes a deletion that the remote does not know yet.
fn take_back(connection: &Connection, client: Uuid, repository: Uuid, id: Uuid) -> Result<()> {
    match library::apply(connection, client, Action::Restore { id }) {
        Err(Error::NotFound) => {
            // Already removed from the trash; the remote still has everything.
            // Deletions that the user has confirmed stay.
            let mut statement = connection.prepare_cached(
                "DELETE FROM tombstone WHERE global_revision IS NULL AND deleted_at =
                     (SELECT deleted_at FROM tombstone WHERE object_id = ?1)
                 AND (object_id = ?1 OR accepted_hash IS NULL)
                 AND object_id NOT IN (SELECT id FROM project UNION ALL SELECT id FROM collection
                                       UNION ALL SELECT id FROM request) RETURNING object_id",
            )?;
            let ids = statement.query_map([id.to_string()], |row| parse_id(row, 0))?;
            for id in ids.collect::<rusqlite::Result<Vec<_>>>()? {
                remove_base(connection, repository, id)?;
            }
            Ok(())
        }
        result => result.map(|_| ()),
    }
}

fn resolve_draft(connection: &Connection, client: Uuid, id: Uuid, resolution: &Resolution) -> Result<()> {
    if !library::is_outdated(connection, id)? {
        return Err(Error::NotFound);
    }
    let saved = library::committed(connection, id)?;
    match resolution {
        Resolution::Mine | Resolution::Merge { .. } => {
            let mut object = library::current(connection, id)?;
            library::keep_version_in_trash(connection, client, &saved)?;
            if let Resolution::Merge { theirs } = resolution {
                library::keep_in_trash(connection, client, id)?;
                object = merge_fields(&object, &saved, theirs)?;
            }
            save_over(connection, client, id, object.content())
        }
        Resolution::Theirs | Resolution::Both => {
            keep_mine(connection, client, saved.kind(), id, resolution)?;
            library::discard_draft(connection, id).map(|_| ())
        }
        _ => Err(Error::InvalidPlace),
    }
}

fn save_over(connection: &Connection, client: Uuid, id: Uuid, content: Content) -> Result<()> {
    connection.execute("UPDATE draft SET base_definition = NULL WHERE object_id = ?1", [id.to_string()])?;
    library::save_draft(connection, id, content)?;
    library::commit(connection, client, id).map(|_| ())
}
