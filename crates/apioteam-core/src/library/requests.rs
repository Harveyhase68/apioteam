use super::tree::{TreeNode, node};
use super::{table, uuid};
use crate::domain::{
    Collection, CollectionContent, ObjectKind, ObjectMeta, Project, ProjectContent, Request, RequestContent,
    content_hash, from_millis, now, to_millis,
};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::de::DeserializeOwned;
use uuid::Uuid;

/// The request as the user sees it: with the draft, if there is one.
pub fn request(connection: &Connection, id: Uuid) -> Result<Request> {
    let mut request = committed_request(connection, id)?;
    if let Some((_, content)) = draft(connection, id)? {
        request.content = content;
    }
    Ok(request)
}

/// Stores edits. If they equal the committed content, the draft disappears.
pub fn save_draft(connection: &Connection, id: Uuid, content: &RequestContent) -> Result<TreeNode> {
    let committed = committed_request(connection, id)?;
    if *content == committed.content {
        return discard_draft(connection, id);
    }
    // The base stays the same for as long as the draft exists.
    connection.execute(
        "INSERT INTO draft (object_id, kind, base_revision, definition, updated_at)
         VALUES (?1, 'request', ?2, ?3, ?4)
         ON CONFLICT (object_id) DO UPDATE SET definition = excluded.definition, updated_at = excluded.updated_at",
        params![
            id.to_string(),
            committed.meta.revision as i64,
            serde_json::to_string(content)?,
            to_millis(now())
        ],
    )?;
    set_method(connection, id, &content.method)?;
    node(connection, id)
}

pub fn discard_draft(connection: &Connection, id: Uuid) -> Result<TreeNode> {
    let committed = committed_request(connection, id)?;
    delete_draft(connection, id)?;
    set_method(connection, id, &committed.content.method)?;
    node(connection, id)
}

/// Makes the draft the saved version. Without changes, no revision is created.
pub fn commit(connection: &Connection, client_id: Uuid, id: Uuid) -> Result<TreeNode> {
    let mut request = committed_request(connection, id)?;
    if let Some((base_revision, content)) = draft(connection, id)? {
        if base_revision != request.meta.revision {
            return Err(Error::DraftOutdated);
        }
        request.content = content;
        delete_draft(connection, id)?;
    }
    store(connection, ObjectKind::Request, &request.meta, client_id, &request, &request.content)?;
    set_method(connection, id, &request.content.method)?;
    node(connection, id)
}

/// Gives a newly created object the content, draft and position of another one.
pub fn copy_content(
    connection: &Connection,
    client_id: Uuid,
    kind: ObjectKind,
    source: Uuid,
    target: Uuid,
    sort_key: &str,
) -> Result<()> {
    let table = table(kind);
    let ids = (source.to_string(), target.to_string());
    connection.execute(
        &format!(
            "UPDATE {table} SET sort_key = ?3, definition = (SELECT definition FROM {table} WHERE id = ?1)
             WHERE id = ?2"
        ),
        params![ids.0, ids.1, sort_key],
    )?;
    if kind != ObjectKind::Request {
        return commit_structure(connection, client_id, kind, target, |_| {});
    }
    // What was never saved stays new in the copy.
    if committed_request(connection, source)?.meta.revision > 0 {
        commit(connection, client_id, target)?;
    }
    connection.execute(
        "INSERT INTO draft (object_id, kind, base_revision, definition, updated_at)
         SELECT ?2, kind, (SELECT revision FROM request WHERE id = ?2), definition, ?3
         FROM draft WHERE object_id = ?1",
        params![ids.0, ids.1, to_millis(now())],
    )?;
    connection.execute(
        "UPDATE request SET method = (SELECT method FROM request WHERE id = ?1) WHERE id = ?2",
        params![ids.0, ids.1],
    )?;
    Ok(())
}

/// Records that a name, position or setting of a committed object changed.
/// `change` may modify the settings of a container.
pub fn commit_structure(
    connection: &Connection,
    client_id: Uuid,
    kind: ObjectKind,
    id: Uuid,
    change: impl FnOnce(&mut crate::domain::SortMode),
) -> Result<()> {
    match kind {
        ObjectKind::Project => {
            let mut project = project(connection, id)?;
            change(&mut project.content.settings.sort);
            store(connection, kind, &project.meta, client_id, &project, &project.content)
        }
        ObjectKind::Collection => {
            let mut collection = collection(connection, id)?;
            change(&mut collection.content.settings.sort);
            store(connection, kind, &collection.meta, client_id, &collection, &collection.content)
        }
        _ => {
            let request = committed_request(connection, id)?;
            // New requests stay new until the user saves them.
            if request.meta.revision == 0 {
                return Ok(());
            }
            store(connection, kind, &request.meta, client_id, &request, &request.content)
        }
    }
}

/// Writes definition and hash, and raises the revision if the content changed.
/// A draft that was based on the previous revision stays valid.
fn store(
    connection: &Connection,
    kind: ObjectKind,
    meta: &ObjectMeta,
    client_id: Uuid,
    object: &impl serde::Serialize,
    content: &impl serde::Serialize,
) -> Result<()> {
    let table = table(kind);
    let id = meta.id.to_string();
    let hash = content_hash(object)?;
    let stored: Option<String> =
        connection
            .query_row(&format!("SELECT content_hash FROM {table} WHERE id = ?1"), [&id], |r| r.get(0))?;
    if stored.as_ref() == Some(&hash) {
        return Ok(());
    }
    let previous = meta.revision as i64;
    connection.execute(
        &format!(
            "UPDATE {table} SET revision = ?2, updated_at = ?3, updated_by = ?4, definition = ?5,
                    content_hash = ?6 WHERE id = ?1"
        ),
        params![
            id,
            previous + 1,
            to_millis(now()),
            client_id.to_string(),
            serde_json::to_string(content)?,
            hash
        ],
    )?;
    connection.execute(
        "UPDATE draft SET base_revision = ?2 + 1 WHERE object_id = ?1 AND base_revision = ?2",
        params![id, previous],
    )?;
    Ok(())
}

fn project(connection: &Connection, id: Uuid) -> Result<Project> {
    load(connection, "SELECT NULL", ObjectKind::Project, id, |meta, _, name, sort_key, content| {
        Ok(Project { meta, name, sort_key, content: parse::<ProjectContent>(content)? })
    })
}

fn collection(connection: &Connection, id: Uuid) -> Result<Collection> {
    load(
        connection,
        "SELECT project_id",
        ObjectKind::Collection,
        id,
        |meta, parent, name, sort_key, content| {
            let project_id = parent.ok_or(Error::NotFound)?;
            Ok(Collection { meta, project_id, name, sort_key, content: parse::<CollectionContent>(content)? })
        },
    )
}

fn committed_request(connection: &Connection, id: Uuid) -> Result<Request> {
    load(
        connection,
        "SELECT collection_id",
        ObjectKind::Request,
        id,
        |meta, parent, name, sort_key, content| {
            let collection_id = parent.ok_or(Error::NotFound)?;
            Ok(Request { meta, collection_id, name, sort_key, content: parse::<RequestContent>(content)? })
        },
    )
}

fn load<T>(
    connection: &Connection,
    select_parent: &str,
    kind: ObjectKind,
    id: Uuid,
    build: impl FnOnce(ObjectMeta, Option<Uuid>, String, String, Option<String>) -> Result<T>,
) -> Result<T> {
    let sql = format!(
        "{select_parent}, id, revision, created_at, updated_at, updated_by, name, sort_key, definition
         FROM {} WHERE id = ?1 AND deleted = 0",
        table(kind)
    );
    let read = |row: &Row<'_>| {
        let revision: i64 = row.get(2)?;
        let meta = ObjectMeta {
            id: uuid(row, 1)?,
            revision: revision.unsigned_abs(),
            created_at: from_millis(row.get(3)?),
            updated_at: from_millis(row.get(4)?),
            updated_by: uuid(row, 5)?,
            deleted: false,
        };
        Ok((meta, super::optional_uuid(row, 0)?, row.get(6)?, row.get(7)?, row.get(8)?))
    };
    let row = connection.prepare_cached(&sql)?.query_row([id.to_string()], read).optional()?;
    let (meta, parent, name, sort_key, content) = row.ok_or(Error::NotFound)?;
    build(meta, parent, name, sort_key, content)
}

/// Objects without a definition were never committed and have default content.
fn parse<T: DeserializeOwned + Default>(json: Option<String>) -> Result<T> {
    Ok(json.map(|json| serde_json::from_str(&json)).transpose()?.unwrap_or_default())
}

fn draft(connection: &Connection, id: Uuid) -> Result<Option<(u64, RequestContent)>> {
    let row: Option<(i64, String)> = connection
        .prepare_cached("SELECT base_revision, definition FROM draft WHERE object_id = ?1")?
        .query_row([id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    row.map(|(base, json)| Ok((base.unsigned_abs(), serde_json::from_str(&json)?))).transpose()
}

fn delete_draft(connection: &Connection, id: Uuid) -> Result<()> {
    connection.execute("DELETE FROM draft WHERE object_id = ?1", [id.to_string()])?;
    Ok(())
}

/// The tree shows the method the user is working with.
fn set_method(connection: &Connection, id: Uuid, method: &str) -> Result<()> {
    connection.execute("UPDATE request SET method = ?2 WHERE id = ?1", params![id.to_string(), method])?;
    Ok(())
}
