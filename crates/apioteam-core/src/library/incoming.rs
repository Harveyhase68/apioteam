//! Changes that do not come from the editor: imports and synchronization.

use super::actions::keep_in_trash;
use super::content::{Object, definition, draft, set_method, store};
use super::{Location, child_kind, committed, locate, locate_existing, parent_column, table, uuid};
use crate::domain::{Content, ObjectKind, content_hash, to_millis};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

/// What is known about a UUID.
pub enum Known {
    /// Neither used nor reserved.
    Nothing,
    Existing(ObjectKind),
    /// In the trash or removed for good.
    Deleted(ObjectKind),
}

pub fn known(connection: &Connection, id: Uuid) -> Result<Known> {
    match locate(connection, id) {
        Ok(Location { kind, deleted: false, .. }) => Ok(Known::Existing(kind)),
        Ok(Location { kind, .. }) => Ok(Known::Deleted(kind)),
        Err(Error::NotFound) => {
            let kind: Option<String> = connection
                .prepare_cached("SELECT kind FROM tombstone WHERE object_id = ?1")?
                .query_row([id.to_string()], |row| row.get(0))
                .optional()?;
            Ok(kind.map_or(Known::Nothing, |kind| {
                Known::Deleted(match kind.as_str() {
                    "project" => ObjectKind::Project,
                    "collection" => ObjectKind::Collection,
                    "request" => ObjectKind::Request,
                    _ => ObjectKind::Response,
                })
            }))
        }
        Err(error) => Err(error),
    }
}

/// Adds an object as it is, with its own ID and revision.
pub fn insert(connection: &Connection, object: &Object) -> Result<()> {
    let table = table(object.kind());
    let meta = object.meta();
    connection.execute(
        &format!(
            "INSERT INTO {table} (id, revision, created_at, updated_at, updated_by, name{})
             VALUES (?1, 0, ?2, ?3, ?4, ?5{})",
            if object.parent().is_some() {
                format!(", {}", parent_column(object.kind()))
            } else {
                String::new()
            },
            if object.parent().is_some() { ", ?6" } else { "" },
        ),
        rusqlite::params_from_iter(
            [
                Some(rusqlite::types::Value::from(meta.id.to_string())),
                Some(to_millis(meta.created_at).into()),
                Some(to_millis(meta.updated_at).into()),
                Some(meta.updated_by.to_string().into()),
                Some(object.name().to_owned().into()),
                object.parent().map(|parent| parent.to_string().into()),
            ]
            .into_iter()
            .flatten(),
        ),
    )?;
    overwrite(connection, object)
}

/// Replaces the saved version of an existing object. A draft stays, but cannot
/// be saved without looking at the new version.
pub fn overwrite(connection: &Connection, object: &Object) -> Result<()> {
    let table = table(object.kind());
    let meta = object.meta();
    let id = meta.id.to_string();
    let new = object.content();
    if let Some((_, edited)) = draft(connection, object.kind(), meta.id)? {
        let old = committed(connection, meta.id)?.content();
        if edited == new {
            connection.execute("DELETE FROM draft WHERE object_id = ?1", [&id])?;
        } else if old != new {
            connection.execute(
                "UPDATE draft SET base_definition = coalesce(base_definition, ?2) WHERE object_id = ?1",
                params![id, definition(&old)?],
            )?;
        }
    }
    connection.execute(
        &format!(
            "UPDATE {table} SET revision = ?2, updated_at = ?3, updated_by = ?4, name = ?5, sort_key = ?6,
                    definition = ?7, content_hash = ?8 WHERE id = ?1"
        ),
        params![
            id,
            meta.revision.max(1) as i64,
            to_millis(meta.updated_at),
            meta.updated_by.to_string(),
            object.name(),
            object.sort_key(),
            definition(&object.content())?,
            content_hash(object)?,
        ],
    )?;
    if let Some(parent) = object.parent() {
        let column = parent_column(object.kind());
        connection.execute(
            &format!("UPDATE {table} SET {column} = ?2 WHERE id = ?1"),
            params![id, parent.to_string()],
        )?;
    }
    if draft(connection, object.kind(), meta.id)?.is_none() {
        set_method(connection, meta.id, &object.content())?;
    }
    Ok(())
}

/// Replaces an object, including its draft. What was there goes to the trash as a copy.
pub fn replace(connection: &Connection, client_id: Uuid, object: &mut Object) -> Result<()> {
    let id = object.meta().id;
    let previous = committed(connection, id)?.meta().revision;
    keep_in_trash(connection, client_id, id)?;
    connection.execute("DELETE FROM draft WHERE object_id = ?1", [id.to_string()])?;
    object.meta_mut().revision = previous.max(object.meta().revision) + 1;
    overwrite(connection, object)
}

/// An object and everything in it, containers first; or everything there is.
pub fn subtree(connection: &Connection, root: Option<Uuid>) -> Result<Vec<Uuid>> {
    let mut all = Vec::new();
    let (mut level, mut kind) = match root {
        Some(root) => (vec![root], locate_existing(connection, root)?.kind),
        None => {
            let mut statement =
                connection.prepare_cached("SELECT id FROM project WHERE deleted = 0 ORDER BY id")?;
            let ids = statement.query_map([], |row| uuid(row, 0))?.collect::<rusqlite::Result<_>>()?;
            (ids, ObjectKind::Project)
        }
    };
    loop {
        all.extend(&level);
        let Some(child) = child_kind(kind) else { return Ok(all) };
        let mut statement = connection.prepare_cached(&format!(
            "SELECT id FROM {} WHERE {} = ?1 AND deleted = 0 ORDER BY id",
            table(child),
            parent_column(child)
        ))?;
        let mut next = Vec::new();
        for id in level {
            let ids = statement.query_map([id.to_string()], |row| uuid(row, 0))?;
            next.extend(ids.collect::<rusqlite::Result<Vec<_>>>()?);
        }
        level = next;
        kind = child;
    }
}

pub fn project_of(connection: &Connection, id: Uuid) -> Result<Uuid> {
    let mut id = id;
    while let Some(parent) = locate(connection, id)?.parent {
        id = parent;
    }
    Ok(id)
}

/// The saved content and the draft, if there is one.
pub fn for_each_version(connection: &Connection, id: Uuid, visit: &mut dyn FnMut(&Content)) -> Result<()> {
    let object = committed(connection, id)?;
    visit(&object.content());
    if let Some((_, content)) = draft(connection, object.kind(), id)? {
        visit(&content);
    }
    Ok(())
}

/// Makes the same change to the saved content and to the draft.
pub fn edit_everywhere(
    connection: &Connection,
    client_id: Uuid,
    id: Uuid,
    change: &mut dyn FnMut(&mut Content) -> Result<()>,
) -> Result<()> {
    let mut object = committed(connection, id)?;
    // First, because saving moves the revision that the draft is based on.
    if let Some((_, mut content)) = draft(connection, object.kind(), id)? {
        change(&mut content)?;
        connection.execute(
            "UPDATE draft SET definition = ?2 WHERE object_id = ?1",
            params![id.to_string(), definition(&content)?],
        )?;
    }
    if object.meta().revision > 0 {
        let mut content = object.content();
        change(&mut content)?;
        object.set_content(content)?;
        store(connection, client_id, &object)?;
    }
    Ok(())
}
