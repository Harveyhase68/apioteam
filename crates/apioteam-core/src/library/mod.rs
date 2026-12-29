//! Projects, collections and requests in the database.
//!
//! Structural changes (create, rename, move, sort, delete) are committed at
//! once and can be undone. Contents are edited as drafts.

mod actions;
mod content;
mod incoming;
pub(crate) mod order;
mod tabs;
mod trash;
mod tree;

pub use actions::{Action, Applied, Position, apply};
pub(crate) use actions::{keep_in_trash, keep_version_in_trash, replace_with_copy};
pub(crate) use content::{Object, committed, current, is_outdated};
pub use content::{commit, content, discard_draft, request, save_draft};
pub(crate) use incoming::{
    Known, edit_everywhere, for_each_version, insert, known, overwrite, project_of, replace, subtree,
};
pub use tabs::{OpenTabs, open_tabs, set_open_tabs};
pub use trash::{TrashItem, empty_trash, remove_expired, trash};
pub use tree::{ItemState, TreeNode, node, tree};

use crate::domain::ObjectKind;
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, Row};
use uuid::Uuid;

/// Table and parent column of each level.
fn table(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Project => "project",
        ObjectKind::Collection => "collection",
        ObjectKind::Request => "request",
        ObjectKind::Response => "response",
    }
}

fn parent_column(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Collection => "project_id",
        ObjectKind::Request => "collection_id",
        _ => "NULL",
    }
}

fn child_kind(kind: ObjectKind) -> Option<ObjectKind> {
    match kind {
        ObjectKind::Project => Some(ObjectKind::Collection),
        ObjectKind::Collection => Some(ObjectKind::Request),
        _ => None,
    }
}

/// Position in the hierarchy of an object that may be deleted.
struct Location {
    kind: ObjectKind,
    parent: Option<Uuid>,
    name: String,
    sort_key: String,
    deleted: bool,
}

fn locate(connection: &Connection, id: Uuid) -> Result<Location> {
    for kind in [ObjectKind::Request, ObjectKind::Collection, ObjectKind::Project] {
        let sql = format!(
            "SELECT {}, name, sort_key, deleted FROM {} WHERE id = ?1",
            parent_column(kind),
            table(kind)
        );
        let found = connection
            .prepare_cached(&sql)?
            .query_row([id.to_string()], |row| {
                Ok(Location {
                    kind,
                    parent: optional_uuid(row, 0)?,
                    name: row.get(1)?,
                    sort_key: row.get(2)?,
                    deleted: row.get(3)?,
                })
            })
            .optional()?;
        if let Some(location) = found {
            return Ok(location);
        }
    }
    Err(Error::NotFound)
}

/// Like [`locate`], but deleted objects count as missing.
fn locate_existing(connection: &Connection, id: Uuid) -> Result<Location> {
    let location = locate(connection, id)?;
    if location.deleted { Err(Error::NotFound) } else { Ok(location) }
}

fn uuid(row: &Row<'_>, index: usize) -> rusqlite::Result<Uuid> {
    let text: String = row.get(index)?;
    parse_uuid(index, &text)
}

fn optional_uuid(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<Uuid>> {
    let text: Option<String> = row.get(index)?;
    text.map(|text| parse_uuid(index, &text)).transpose()
}

fn parse_uuid(index: usize, text: &str) -> rusqlite::Result<Uuid> {
    Uuid::parse_str(text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, error.into())
    })
}

#[cfg(test)]
mod tests;
