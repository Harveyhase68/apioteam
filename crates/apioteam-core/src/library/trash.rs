use super::uuid;
use crate::Result;
use crate::domain::{ObjectKind, now, to_millis};
use rusqlite::Connection;
use serde::Serialize;
use ts_rs::TS;
use uuid::Uuid;

/// Deleted objects are kept for 30 days.
const RETENTION_MILLIS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Something the user deleted. What was inside it is only counted.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "library.ts")]
pub struct TrashItem {
    pub id: Uuid,
    pub kind: ObjectKind,
    pub name: String,
    /// Names of the containers it was in.
    pub path: Vec<String>,
    /// Collections and requests deleted together with it.
    pub contains: u32,
    #[ts(type = "number")]
    pub deleted_at: i64,
}

/// Newest first.
pub fn trash(connection: &Connection) -> Result<Vec<TrashItem>> {
    // An item was deleted with its parent if both have the same time.
    let mut statement = connection.prepare_cached(
        "SELECT t.object_id, t.kind, coalesce(p.name, c.name, r.name), t.deleted_at,
                (SELECT count(*) - 1 FROM tombstone s WHERE s.deleted_at = t.deleted_at),
                cp.name, rc.name, rp.name
         FROM tombstone t
         LEFT JOIN project p ON p.id = t.object_id
         LEFT JOIN collection c ON c.id = t.object_id LEFT JOIN project cp ON cp.id = c.project_id
         LEFT JOIN request r ON r.id = t.object_id LEFT JOIN collection rc ON rc.id = r.collection_id
         LEFT JOIN project rp ON rp.id = rc.project_id
         LEFT JOIN tombstone parent ON parent.object_id = coalesce(c.project_id, r.collection_id)
         WHERE coalesce(p.deleted, c.deleted, r.deleted) = 1 AND parent.deleted_at IS NOT t.deleted_at
         ORDER BY t.deleted_at DESC",
    )?;
    let items = statement.query_map([], |row| {
        let kind: String = row.get(1)?;
        let path = [5, 7, 6].map(|column| row.get::<_, Option<String>>(column));
        Ok(TrashItem {
            id: uuid(row, 0)?,
            kind: match kind.as_str() {
                "project" => ObjectKind::Project,
                "collection" => ObjectKind::Collection,
                _ => ObjectKind::Request,
            },
            name: row.get(2)?,
            path: path.into_iter().collect::<rusqlite::Result<Vec<_>>>()?.into_iter().flatten().collect(),
            contains: row.get(4)?,
            deleted_at: row.get(3)?,
        })
    })?;
    Ok(items.collect::<rusqlite::Result<_>>()?)
}

/// Removes the content of everything in the trash. The UUIDs stay reserved.
pub fn empty_trash(connection: &Connection) -> Result<()> {
    remove_deleted_before(connection, i64::MAX)
}

/// Called when a database is opened.
pub fn remove_expired(connection: &Connection) -> Result<()> {
    remove_deleted_before(connection, to_millis(now()) - RETENTION_MILLIS)
}

fn remove_deleted_before(connection: &Connection, time: i64) -> Result<()> {
    // Bottom-up, so that something deleted later is not taken along by a
    // container; a container is only removed once it is empty or all expired.
    for table in ["request", "collection", "project"] {
        connection.execute(
            &format!(
                "DELETE FROM {table} WHERE deleted = 1
                 AND id IN (SELECT object_id FROM tombstone WHERE deleted_at < ?1)"
            ),
            [time],
        )?;
    }
    connection.execute(
        "DELETE FROM draft WHERE object_id IN (SELECT object_id FROM tombstone)
         AND object_id NOT IN (SELECT id FROM project UNION ALL SELECT id FROM collection
                               UNION ALL SELECT id FROM request)",
        [],
    )?;
    Ok(())
}
