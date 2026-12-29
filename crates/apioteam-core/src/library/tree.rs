use super::{optional_uuid, uuid};
use crate::domain::{ObjectKind, SortMode};
use crate::{Error, Result};
use rusqlite::{Connection, Row};
use serde::Serialize;
use ts_rs::TS;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use uuid::Uuid;

/// One row of the project tree, without the content of the object.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "library.ts")]
pub struct TreeNode {
    pub id: Uuid,
    pub kind: ObjectKind,
    pub parent: Option<Uuid>,
    pub name: String,
    /// The name without case and accents, for sorting and filtering.
    pub sort_name: String,
    /// Requests only.
    pub method: Option<String>,
    /// How the children are sorted; projects and collections only.
    pub sort: Option<SortMode>,
    pub sort_key: String,
    /// Milliseconds since the Unix epoch.
    #[ts(type = "number")]
    pub created_at: i64,
    /// Most important first. Empty means saved.
    pub states: Vec<ItemState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "library.ts")]
pub enum ItemState {
    Conflict,
    /// Never committed.
    New,
    /// Has a draft.
    Modified,
    /// Committed, but the repository has another version.
    Waiting,
}

/// Every level selects the same columns, so that they can be combined.
const NODES: &str = "
    WITH open_conflict AS (SELECT object_id FROM conflict WHERE resolved_at IS NULL),
    node AS (
        SELECT o.id, 'project' AS kind, NULL AS parent, o.name, NULL AS method,
               coalesce(json_extract(o.definition, '$.settings.sort'), 'newest') AS sort,
               o.sort_key, o.created_at, o.revision, o.content_hash, o.repository_id, o.deleted
        FROM project o
        UNION ALL
        SELECT o.id, 'collection', o.project_id, o.name, NULL,
               coalesce(json_extract(o.definition, '$.settings.sort'), 'newest'),
               o.sort_key, o.created_at, o.revision, o.content_hash, p.repository_id, o.deleted
        FROM collection o JOIN project p ON p.id = o.project_id
        UNION ALL
        SELECT o.id, 'request', o.collection_id, o.name, o.method, NULL,
               o.sort_key, o.created_at, o.revision, o.content_hash, p.repository_id, o.deleted
        FROM request o JOIN collection c ON c.id = o.collection_id JOIN project p ON p.id = c.project_id
    )
    SELECT n.id, n.kind, n.parent, n.name, n.method, n.sort, n.sort_key, n.created_at,
           n.id IN open_conflict,
           n.revision = 0,
           EXISTS (SELECT 1 FROM draft d WHERE d.object_id = n.id),
           n.revision > 0 AND n.repository_id IS NOT NULL AND n.content_hash IS NOT (
               SELECT b.content_hash FROM sync_base b
               WHERE b.repository_id = n.repository_id AND b.object_id = n.id)
    FROM node n WHERE n.deleted = 0";

/// All projects, collections and requests, in no particular order.
pub fn tree(connection: &Connection) -> Result<Vec<TreeNode>> {
    let mut statement = connection.prepare_cached(NODES)?;
    Ok(statement.query_map([], node_from_row)?.collect::<rusqlite::Result<_>>()?)
}

pub fn node(connection: &Connection, id: Uuid) -> Result<TreeNode> {
    let mut statement = connection.prepare_cached(&format!("{NODES} AND n.id = ?1"))?;
    statement.query_row([id.to_string()], node_from_row).map_err(|error| match error {
        rusqlite::Error::QueryReturnedNoRows => Error::NotFound,
        other => other.into(),
    })
}

fn node_from_row(row: &Row<'_>) -> rusqlite::Result<TreeNode> {
    let kind = match row.get_ref(1)?.as_str()? {
        "project" => ObjectKind::Project,
        "collection" => ObjectKind::Collection,
        _ => ObjectKind::Request,
    };
    let sort: Option<String> = row.get(5)?;
    let name: String = row.get(3)?;
    let mut states = Vec::new();
    for (column, state) in
        [(8, ItemState::Conflict), (9, ItemState::New), (10, ItemState::Modified), (11, ItemState::Waiting)]
    {
        if row.get(column)? {
            states.push(state);
        }
    }
    Ok(TreeNode {
        id: uuid(row, 0)?,
        kind,
        parent: optional_uuid(row, 2)?,
        sort_name: sort_name(&name),
        name,
        method: row.get(4)?,
        sort: sort.map(|sort| match sort.as_str() {
            "name" => SortMode::Name,
            "manual" => SortMode::Manual,
            _ => SortMode::Newest,
        }),
        sort_key: row.get(6)?,
        created_at: row.get(7)?,
        states,
    })
}

pub fn sort_name(name: &str) -> String {
    name.nfd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).collect()
}
