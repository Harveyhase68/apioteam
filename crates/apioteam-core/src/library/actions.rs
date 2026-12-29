use super::content::{Object, commit, save_draft};
use super::content::{commit_structure, copy_content};
use super::order;
use super::tree::{TreeNode, node, sort_name};
use super::{Location, child_kind, locate, locate_existing, parent_column, table, uuid};
use crate::domain::{ObjectKind, SortMode, now, to_millis};
use crate::{Error, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

/// A change to the structure of the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export, export_to = "library.ts")]
pub enum Action {
    Create {
        kind: ObjectKind,
        parent: Option<Uuid>,
        name: String,
    },
    Rename {
        id: Uuid,
        name: String,
    },
    Move {
        id: Uuid,
        parent: Uuid,
        position: Position,
    },
    /// Undoes a move exactly, including the sort mode it replaced.
    MoveBack {
        id: Uuid,
        parent: Uuid,
        sort_key: String,
        sort: SortMode,
        sort_of: Uuid,
    },
    SetSort {
        id: Uuid,
        sort: SortMode,
    },
    /// Copies an object with everything in it, including drafts, next to the original.
    Copy {
        id: Uuid,
    },
    Delete {
        id: Uuid,
    },
    /// Takes an object, and everything deleted together with it, out of the trash.
    Restore {
        id: Uuid,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export, export_to = "library.ts")]
pub enum Position {
    /// Wherever the current sort mode puts it.
    Sorted,
    /// A chosen place; switches the container to manual order.
    Before {
        id: Uuid,
    },
    Last,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "library.ts")]
pub struct Applied {
    /// The object the action was about.
    pub id: Uuid,
    /// New or changed rows of the tree.
    pub updated: Vec<TreeNode>,
    pub removed: Vec<Uuid>,
    /// Applying this reverses the action.
    pub undo: Action,
}

pub fn apply(connection: &Connection, client_id: Uuid, action: Action) -> Result<Applied> {
    let context = Context { connection, client_id };
    match action {
        Action::Create { kind, parent, name } => context.create(kind, parent, &name),
        Action::Rename { id, name } => context.rename(id, &name),
        Action::Move { id, parent, position } => context.move_to(id, parent, &position),
        Action::MoveBack { id, parent, sort_key, sort, sort_of } => {
            context.move_back(id, parent, &sort_key, sort, sort_of)
        }
        Action::SetSort { id, sort } => context.set_sort(id, sort),
        Action::Copy { id } => context.copy(id),
        Action::Delete { id } => context.delete(id),
        Action::Restore { id } => context.restore(id),
    }
}

/// Puts a copy of an object, without what is inside of it, into the trash.
pub(crate) fn keep_in_trash(connection: &Connection, client_id: Uuid, id: Uuid) -> Result<()> {
    let context = Context { connection, client_id };
    let Location { kind, parent, name, sort_key, .. } = locate_existing(connection, id)?;
    let copy = context.create(kind, parent, &name)?.id;
    copy_content(connection, client_id, kind, id, copy, &sort_key)?;
    context.throw_away(copy, id)
}

/// The same for a version of an existing object that is not in the database.
pub(crate) fn keep_version_in_trash(
    connection: &Connection,
    client_id: Uuid,
    version: &Object,
) -> Result<()> {
    let context = Context { connection, client_id };
    let id = version.meta().id;
    let Location { kind, parent, .. } = locate_existing(connection, id)?;
    let copy = context.create(kind, parent, version.name())?.id;
    save_draft(connection, copy, version.content())?;
    commit(connection, client_id, copy)?;
    context.throw_away(copy, id)
}

/// Puts a copy with new UUIDs in the place of an object whose own UUIDs cannot be used any more.
pub(crate) fn replace_with_copy(connection: &Connection, client_id: Uuid, id: Uuid) -> Result<Applied> {
    let context = Context { connection, client_id };
    let Location { parent, sort_key, .. } = locate_existing(connection, id)?;
    context.replace_with_copy(id, parent, &sort_key)
}

struct Context<'a> {
    connection: &'a Connection,
    client_id: Uuid,
}

impl Context<'_> {
    fn throw_away(&self, copy: Uuid, original: Uuid) -> Result<()> {
        // When a project is restored, it is where the original is.
        self.connection.execute(
            "UPDATE project SET repository_id = (SELECT repository_id FROM project WHERE id = ?2) WHERE id = ?1",
            [copy.to_string(), original.to_string()],
        )?;
        self.delete(copy).map(|_| ())
    }

    fn create(&self, kind: ObjectKind, parent: Option<Uuid>, name: &str) -> Result<Applied> {
        let name = valid_name(name)?;
        self.check_parent(kind, parent)?;
        let sort_key = match parent {
            Some(parent) => self.key_for_new_child(parent)?,
            None => String::new(),
        };
        let id = Uuid::now_v7();
        let now = to_millis(now());
        let sql = match kind {
            ObjectKind::Project => {
                "INSERT INTO project (id, created_at, updated_at, updated_by, name, sort_key)
                 VALUES (?1, ?2, ?2, ?3, ?4, ?5)"
            }
            ObjectKind::Collection => {
                "INSERT INTO collection (id, created_at, updated_at, updated_by, name, sort_key, project_id)
                 VALUES (?1, ?2, ?2, ?3, ?4, ?5, ?6)"
            }
            ObjectKind::Request => {
                "INSERT INTO request (id, created_at, updated_at, updated_by, name, sort_key, collection_id)
                 VALUES (?1, ?2, ?2, ?3, ?4, ?5, ?6)"
            }
            ObjectKind::Response => return Err(Error::InvalidPlace),
        };
        let (id_text, client) = (id.to_string(), self.client_id.to_string());
        match parent {
            Some(parent) => self
                .connection
                .execute(sql, params![id_text, now, client, name, sort_key, parent.to_string()])?,
            None => self.connection.execute(sql, params![id_text, now, client, name, sort_key])?,
        };
        self.commit(kind, id)?;
        self.applied(id, &[id], Action::Delete { id })
    }

    fn rename(&self, id: Uuid, name: &str) -> Result<Applied> {
        let name = valid_name(name)?;
        let old = locate_existing(self.connection, id)?;
        self.connection.execute(
            &format!("UPDATE {} SET name = ?2 WHERE id = ?1", table(old.kind)),
            params![id.to_string(), name],
        )?;
        self.commit(old.kind, id)?;
        self.applied(id, &[id], Action::Rename { id, name: old.name })
    }

    fn move_to(&self, id: Uuid, parent: Uuid, position: &Position) -> Result<Applied> {
        let old = locate_existing(self.connection, id)?;
        self.check_parent(old.kind, Some(parent))?;
        let old_parent = old.parent.ok_or(Error::InvalidPlace)?;
        let sort = self.sort_mode(parent)?;
        let mut changed = vec![id];

        let sort_key = if *position == Position::Sorted {
            self.key_for_new_child(parent)?
        } else {
            changed.extend(self.make_manual(parent, sort, Some(id))?);
            let siblings = self.children(parent, SortMode::Manual, Some(id))?;
            let at = match position {
                Position::Before { id } => {
                    siblings.iter().position(|(other, _)| other == id).ok_or(Error::InvalidPlace)?
                }
                _ => siblings.len(),
            };
            let low = at.checked_sub(1).map(|index| siblings[index].1.as_str());
            order::between(low, siblings.get(at).map(|(_, key)| key.as_str()))
        };
        if self.changes_repository(old_parent, parent)? {
            // A UUID belongs to one repository, where it counts as deleted from now on.
            let mut applied = self.replace_with_copy(id, Some(parent), &sort_key)?;
            for other in changed.into_iter().filter(|other| *other != id) {
                applied.updated.push(node(self.connection, other)?);
            }
            applied.undo = Action::Move { id: applied.id, parent: old_parent, position: Position::Sorted };
            return Ok(applied);
        }
        self.place(&old, id, parent, &sort_key)?;
        let undo = Action::MoveBack { id, parent: old_parent, sort_key: old.sort_key, sort, sort_of: parent };
        self.applied(id, &changed, undo)
    }

    fn move_back(
        &self,
        id: Uuid,
        parent: Uuid,
        sort_key: &str,
        sort: SortMode,
        sort_of: Uuid,
    ) -> Result<Applied> {
        let old = locate_existing(self.connection, id)?;
        self.check_parent(old.kind, Some(parent))?;
        let old_parent = old.parent.ok_or(Error::InvalidPlace)?;
        let container = locate_existing(self.connection, sort_of)?;
        let old_sort = self.sort_mode(sort_of)?;
        self.place(&old, id, parent, sort_key)?;
        commit_structure(self.connection, self.client_id, container.kind, sort_of, |mode| *mode = sort)?;
        let undo =
            Action::MoveBack { id, parent: old_parent, sort_key: old.sort_key, sort: old_sort, sort_of };
        self.applied(id, &[id, sort_of], undo)
    }

    fn set_sort(&self, id: Uuid, sort: SortMode) -> Result<Applied> {
        let container = locate_existing(self.connection, id)?;
        if child_kind(container.kind).is_none() {
            return Err(Error::InvalidPlace);
        }
        let old = self.sort_mode(id)?;
        let mut changed = vec![id];
        if sort == SortMode::Manual {
            // Start with the order that is visible now.
            changed.extend(self.make_manual(id, old, None)?);
        } else {
            commit_structure(self.connection, self.client_id, container.kind, id, |mode| *mode = sort)?;
        }
        self.applied(id, &changed, Action::SetSort { id, sort: old })
    }

    fn copy(&self, id: Uuid) -> Result<Applied> {
        let source = locate_existing(self.connection, id)?;
        let name = self.name_for_copy(&source)?;
        let mut changed = Vec::new();
        let mut sort_key = String::new();
        if let Some(parent) = source.parent
            && self.sort_mode(parent)? == SortMode::Manual
        {
            changed.extend(self.make_manual(parent, SortMode::Manual, None)?);
            let siblings = self.children(parent, SortMode::Manual, None)?;
            let at = siblings.iter().position(|(other, _)| *other == id).ok_or(Error::NotFound)?;
            let next = siblings.get(at + 1).map(|(_, key)| key.as_str());
            sort_key = order::between(Some(&siblings[at].1), next);
        }
        let copy = self.copy_tree(source.kind, id, source.parent, &name, &sort_key, false, &mut changed)?;
        self.applied(copy, &changed, Action::Delete { id: copy })
    }

    fn replace_with_copy(&self, id: Uuid, parent: Option<Uuid>, sort_key: &str) -> Result<Applied> {
        let Location { kind, name, .. } = locate_existing(self.connection, id)?;
        let mut changed = Vec::new();
        let copy = self.copy_tree(kind, id, parent, &name, sort_key, true, &mut changed)?;
        let removed = self.delete(id)?.removed;
        self.remove_rows(&removed)?;
        let applied = self.applied(copy, &changed, Action::Delete { id: copy })?;
        Ok(Applied { removed, ..applied })
    }

    /// For objects that a copy has replaced. Their UUIDs stay reserved.
    fn remove_rows(&self, ids: &[Uuid]) -> Result<()> {
        for id in ids.iter().map(Uuid::to_string) {
            self.connection.execute("DELETE FROM draft WHERE object_id = ?1", [&id])?;
            for kind in [ObjectKind::Request, ObjectKind::Collection, ObjectKind::Project] {
                self.connection.execute(&format!("DELETE FROM {} WHERE id = ?1", table(kind)), [&id])?;
            }
        }
        Ok(())
    }

    fn changes_repository(&self, from: Uuid, to: Uuid) -> Result<bool> {
        let project = |id: Uuid| self.project_of(id, &locate(self.connection, id)?);
        let sql = "SELECT 1 FROM project a, project b WHERE a.id = ?1 AND b.id = ?2
                   AND (a.repository_id IS NOT NULL AND a.repository_id IS NOT b.repository_id
                        OR EXISTS (SELECT 1 FROM excluded_project WHERE project_id = a.id) AND a.id <> b.id)";
        let ids = [project(from)?.to_string(), project(to)?.to_string()];
        Ok(self.connection.prepare_cached(sql)?.exists(ids)?)
    }

    /// With `replaces`, the copy also takes over the responses, and what was
    /// deleted from the original before.
    #[allow(clippy::too_many_arguments)]
    fn copy_tree(
        &self,
        kind: ObjectKind,
        source: Uuid,
        parent: Option<Uuid>,
        name: &str,
        sort_key: &str,
        replaces: bool,
        changed: &mut Vec<Uuid>,
    ) -> Result<Uuid> {
        let id = self.create(kind, parent, name)?.id;
        copy_content(self.connection, self.client_id, kind, source, id, sort_key)?;
        changed.push(id);
        if let Some(child_kind) = child_kind(kind) {
            // Oldest first: the new IDs then keep the order of the originals.
            for (child, key) in self.children(source, SortMode::Newest, None)?.into_iter().rev() {
                let name = locate_existing(self.connection, child)?.name;
                self.copy_tree(child_kind, child, Some(id), &name, &key, replaces, changed)?;
            }
        }
        if replaces {
            let sql = match child_kind(kind) {
                Some(child) => format!(
                    "UPDATE {0} SET {1} = ?2 WHERE {1} = ?1 AND deleted = 1",
                    table(child),
                    parent_column(child)
                ),
                None => "UPDATE response SET request_id = ?2 WHERE request_id = ?1".into(),
            };
            self.connection.execute(&sql, [source.to_string(), id.to_string()])?;
            if kind == ObjectKind::Project {
                self.connection.execute(
                    "UPDATE project SET (repository_id, sync_responses) =
                         (SELECT repository_id, sync_responses FROM project WHERE id = ?1) WHERE id = ?2",
                    [source.to_string(), id.to_string()],
                )?;
            }
        }
        Ok(id)
    }

    /// "Name - copy", then "Name - copy 2" and so on. A copy of a copy continues the numbers.
    fn name_for_copy(&self, source: &Location) -> Result<String> {
        const SUFFIX: &str = " - copy";
        let base = match source.name.rsplit_once(SUFFIX) {
            Some((base, number)) if number.trim().chars().all(|c| c.is_ascii_digit()) => base,
            _ => &source.name,
        };
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT name FROM {} WHERE {} IS ?1 AND deleted = 0",
            table(source.kind),
            parent_column(source.kind)
        ))?;
        let parent = source.parent.map(|parent| parent.to_string());
        let taken = statement.query_map([parent], |row| row.get(0))?;
        let taken = taken.collect::<rusqlite::Result<std::collections::HashSet<String>>>()?;
        let mut name = format!("{base}{SUFFIX}");
        let mut number = 2;
        while taken.contains(&name) {
            name = format!("{base}{SUFFIX} {number}");
            number += 1;
        }
        Ok(name)
    }

    fn delete(&self, id: Uuid) -> Result<Applied> {
        let root = locate_existing(self.connection, id)?;
        let project = self.project_of(id, &root)?;
        // Everything deleted together has the same, unique time.
        let last: Option<i64> =
            self.connection.query_row("SELECT max(deleted_at) FROM tombstone", [], |row| row.get(0))?;
        let deleted_at = to_millis(now()).max(last.unwrap_or(0) + 1);

        let mut removed = Vec::new();
        let mut level = vec![id];
        let mut kind = Some(root.kind);
        while let Some(current) = kind {
            let mut next = Vec::new();
            for id in level {
                if let Some(child) = child_kind(current) {
                    next.extend(self.child_ids(child, id)?);
                }
                self.connection
                    .prepare_cached(&format!(
                    "INSERT INTO tombstone (object_id, kind, project_id, revision, deleted_at, deleted_by)
                     SELECT id, '{0}', ?2, revision + 1, ?3, ?4 FROM {0} WHERE id = ?1",
                    table(current)
                ))?
                    .execute(params![
                        id.to_string(),
                        project.to_string(),
                        deleted_at,
                        self.client_id.to_string()
                    ])?;
                self.connection
                    .prepare_cached(&format!("UPDATE {} SET deleted = 1 WHERE id = ?1", table(current)))?
                    .execute([id.to_string()])?;
                removed.push(id);
            }
            level = next;
            kind = child_kind(current);
        }
        Ok(Applied { id, updated: Vec::new(), removed, undo: Action::Restore { id } })
    }

    fn restore(&self, id: Uuid) -> Result<Applied> {
        let root = locate(self.connection, id)?;
        if !root.deleted {
            return Err(Error::NotFound);
        }
        if let Some(parent) = root.parent {
            let parent = locate(self.connection, parent)?;
            if parent.deleted {
                return Err(Error::ParentDeleted(parent.name));
            }
        }
        let (deleted_at, synchronized): (i64, bool) = self.connection.query_row(
            "SELECT deleted_at, global_revision IS NOT NULL FROM tombstone WHERE object_id = ?1",
            [id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        self.connection.execute(
            &format!("UPDATE {} SET deleted = 0 WHERE id = ?1", table(root.kind)),
            [id.to_string()],
        )?;
        let mut restored = vec![id];
        let mut kinds = vec![(root.kind, 1)];
        while let Some(kind) = child_kind(kinds[kinds.len() - 1].0) {
            // The time identifies what was deleted together with its container.
            let mut statement = self.connection.prepare_cached(&format!(
                "UPDATE {} SET deleted = 0 WHERE {} IN (SELECT value FROM json_each(?2))
                 AND id IN (SELECT object_id FROM tombstone WHERE deleted_at = ?1) RETURNING id",
                table(kind),
                parent_column(kind)
            ))?;
            let parents = serde_json::to_string(&restored[restored.len() - kinds[kinds.len() - 1].1..])?;
            let ids = statement.query_map(params![deleted_at, parents], |row| uuid(row, 0))?;
            let ids = ids.collect::<rusqlite::Result<Vec<_>>>()?;
            kinds.push((kind, ids.len()));
            restored.extend(ids);
        }
        if synchronized {
            // Everyone else has deleted these UUIDs for good.
            let mut changed = Vec::new();
            let (kind, name, key) = (root.kind, &root.name, &root.sort_key);
            let copy = self.copy_tree(kind, id, root.parent, name, key, true, &mut changed)?;
            self.remove_rows(&restored)?;
            return self.applied(copy, &changed, Action::Delete { id: copy });
        }
        for id in &restored {
            self.connection.execute("DELETE FROM tombstone WHERE object_id = ?1", [id.to_string()])?;
            // Its container can be a different one by now.
            self.commit(locate(self.connection, *id)?.kind, *id)?;
        }
        self.applied(id, &restored, Action::Delete { id })
    }

    fn applied(&self, id: Uuid, changed: &[Uuid], undo: Action) -> Result<Applied> {
        let updated = changed.iter().map(|id| node(self.connection, *id)).collect::<Result<_>>()?;
        Ok(Applied { id, updated, removed: Vec::new(), undo })
    }

    fn commit(&self, kind: ObjectKind, id: Uuid) -> Result<()> {
        commit_structure(self.connection, self.client_id, kind, id, |_| {})
    }

    fn check_parent(&self, kind: ObjectKind, parent: Option<Uuid>) -> Result<()> {
        let parent_kind = match parent {
            Some(parent) => Some(locate_existing(self.connection, parent)?.kind),
            None => None,
        };
        let valid = match parent_kind {
            None => kind == ObjectKind::Project,
            Some(parent) => child_kind(parent) == Some(kind),
        };
        if valid { Ok(()) } else { Err(Error::InvalidPlace) }
    }

    fn place(&self, old: &Location, id: Uuid, parent: Uuid, sort_key: &str) -> Result<()> {
        self.connection.execute(
            &format!(
                "UPDATE {} SET {} = ?2, sort_key = ?3 WHERE id = ?1",
                table(old.kind),
                parent_column(old.kind)
            ),
            params![id.to_string(), parent.to_string(), sort_key],
        )?;
        self.commit(old.kind, id)
    }

    fn sort_mode(&self, container: Uuid) -> Result<SortMode> {
        Ok(node(self.connection, container)?.sort.unwrap_or_default())
    }

    /// New children appear at the top, like in the default order.
    fn key_for_new_child(&self, parent: Uuid) -> Result<String> {
        if self.sort_mode(parent)? != SortMode::Manual {
            return Ok(String::new());
        }
        let children = self.children(parent, SortMode::Manual, None)?;
        // An empty key also sorts first; `make_manual` repairs it when needed.
        let first = children.first().map(|(_, key)| key.as_str()).filter(|key| order::is_valid([*key]));
        Ok(if children.is_empty() || first.is_some() { order::between(None, first) } else { String::new() })
    }

    /// Switches a container to manual order without changing what is visible.
    /// Returns everything that changed.
    fn make_manual(&self, container: Uuid, sort: SortMode, except: Option<Uuid>) -> Result<Vec<Uuid>> {
        let mut changed = Vec::new();
        let kind = locate_existing(self.connection, container)?.kind;
        let child = child_kind(kind).ok_or(Error::InvalidPlace)?;
        let children = self.children(container, sort, except)?;
        if sort != SortMode::Manual || !order::is_valid(children.iter().map(|(_, key)| key.as_str())) {
            for ((id, old_key), key) in children.iter().zip(order::spread(children.len())) {
                if *old_key != key {
                    self.connection
                        .prepare_cached(&format!("UPDATE {} SET sort_key = ?2 WHERE id = ?1", table(child)))?
                        .execute(params![id.to_string(), key])?;
                    self.commit(child, *id)?;
                    changed.push(*id);
                }
            }
        }
        if sort != SortMode::Manual {
            commit_structure(self.connection, self.client_id, kind, container, |mode| {
                *mode = SortMode::Manual;
            })?;
            changed.push(container);
        }
        Ok(changed)
    }

    /// IDs and keys of the children in display order.
    fn children(&self, parent: Uuid, sort: SortMode, except: Option<Uuid>) -> Result<Vec<(Uuid, String)>> {
        let kind = child_kind(locate_existing(self.connection, parent)?.kind).ok_or(Error::InvalidPlace)?;
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT id, sort_key, name, created_at FROM {} WHERE {} = ?1 AND deleted = 0",
            table(kind),
            parent_column(kind)
        ))?;
        let mut rows = statement
            .query_map([parent.to_string()], |row| {
                let name: String = row.get(2)?;
                Ok((uuid(row, 0)?, row.get::<_, String>(1)?, name, row.get::<_, i64>(3)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.retain(|(id, ..)| Some(*id) != except);
        // The interface sorts the same way, see `compareNodes`.
        match sort {
            SortMode::Newest => rows.sort_by_key(|(id, _, _, created)| std::cmp::Reverse((*created, *id))),
            SortMode::Name => rows.sort_by_cached_key(|(id, _, name, _)| (sort_name(name), *id)),
            SortMode::Manual => rows.sort_by(|a, b| (&a.1, a.0).cmp(&(&b.1, b.0))),
        }
        Ok(rows.into_iter().map(|(id, key, ..)| (id, key)).collect())
    }

    fn child_ids(&self, kind: ObjectKind, parent: Uuid) -> Result<Vec<Uuid>> {
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT id FROM {} WHERE {} = ?1 AND deleted = 0",
            table(kind),
            parent_column(kind)
        ))?;
        Ok(statement.query_map([parent.to_string()], |row| uuid(row, 0))?.collect::<rusqlite::Result<_>>()?)
    }

    fn project_of(&self, id: Uuid, location: &Location) -> Result<Uuid> {
        match (location.kind, location.parent) {
            (ObjectKind::Request, Some(collection)) => {
                locate(self.connection, collection)?.parent.ok_or(Error::NotFound)
            }
            (_, Some(project)) => Ok(project),
            (_, None) => Ok(id),
        }
    }
}

fn valid_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() { Err(Error::NameMissing) } else { Ok(name) }
}
