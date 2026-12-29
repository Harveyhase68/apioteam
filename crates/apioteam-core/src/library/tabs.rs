use super::uuid;
use crate::Result;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

/// Items that are open, restored at the next start.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "library.ts")]
pub struct OpenTabs {
    pub items: Vec<Uuid>,
    pub active: Option<Uuid>,
}

pub fn open_tabs(connection: &Connection) -> Result<OpenTabs> {
    let mut statement = connection.prepare_cached(
        "SELECT object_id, active FROM open_item WHERE object_id IN (
             SELECT id FROM project WHERE deleted = 0 UNION ALL
             SELECT id FROM collection WHERE deleted = 0 UNION ALL
             SELECT id FROM request WHERE deleted = 0)
         ORDER BY position",
    )?;
    let mut tabs = OpenTabs::default();
    for row in statement.query_map([], |row| Ok((uuid(row, 0)?, row.get(1)?)))? {
        let (id, active): (Uuid, bool) = row?;
        tabs.items.push(id);
        if active {
            tabs.active = Some(id);
        }
    }
    Ok(tabs)
}

pub fn set_open_tabs(connection: &Connection, tabs: &OpenTabs) -> Result<()> {
    connection.execute("DELETE FROM open_item", [])?;
    // Items that no longer exist are left out when reading.
    let mut insert = connection.prepare_cached(
        "INSERT OR IGNORE INTO open_item (object_id, position, active) VALUES (?1, ?2, ?3)",
    )?;
    for (position, id) in tabs.items.iter().enumerate() {
        insert.execute(params![id.to_string(), position as i64, tabs.active == Some(*id)])?;
    }
    Ok(())
}
