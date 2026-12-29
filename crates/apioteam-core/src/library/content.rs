use super::tree::{TreeNode, node};
use super::{locate_existing, table, uuid};
use crate::domain::{
    Collection, CollectionContent, Content, ObjectKind, ObjectMeta, Project, ProjectContent, Request,
    SortMode, content_hash, from_millis, now, to_millis,
};
use crate::{Error, Result, files};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

/// A committed object of any kind.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
#[allow(clippy::large_enum_variant)] // Never kept in large numbers.
pub(crate) enum Object {
    Project(Project),
    Collection(Collection),
    Request(Request),
}

impl Object {
    pub fn from_json(kind: ObjectKind, json: &str) -> Result<Self> {
        Ok(match kind {
            ObjectKind::Project => Self::Project(serde_json::from_str(json)?),
            ObjectKind::Collection => Self::Collection(serde_json::from_str(json)?),
            _ => Self::Request(serde_json::from_str(json)?),
        })
    }

    pub fn kind(&self) -> ObjectKind {
        match self {
            Self::Project(_) => ObjectKind::Project,
            Self::Collection(_) => ObjectKind::Collection,
            Self::Request(_) => ObjectKind::Request,
        }
    }

    pub fn meta(&self) -> &ObjectMeta {
        match self {
            Self::Project(project) => &project.meta,
            Self::Collection(collection) => &collection.meta,
            Self::Request(request) => &request.meta,
        }
    }

    pub fn content(&self) -> Content {
        match self {
            Self::Project(project) => Content::Project(project.content.clone()),
            Self::Collection(collection) => Content::Collection(collection.content.clone()),
            Self::Request(request) => Content::Request(request.content.clone()),
        }
    }

    /// Replaces the content. The sort mode stays, because the tree manages it.
    pub fn set_content(&mut self, content: Content) -> Result<()> {
        match (self, content) {
            (Self::Project(project), Content::Project(mut content)) => {
                content.settings.sort = project.content.settings.sort;
                project.content = content;
            }
            (Self::Collection(collection), Content::Collection(mut content)) => {
                content.settings.sort = collection.content.settings.sort;
                collection.content = content;
            }
            (Self::Request(request), Content::Request(content)) => request.content = content,
            _ => return Err(Error::InvalidPlace),
        }
        Ok(())
    }

    pub fn sort_mode(&mut self) -> Option<&mut SortMode> {
        match self {
            Self::Project(project) => Some(&mut project.content.settings.sort),
            Self::Collection(collection) => Some(&mut collection.content.settings.sort),
            Self::Request(_) => None,
        }
    }

    pub fn meta_mut(&mut self) -> &mut ObjectMeta {
        match self {
            Self::Project(project) => &mut project.meta,
            Self::Collection(collection) => &mut collection.meta,
            Self::Request(request) => &mut request.meta,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Project(project) => &project.name,
            Self::Collection(collection) => &collection.name,
            Self::Request(request) => &request.name,
        }
    }

    pub fn set_name(&mut self, name: String) {
        match self {
            Self::Project(project) => project.name = name,
            Self::Collection(collection) => collection.name = name,
            Self::Request(request) => request.name = name,
        }
    }

    pub fn sort_key(&self) -> &str {
        match self {
            Self::Project(project) => &project.sort_key,
            Self::Collection(collection) => &collection.sort_key,
            Self::Request(request) => &request.sort_key,
        }
    }

    pub fn parent(&self) -> Option<Uuid> {
        match self {
            Self::Project(_) => None,
            Self::Collection(collection) => Some(collection.project_id),
            Self::Request(request) => Some(request.collection_id),
        }
    }

    pub fn set_parent(&mut self, parent: Uuid) {
        match self {
            Self::Project(_) => {}
            Self::Collection(collection) => collection.project_id = parent,
            Self::Request(request) => request.collection_id = parent,
        }
    }

    /// Leaves only ID and name of a container, and marks it.
    pub fn reduce(&mut self) {
        let extra = serde_json::Map::from_iter([(PARTIAL.to_owned(), true.into())]);
        match self {
            Self::Project(project) => {
                project.sort_key.clear();
                project.content = ProjectContent { extra, ..Default::default() };
            }
            Self::Collection(collection) => {
                collection.sort_key.clear();
                collection.content = CollectionContent { extra, ..Default::default() };
            }
            Self::Request(_) => {}
        }
    }

    /// Removes the mark of [`Object::reduce`] and returns whether it was there.
    pub fn take_partial(&mut self) -> bool {
        let extra = match self {
            Self::Project(project) => &mut project.content.extra,
            Self::Collection(collection) => &mut collection.content.extra,
            Self::Request(_) => return false,
        };
        extra.remove(PARTIAL).is_some_and(|value| value == true)
    }
}

/// Field of a container that an export only names.
const PARTIAL: &str = "partial";

/// The stored form of a content, which does not repeat its kind.
pub(crate) fn definition(content: &Content) -> Result<String> {
    Ok(match content {
        Content::Project(content) => serde_json::to_string(content)?,
        Content::Collection(content) => serde_json::to_string(content)?,
        Content::Request(content) => serde_json::to_string(content)?,
    })
}

fn parse_content(kind: ObjectKind, json: &str) -> Result<Content> {
    Ok(match kind {
        ObjectKind::Project => Content::Project(serde_json::from_str(json)?),
        ObjectKind::Collection => Content::Collection(serde_json::from_str(json)?),
        _ => Content::Request(serde_json::from_str(json)?),
    })
}

/// The object as the user sees it: with the draft, if there is one.
pub(crate) fn current(connection: &Connection, id: Uuid) -> Result<Object> {
    let mut object = committed(connection, id)?;
    if let Some((_, content)) = draft(connection, object.kind(), id)? {
        object.set_content(content)?;
    }
    Ok(object)
}

pub fn content(connection: &Connection, id: Uuid) -> Result<Content> {
    Ok(current(connection, id)?.content())
}

pub fn request(connection: &Connection, id: Uuid) -> Result<Request> {
    match current(connection, id)? {
        Object::Request(request) => Ok(request),
        _ => Err(Error::NotFound),
    }
}

/// Stores edits. If they equal the committed content, the draft disappears.
pub fn save_draft(connection: &Connection, id: Uuid, content: impl Into<Content>) -> Result<TreeNode> {
    let mut object = committed(connection, id)?;
    let before = object.content();
    object.set_content(content.into())?;
    let content = object.content();
    if content == before {
        return discard_draft(connection, id);
    }
    // The base stays the same for as long as the draft exists.
    connection.execute(
        "INSERT INTO draft (object_id, kind, base_revision, definition, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (object_id) DO UPDATE SET definition = excluded.definition, updated_at = excluded.updated_at",
        params![
            id.to_string(),
            table(object.kind()),
            object.meta().revision as i64,
            definition(&content)?,
            to_millis(now())
        ],
    )?;
    set_method(connection, id, &content)?;
    node(connection, id)
}

pub fn discard_draft(connection: &Connection, id: Uuid) -> Result<TreeNode> {
    let object = committed(connection, id)?;
    delete_draft(connection, id)?;
    set_method(connection, id, &object.content())?;
    node(connection, id)
}

/// Makes the draft the saved version. Without changes, no revision is created.
pub fn commit(connection: &Connection, client_id: Uuid, id: Uuid) -> Result<TreeNode> {
    let mut object = committed(connection, id)?;
    if let Some((_, content)) = draft(connection, object.kind(), id)? {
        if is_outdated(connection, id)? {
            return Err(Error::DraftOutdated);
        }
        object.set_content(content)?;
        delete_draft(connection, id)?;
    }
    store(connection, client_id, &object)?;
    set_method(connection, id, &object.content())?;
    node(connection, id)
}

/// Whether the saved version was replaced from elsewhere since the draft was begun.
pub(crate) fn is_outdated(connection: &Connection, id: Uuid) -> Result<bool> {
    let sql = "SELECT 1 FROM draft WHERE object_id = ?1 AND base_definition IS NOT NULL";
    Ok(connection.prepare_cached(sql)?.exists([id.to_string()])?)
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
    let files =
        if kind == ObjectKind::Request { files::copy(connection, source, target)? } else { Vec::new() };
    let use_own_files = |table: &str, id: &str| -> Result<()> {
        for (old, new) in &files {
            let sql = format!("UPDATE {table} SET definition = replace(definition, ?1, ?2) WHERE {id} = ?3");
            connection.execute(&sql, params![old, new, ids.1])?;
        }
        Ok(())
    };
    use_own_files(table, "id")?;
    // What was never saved stays new in the copy.
    if committed(connection, source)?.meta().revision > 0 {
        commit(connection, client_id, target)?;
    }
    connection.execute(
        &format!(
            "INSERT INTO draft (object_id, kind, base_revision, definition, updated_at)
             SELECT ?2, kind, (SELECT revision FROM {table} WHERE id = ?2), definition, ?3
             FROM draft WHERE object_id = ?1"
        ),
        params![ids.0, ids.1, to_millis(now())],
    )?;
    use_own_files("draft", "object_id")?;
    set_method(connection, target, &content(connection, target)?)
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
    let mut object = committed(connection, id)?;
    // New requests stay new until the user saves them.
    if kind == ObjectKind::Request && object.meta().revision == 0 {
        return Ok(());
    }
    if let Some(mode) = object.sort_mode() {
        change(mode);
    }
    store(connection, client_id, &object)
}

/// Writes definition and hash, and raises the revision if the content changed.
/// A draft that was based on the previous revision stays valid.
pub(crate) fn store(connection: &Connection, client_id: Uuid, object: &Object) -> Result<()> {
    let table = table(object.kind());
    let id = object.meta().id.to_string();
    let hash = content_hash(object)?;
    let stored: Option<String> =
        connection
            .query_row(&format!("SELECT content_hash FROM {table} WHERE id = ?1"), [&id], |r| r.get(0))?;
    if stored.as_ref() == Some(&hash) {
        return Ok(());
    }
    let previous = object.meta().revision as i64;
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
            definition(&object.content())?,
            hash
        ],
    )?;
    connection.execute(
        "UPDATE draft SET base_revision = ?2 + 1 WHERE object_id = ?1 AND base_revision = ?2",
        params![id, previous],
    )?;
    Ok(())
}

pub(crate) fn committed(connection: &Connection, id: Uuid) -> Result<Object> {
    let kind = locate_existing(connection, id)?.kind;
    let parent_column = match kind {
        ObjectKind::Project => "SELECT NULL",
        ObjectKind::Collection => "SELECT project_id",
        _ => "SELECT collection_id",
    };
    load(connection, parent_column, kind, id, |meta, parent, name, sort_key, content| {
        Ok(match kind {
            ObjectKind::Project => {
                Object::Project(Project { meta, name, sort_key, content: parse(content)? })
            }
            ObjectKind::Collection => {
                let project_id = parent.ok_or(Error::NotFound)?;
                Object::Collection(Collection { meta, project_id, name, sort_key, content: parse(content)? })
            }
            _ => {
                let collection_id = parent.ok_or(Error::NotFound)?;
                Object::Request(Request { meta, collection_id, name, sort_key, content: parse(content)? })
            }
        })
    })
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

pub(crate) fn draft(connection: &Connection, kind: ObjectKind, id: Uuid) -> Result<Option<(u64, Content)>> {
    let row: Option<(i64, String)> = connection
        .prepare_cached("SELECT base_revision, definition FROM draft WHERE object_id = ?1")?
        .query_row([id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    row.map(|(base, json)| Ok((base.unsigned_abs(), parse_content(kind, &json)?))).transpose()
}

fn delete_draft(connection: &Connection, id: Uuid) -> Result<()> {
    connection.execute("DELETE FROM draft WHERE object_id = ?1", [id.to_string()])?;
    Ok(())
}

/// The tree shows the method the user is working with.
pub(crate) fn set_method(connection: &Connection, id: Uuid, content: &Content) -> Result<()> {
    if let Content::Request(request) = content {
        connection.execute(
            "UPDATE request SET method = ?2 WHERE id = ?1",
            params![id.to_string(), request.method],
        )?;
    }
    Ok(())
}
