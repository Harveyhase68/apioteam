use super::uuid;
use crate::Result;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

/// Requests that are open, restored at the next start.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "library.ts")]
pub struct OpenTabs {
    pub requests: Vec<Uuid>,
    pub active: Option<Uuid>,
}

pub fn open_tabs(connection: &Connection) -> Result<OpenTabs> {
    let mut statement = connection.prepare_cached(
        "SELECT t.request_id, t.active FROM open_tab t JOIN request r ON r.id = t.request_id
         WHERE r.deleted = 0 ORDER BY t.position",
    )?;
    let mut tabs = OpenTabs::default();
    for row in statement.query_map([], |row| Ok((uuid(row, 0)?, row.get(1)?)))? {
        let (id, active): (Uuid, bool) = row?;
        tabs.requests.push(id);
        if active {
            tabs.active = Some(id);
        }
    }
    Ok(tabs)
}

pub fn set_open_tabs(connection: &Connection, tabs: &OpenTabs) -> Result<()> {
    connection.execute("DELETE FROM open_tab", [])?;
    // A request may have been removed in the meantime; its tab is dropped.
    let mut insert = connection.prepare_cached(
        "INSERT OR IGNORE INTO open_tab (request_id, position, active)
         SELECT id, ?2, ?3 FROM request WHERE id = ?1",
    )?;
    for (position, id) in tabs.requests.iter().enumerate() {
        insert.execute(params![id.to_string(), position as i64, tabs.active == Some(*id)])?;
    }
    Ok(())
}
