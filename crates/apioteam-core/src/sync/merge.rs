//! Compares base, local and remote, applies remote changes and records conflicts.
//! Everything here runs in one transaction.

use super::provider::{Guarantees, RepoPath};
use super::remote::Remote;
use super::state::{
    self, Base, PushedItem, State, add_tombstone, parse_id, parse_kind, remove_base, set_base,
};
use crate::domain::{ObjectKind, Response, Tombstone, content_hash, now, to_millis};
use crate::library::{self, Object};
use crate::repository::export;
use crate::repository::kind_name;
use crate::{Result, responses};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

/// How long another client that was already writing could still replace a push.
const UNSETTLED_MILLIS: i64 = 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side<'a> {
    Missing,
    Live(&'a str),
    Dead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    BothModified,
    DeletedRemotely,
    DeletedLocally,
    MissingRemotely,
}

impl Reason {
    pub fn name(self) -> &'static str {
        match self {
            Self::BothModified => "both_modified",
            Self::DeletedRemotely => "deleted_remotely",
            Self::DeletedLocally => "deleted_locally",
            Self::MissingRemotely => "missing_remotely",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Both sides are the same; only the base is updated.
    Settle,
    Push,
    PushDeletion,
    Apply,
    DeleteLocally,
    Conflict(Reason),
}

/// The decision table of `docs/architecture/05-synchronization.md`.
pub fn decide(base: Option<&str>, local: Side<'_>, remote: Side<'_>) -> Step {
    use Side::{Dead, Live, Missing};
    match (local, remote) {
        (Live(l), Live(r)) if l == r => Step::Settle,
        (Live(_), Live(r)) if base == Some(r) => Step::Push,
        (Live(l), Live(_)) if base == Some(l) => Step::Apply,
        (Live(_), Live(_)) => Step::Conflict(Reason::BothModified),
        (Live(l), Dead) if base == Some(l) => Step::DeleteLocally,
        (Live(_), Dead) => Step::Conflict(Reason::DeletedRemotely),
        (Live(_), Missing) if base.is_none() => Step::Push,
        (Live(_), Missing) => Step::Conflict(Reason::MissingRemotely),
        (Dead, Live(r)) if base == Some(r) => Step::PushDeletion,
        (Dead, Live(_)) => Step::Conflict(Reason::DeletedLocally),
        (Dead, Missing) if base.is_some() => Step::PushDeletion,
        (Missing, Live(_)) => Step::Apply,
        (Missing | Dead, Dead) => Step::Settle,
        (Missing | Dead, Missing) => Step::Nothing,
    }
}

struct Local {
    kind: ObjectKind,
    parent: Option<Uuid>,
    /// `None` if it was never saved.
    hash: Option<String>,
    revision: u64,
    draft: bool,
    in_scope: bool,
}

/// An item that was changed remotely inside of something that was deleted here.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Inside {
    pub kind: ObjectKind,
    pub project: Uuid,
    pub revision: u64,
    pub hash: String,
}

#[derive(Debug, Default)]
pub struct Merged {
    pub received: usize,
    pub deleted: usize,
    pub conflicts: usize,
    pub notes: Vec<String>,
    pub push: Vec<PushedItem>,
    pub push_deleted: Vec<Tombstone>,
    /// Files whose content is somewhere else as well.
    pub obsolete: Vec<RepoPath>,
    /// Every tombstone the remote has after the push, for the index files.
    pub tombstones: Vec<Tombstone>,
}

pub struct Situation<'a> {
    pub repository: Uuid,
    pub client: Uuid,
    pub guarantees: Guarantees,
    pub remote: &'a Remote,
    /// See [`Remote::published`]; only if it was needed.
    pub published: Option<&'a HashMap<Uuid, Option<String>>>,
}

/// Pushes that others could still have replaced without knowing.
pub fn unsettled(state: &State, remote: &Remote) -> bool {
    let recent = to_millis(now()) - UNSETTLED_MILLIS;
    state.bases.iter().any(|(id, base)| {
        base.pushed.as_ref().is_some_and(|pushed| pushed.at > recent)
            && remote_hash(remote, *id) != Some(&base.hash)
    })
}

fn remote_hash(remote: &Remote, id: Uuid) -> Option<&String> {
    remote.live.get(&id).or_else(|| remote.responses.get(&id)).map(|item| &item.hash)
}

/// Objects that vanished without a trace. The caller looks again before it believes this.
pub fn missing(state: &State, remote: &Remote) -> Vec<Uuid> {
    let known = |id: &Uuid| {
        remote.live.contains_key(id)
            || remote.dead.contains_key(id)
            || remote.unreadable.contains(id)
            || state.dead.contains_key(id)
    };
    let objects = state.bases.iter().filter(|(_, base)| base.kind != ObjectKind::Response);
    objects.map(|(id, _)| *id).filter(|id| !known(id)).collect()
}

pub fn merge(connection: &Connection, situation: &Situation<'_>) -> Result<Merged> {
    let Situation { repository, remote, .. } = *situation;
    let mut state = state::load(connection, repository)?;
    let mut merged = Merged { notes: remote.notes.clone(), ..Default::default() };
    restore_lost_bases(connection, situation, &mut state)?;

    // A project that is here already, for example from an export, joins in.
    let projects = remote.live.iter().filter(|(_, item)| item.kind == ObjectKind::Project);
    for (id, _) in projects {
        connection.execute(
            "UPDATE project SET repository_id = ?2 WHERE id = ?1 AND repository_id IS NULL AND deleted = 0",
            params![id.to_string(), repository.to_string()],
        )?;
    }
    let locals = load_locals(connection, repository)?;

    let mut steps = plan(&state, &locals, remote, &mut merged.notes);
    let conflicts = resolve_containers(&mut steps, &locals, remote);
    execute(connection, situation, &state, &locals, &mut steps, &mut merged)?;
    record_conflicts(connection, repository, &state, remote, &steps, &conflicts)?;
    merged.conflicts = steps.values().filter(|step| matches!(step, Step::Conflict(_))).count();
    prepare_push(connection, &locals, remote, &steps, &mut merged)?;
    merge_responses(connection, situation, &state, &mut merged)?;
    keep_copies(connection, situation, &state, &locals, &mut merged)?;

    let gone: Vec<Uuid> =
        remote.dead.keys().copied().chain(merged.push_deleted.iter().map(|dead| dead.id)).collect();
    for id in gone {
        merged.tombstones.extend(state::tombstone(connection, id)?);
    }
    remember(connection, situation, &state, &merged)?;
    Ok(merged)
}

/// Uses the version before for each push that got lost, see "Lost pushes".
fn restore_lost_bases(connection: &Connection, situation: &Situation<'_>, state: &mut State) -> Result<()> {
    let Situation { repository, remote, guarantees, .. } = *situation;
    let Some(manifest) = &remote.manifest else { return Ok(()) };
    let in_history = |commit: Uuid| manifest.commit_id == commit || manifest.recent_commits.contains(&commit);
    let continuous = state.commit.is_none_or(in_history);
    let recent = to_millis(now()) - UNSETTLED_MILLIS;
    let mut changed = Vec::new();
    for (id, base) in &mut state.bases {
        let Some(pushed) = &base.pushed else { continue };
        let known = in_history(pushed.commit);
        let actual = remote_hash(remote, *id);
        let is_dead = remote.dead.contains_key(id);
        let mixed = !guarantees.atomic
            && pushed.at > recent
            && (actual.is_some() || is_dead)
            && situation.published.is_some_and(|index| index.get(id).and_then(Option::as_ref) != actual);
        if actual != Some(&base.hash) && (mixed || !continuous && !known) {
            changed.push(*id);
            match pushed.previous.clone() {
                Some((hash, json)) => {
                    *base = Base { hash, json, pushed: None, ..base.clone() };
                    set_base(connection, repository, *id, base)?;
                }
                None => remove_base(connection, repository, *id)?,
            }
        } else if continuous && !known {
            // So long ago that the list has forgotten it.
            base.pushed = None;
            set_base(connection, repository, *id, base)?;
        }
    }
    for id in changed {
        if state.bases.get(&id).is_some_and(|base| base.pushed.is_some()) {
            state.bases.remove(&id);
        }
    }
    Ok(())
}

/// A program that copies files between computers keeps both versions if they
/// were written at the same time. The one it put aside goes to the trash.
fn keep_copies(
    connection: &Connection,
    situation: &Situation<'_>,
    state: &State,
    locals: &BTreeMap<Uuid, Local>,
    merged: &mut Merged,
) -> Result<()> {
    let Situation { client, remote, .. } = *situation;
    let mut kept = 0;
    for (id, copy) in &remote.copies {
        let path = &copy.paths[0];
        let known = [
            locals.get(id).and_then(|local| local.hash.as_ref()),
            state.bases.get(id).map(|base| &base.hash),
            remote_hash(remote, *id),
            state.files.get(path.as_str()).and_then(|(_, hash)| hash.as_ref()),
        ];
        let is_response = copy.kind == ObjectKind::Response;
        if !known.contains(&Some(&copy.hash)) && !is_response && !remote.dead.contains_key(id) {
            if !matches!(library::node(connection, *id), Ok(node) if node.kind == copy.kind) {
                // The object itself is not here yet.
                continue;
            }
            library::keep_version_in_trash(connection, client, &Object::from_json(copy.kind, &copy.json)?)?;
            kept += 1;
        }
        merged.obsolete.push(path.clone());
    }
    if kept > 0 {
        let text = if kept == 1 { "A replaced version is" } else { "Replaced versions are" };
        merged.notes.push(format!("Two computers wrote at the same time. {text} in the trash."));
    }
    Ok(())
}

fn load_locals(connection: &Connection, repository: Uuid) -> Result<BTreeMap<Uuid, Local>> {
    let mut statement = connection.prepare_cached(
        "WITH node AS (
             SELECT id, 'project' AS kind, NULL AS parent, content_hash, revision, repository_id
             FROM project WHERE deleted = 0
             UNION ALL
             SELECT c.id, 'collection', c.project_id, c.content_hash, c.revision, p.repository_id
             FROM collection c JOIN project p ON p.id = c.project_id WHERE c.deleted = 0
             UNION ALL
             SELECT r.id, 'request', r.collection_id, r.content_hash, r.revision, p.repository_id
             FROM request r JOIN collection c ON c.id = r.collection_id JOIN project p ON p.id = c.project_id
             WHERE r.deleted = 0)
         SELECT id, kind, parent, content_hash, revision, repository_id IS ?1,
                EXISTS (SELECT 1 FROM draft WHERE object_id = node.id) FROM node",
    )?;
    let rows = statement.query_map([repository.to_string()], |row| {
        let revision = row.get::<_, i64>(4)?.unsigned_abs();
        let parent: Option<String> = row.get(2)?;
        let hash: Option<String> = row.get(3)?;
        let local = Local {
            kind: parse_kind(row.get_ref(1)?.as_str()?),
            parent: parent.and_then(|parent| Uuid::parse_str(&parent).ok()),
            hash: hash.filter(|_| revision > 0),
            revision,
            draft: row.get(6)?,
            in_scope: row.get(5)?,
        };
        Ok((parse_id(row, 0)?, local))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn plan(
    state: &State,
    locals: &BTreeMap<Uuid, Local>,
    remote: &Remote,
    notes: &mut Vec<String>,
) -> BTreeMap<Uuid, Step> {
    let mut ids: BTreeSet<Uuid> = remote.live.keys().copied().collect();
    ids.extend(locals.iter().filter(|(_, local)| local.in_scope).map(|(id, _)| *id));
    ids.extend(state.bases.iter().filter(|(_, b)| b.kind != ObjectKind::Response).map(|(id, _)| *id));
    ids.extend(remote.dead.keys());
    let mut steps = BTreeMap::new();
    for id in ids {
        if remote.unreadable.contains(&id) {
            continue;
        }
        let local = match locals.get(&id) {
            Some(local) if !local.in_scope => {
                if let Some(item) = remote.live.get(&id) {
                    let name = Object::from_json(item.kind, &item.json).map(|o| o.name().to_owned());
                    let name = name.unwrap_or_default();
                    notes.push(format!("“{name}” was skipped, because it is in another project here."));
                }
                continue;
            }
            Some(local) => match &local.hash {
                Some(hash) => Side::Live(hash),
                None => continue,
            },
            None if state.dead.contains_key(&id) => Side::Dead,
            None => Side::Missing,
        };
        let there = match remote.live.get(&id) {
            Some(item) if locals.get(&id).is_some_and(|local| local.kind != item.kind) => {
                notes.push(format!("{} was skipped, because its UUID is used twice.", item.paths[0]));
                continue;
            }
            Some(item) => Side::Live(&item.hash),
            None if remote.dead.contains_key(&id) => Side::Dead,
            None => Side::Missing,
        };
        let accepted = state.dead.get(&id).and_then(Option::as_deref);
        let base = match there {
            Side::Live(hash) if local == Side::Dead && accepted == Some(hash) => accepted,
            _ => state.bases.get(&id).map(|base| base.hash.as_str()),
        };
        let mut step = decide(base, local, there);
        // An unsaved edit is work as well.
        if step == Step::DeleteLocally && locals.get(&id).is_some_and(|local| local.draft) {
            step = Step::Conflict(Reason::DeletedRemotely);
        }
        steps.insert(id, step);
    }
    steps
}

type ContainerConflicts = BTreeMap<Uuid, BTreeMap<Uuid, Inside>>;

/// A deleted container conflicts if something inside of it has changes that
/// the deletion did not know. Returns those changes, by container.
fn resolve_containers(
    steps: &mut BTreeMap<Uuid, Step>,
    locals: &BTreeMap<Uuid, Local>,
    remote: &Remote,
) -> ContainerConflicts {
    let remote_parents = |id: Uuid| {
        std::iter::successors(remote.live.get(&id).and_then(|item| item.parent), |id| {
            remote.live.get(id).and_then(|item| item.parent)
        })
    };
    let local_parents = |id: Uuid| {
        std::iter::successors(locals.get(&id).and_then(|local| local.parent), |id| {
            locals.get(id).and_then(|local| local.parent)
        })
    };
    let mut conflicts = ContainerConflicts::new();

    // Deleted here, changed there.
    for (id, item) in &remote.live {
        let is_local = locals.contains_key(id);
        let changed = match steps.get(id) {
            Some(Step::Conflict(Reason::DeletedLocally)) => !is_local,
            Some(Step::Apply) => true,
            _ => false,
        };
        if !changed {
            continue;
        }
        let deleted_here = |parent: &Uuid| {
            matches!(steps.get(parent), Some(Step::PushDeletion | Step::Conflict(Reason::DeletedLocally)))
        };
        if let Some(top) = remote_parents(*id).filter(deleted_here).last() {
            let project = remote_parents(*id).last().unwrap_or(top);
            let inside =
                Inside { kind: item.kind, project, revision: item.revision, hash: item.hash.clone() };
            conflicts.entry(top).or_default().insert(*id, inside);
        }
    }
    // Everything inside waits for the decision about the container.
    if !conflicts.is_empty() {
        for id in remote.live.keys() {
            if remote_parents(*id).any(|parent| conflicts.contains_key(&parent))
                && !matches!(steps.get(id), Some(Step::Push | Step::Conflict(Reason::BothModified)))
            {
                steps.insert(*id, Step::Nothing);
            }
        }
        for top in conflicts.keys() {
            steps.insert(*top, Step::Conflict(Reason::DeletedLocally));
        }
    }

    // Deleted there, changed here.
    let mut deleted_there = BTreeSet::new();
    for (id, local) in locals.iter().filter(|(_, local)| local.in_scope) {
        let unchanged = steps.get(id) == Some(&Step::DeleteLocally);
        let is_gone = |parent: &Uuid| remote.dead.contains_key(parent);
        // What was moved out remotely does not stay in the container.
        let leaves = steps.get(id) == Some(&Step::Apply)
            && remote.live.get(id).and_then(|item| item.parent) != local.parent;
        if !unchanged && !leaves {
            deleted_there.extend(local_parents(*id).filter(is_gone).last());
        }
        if steps.get(id) == Some(&Step::Conflict(Reason::DeletedRemotely)) {
            deleted_there.insert(*id);
        }
    }
    let topmost: BTreeSet<Uuid> = deleted_there
        .iter()
        .copied()
        .filter(|id| !local_parents(*id).any(|parent| deleted_there.contains(&parent)))
        .collect();
    for id in locals.keys() {
        if topmost.contains(id) {
            steps.insert(*id, Step::Conflict(Reason::DeletedRemotely));
        } else if local_parents(*id).any(|parent| topmost.contains(&parent)) {
            steps.insert(*id, Step::Nothing);
        }
    }
    conflicts
}

fn execute(
    connection: &Connection,
    situation: &Situation<'_>,
    state: &State,
    locals: &BTreeMap<Uuid, Local>,
    steps: &mut BTreeMap<Uuid, Step>,
    merged: &mut Merged,
) -> Result<()> {
    let Situation { repository, client, remote, guarantees, .. } = *situation;
    let global_revision = remote.manifest.as_ref().map_or(0, |manifest| manifest.global_revision);
    let new_base = |id: Uuid| -> Result<()> {
        let item = &remote.live[&id];
        let old = state.bases.get(&id);
        if old.is_none_or(|old| old.hash != item.hash || old.json.is_none()) {
            let (hash, json) = (item.hash.clone(), Some(item.json.clone()));
            let base = Base { kind: item.kind, revision: item.revision, hash, json, pushed: None };
            set_base(connection, repository, id, &base)?;
        }
        Ok(())
    };
    let ordered = |containers_first: bool| {
        let kinds = [ObjectKind::Project, ObjectKind::Collection, ObjectKind::Request];
        if containers_first { kinds } else { [kinds[2], kinds[1], kinds[0]] }
    };

    for (id, _) in steps.iter().filter(|(_, step)| **step == Step::Settle) {
        if remote.live.contains_key(id) {
            new_base(*id)?;
        } else {
            if let Some(Some(tombstone)) = remote.dead.get(id) {
                add_tombstone(connection, tombstone, Some(global_revision))?;
            }
            connection.execute(
                "UPDATE tombstone SET global_revision = coalesce(global_revision, ?2) WHERE object_id = ?1",
                params![id.to_string(), global_revision as i64],
            )?;
            remove_base(connection, repository, *id)?;
        }
    }

    for kind in ordered(true) {
        for (id, item) in remote.live.iter().filter(|(_, item)| item.kind == kind) {
            if steps.get(id) != Some(&Step::Apply) {
                continue;
            }
            let mut object = Object::from_json(kind, &item.json)?;
            let parent_is_here = match item.parent {
                None => true,
                Some(parent) => is_container(connection, parent, kind, repository)?,
            };
            if !parent_is_here {
                let waits = item.parent.is_some_and(|parent| {
                    matches!(steps.get(&parent), Some(Step::Conflict(_) | Step::Nothing))
                });
                if !waits {
                    merged.notes.push(format!("“{}” was skipped: its place is missing.", object.name()));
                }
                steps.insert(*id, Step::Nothing);
                continue;
            }
            object.meta_mut().revision = item.revision;
            if let Some(local) = locals.get(id) {
                let ours = state.bases.get(id).and_then(|base| base.pushed.as_ref());
                let limit = to_millis(now()) - UNSETTLED_MILLIS;
                let mut recent = ours.is_some_and(|pushed| pushed.at > limit);
                if guarantees.copied && !recent {
                    // What was pushed is unknown after an older manifest replaced ours.
                    let object = library::committed(connection, *id)?;
                    let meta = object.meta();
                    recent = meta.updated_by == client && to_millis(meta.updated_at) > limit;
                }
                let mut copies = remote.copies.iter().filter(|(copied, _)| copied == id);
                let put_aside = copies.any(|(_, copy)| Some(&copy.hash) == local.hash.as_ref());
                if !guarantees.exclusive && recent || put_aside {
                    // It is not certain that the other side knew our version, or it certainly did not.
                    library::keep_in_trash(connection, client, *id)?;
                }
                library::overwrite(connection, &object)?;
            } else {
                library::insert(connection, &object)?;
                if kind == ObjectKind::Project {
                    connection.execute(
                        "UPDATE project SET repository_id = ?2 WHERE id = ?1",
                        params![id.to_string(), repository.to_string()],
                    )?;
                }
            }
            new_base(*id)?;
            merged.received += 1;
        }
    }

    for kind in ordered(false) {
        for (id, _) in locals.iter().filter(|(_, local)| local.kind == kind) {
            if steps.get(id) != Some(&Step::DeleteLocally) {
                continue;
            }
            let tombstone = remote.dead.get(id).and_then(Option::as_ref);
            // Something can still be inside if moving it out had to wait.
            let (Some(tombstone), false) = (tombstone, has_children(connection, kind, *id)?) else {
                steps.insert(*id, Step::Nothing);
                continue;
            };
            add_tombstone(connection, tombstone, Some(global_revision))?;
            let table = kind_name(kind);
            connection.execute(&format!("UPDATE {table} SET deleted = 1 WHERE id = ?1"), [id.to_string()])?;
            remove_base(connection, repository, *id)?;
            merged.deleted += 1;
        }
    }
    Ok(())
}

fn is_container(connection: &Connection, parent: Uuid, child: ObjectKind, repository: Uuid) -> Result<bool> {
    let sql = if child == ObjectKind::Collection {
        "SELECT 1 FROM project WHERE id = ?1 AND deleted = 0 AND repository_id = ?2"
    } else {
        "SELECT 1 FROM collection c JOIN project p ON p.id = c.project_id
         WHERE c.id = ?1 AND c.deleted = 0 AND p.deleted = 0 AND p.repository_id = ?2"
    };
    Ok(connection.prepare_cached(sql)?.exists([parent.to_string(), repository.to_string()])?)
}

fn has_children(connection: &Connection, kind: ObjectKind, id: Uuid) -> Result<bool> {
    let sql = match kind {
        ObjectKind::Project => "SELECT 1 FROM collection WHERE project_id = ?1 AND deleted = 0",
        ObjectKind::Collection => "SELECT 1 FROM request WHERE collection_id = ?1 AND deleted = 0",
        _ => return Ok(false),
    };
    Ok(connection.prepare_cached(sql)?.exists([id.to_string()])?)
}

fn record_conflicts(
    connection: &Connection,
    repository: Uuid,
    state: &State,
    remote: &Remote,
    steps: &BTreeMap<Uuid, Step>,
    inside: &ContainerConflicts,
) -> Result<()> {
    let time = to_millis(now());
    let repository = repository.to_string();
    let mut statement = connection
        .prepare_cached("SELECT object_id FROM conflict WHERE repository_id = ?1 AND resolved_at IS NULL")?;
    let open: BTreeSet<Uuid> =
        statement.query_map([&repository], |row| parse_id(row, 0))?.collect::<rusqlite::Result<_>>()?;
    for id in open.iter().filter(|id| !matches!(steps.get(id), Some(Step::Conflict(_)))) {
        connection.execute(
            "UPDATE conflict SET resolved_at = ?3, resolution = 'obsolete'
             WHERE repository_id = ?1 AND object_id = ?2 AND resolved_at IS NULL",
            params![repository, id.to_string(), time],
        )?;
    }
    for (id, step) in steps {
        let Step::Conflict(reason) = step else { continue };
        let item = remote.live.get(id);
        let base = state.bases.get(id);
        let local = match library::committed(connection, *id) {
            Ok(object) => Some(serde_json::to_string(&object)?),
            Err(crate::Error::NotFound) => None,
            Err(error) => return Err(error),
        };
        let kind = match (item, base) {
            (Some(item), _) => item.kind,
            (None, Some(base)) => base.kind,
            (None, None) => library::node(connection, *id)?.kind,
        };
        connection
            .prepare_cached(
                "INSERT INTO conflict (id, repository_id, object_id, kind, reason, base, local, remote,
                                       remote_revision, detected_at, inside)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (repository_id, object_id) WHERE resolved_at IS NULL
                 DO UPDATE SET reason = excluded.reason, base = excluded.base, local = excluded.local,
                     remote = excluded.remote, remote_revision = excluded.remote_revision,
                     inside = excluded.inside",
            )?
            .execute(params![
                Uuid::now_v7().to_string(),
                repository,
                id.to_string(),
                kind_name(kind),
                reason.name(),
                base.and_then(|base| base.json.as_ref()),
                local,
                item.map(|item| &item.json),
                item.map(|item| item.revision as i64),
                time,
                inside.get(id).map(serde_json::to_string).transpose()?,
            ])?;
    }
    Ok(())
}

/// Collects what can be published now. Nothing is published whose place would be missing.
fn prepare_push(
    connection: &Connection,
    locals: &BTreeMap<Uuid, Local>,
    remote: &Remote,
    steps: &BTreeMap<Uuid, Step>,
    merged: &mut Merged,
) -> Result<()> {
    let mut published: BTreeSet<Uuid> = remote.live.keys().copied().collect();
    let mut new_parent: HashMap<Uuid, Option<Uuid>> = HashMap::new();
    for kind in [ObjectKind::Project, ObjectKind::Collection, ObjectKind::Request] {
        for (id, local) in locals.iter().filter(|(_, local)| local.kind == kind) {
            if steps.get(id) != Some(&Step::Push)
                || local.parent.is_some_and(|parent| !published.contains(&parent))
            {
                continue;
            }
            // Read again: the revision and the place are the current ones.
            let object = library::committed(connection, *id)?;
            debug_assert_eq!(object.meta().revision, local.revision);
            published.insert(*id);
            new_parent.insert(*id, object.parent());
            merged.push.push(PushedItem {
                id: *id,
                kind,
                revision: object.meta().revision,
                hash: content_hash(&object)?,
                json: serde_json::to_string(&object)?,
            });
        }
    }

    // A container is only deleted once nothing remains inside.
    let mut occupied: BTreeSet<Uuid> = BTreeSet::new();
    for kind in [ObjectKind::Request, ObjectKind::Collection, ObjectKind::Project] {
        let mut deleted = Vec::new();
        let vanished = steps.keys().filter(|id| !remote.live.contains_key(id));
        for id in remote.live.keys().chain(vanished) {
            let item = remote.live.get(id);
            let tombstone = match steps.get(id) {
                Some(Step::PushDeletion) => {
                    state::tombstone(connection, *id)?.filter(|dead| dead.kind == kind)
                }
                _ => None,
            };
            match tombstone {
                Some(tombstone) if !occupied.contains(id) => deleted.push(tombstone),
                Some(_) => occupied.extend(item.and_then(|item| item.parent)),
                None if item.is_some_and(|item| item.kind == kind) => {
                    let parent = new_parent.get(id).copied().or_else(|| item.map(|item| item.parent));
                    occupied.extend(parent.flatten());
                }
                None => {}
            }
        }
        merged.push_deleted.extend(deleted);
    }
    // Moved out of or into something: only what will be there counts.
    let dead: BTreeSet<Uuid> = merged.push_deleted.iter().map(|dead| dead.id).collect();
    merged.push.retain(|item| !new_parent[&item.id].is_some_and(|parent| dead.contains(&parent)));
    Ok(())
}

/// Kept responses never change except for their name, so there are no conflicts.
fn merge_responses(
    connection: &Connection,
    situation: &Situation<'_>,
    state: &State,
    merged: &mut Merged,
) -> Result<()> {
    let Situation { repository, client, remote, .. } = *situation;
    struct Kept {
        request: Uuid,
        project: Uuid,
        name: Option<String>,
        share: bool,
    }
    let mut statement = connection.prepare_cached(
        "SELECT s.id, s.request_id, p.id, s.name, p.sync_responses
         FROM response s JOIN request r ON r.id = s.request_id JOIN collection c ON c.id = r.collection_id
         JOIN project p ON p.id = c.project_id
         WHERE r.deleted = 0 AND p.repository_id = ?1
           AND (s.kind = 'saved' OR s.id IN (SELECT object_id FROM sync_base WHERE kind = 'response'))",
    )?;
    let locals: BTreeMap<Uuid, Kept> = statement
        .query_map([repository.to_string()], |row| {
            let kept = Kept {
                request: parse_id(row, 1)?,
                project: parse_id(row, 2)?,
                name: row.get(3)?,
                share: row.get(4)?,
            };
            Ok((parse_id(row, 0)?, kept))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let bases = state.bases.iter().filter(|(_, base)| base.kind == ObjectKind::Response);
    let mut ids: BTreeSet<Uuid> = bases.map(|(id, _)| *id).collect();
    ids.extend(locals.keys());
    ids.extend(remote.responses.keys());

    let global_revision = remote.manifest.as_ref().map_or(0, |manifest| manifest.global_revision);
    let forget = |id: Uuid| {
        if let Some(Some(tombstone)) = remote.dead.get(&id) {
            add_tombstone(connection, tombstone, Some(global_revision))?;
        }
        remove_base(connection, repository, id)
    };
    for id in ids {
        if remote.unreadable.contains(&id) {
            continue;
        }
        let base = state.bases.get(&id);
        let there = remote.responses.get(&id);
        let old: Option<Response> =
            base.and_then(|base| base.json.as_ref()).map(|json| serde_json::from_str(json)).transpose()?;
        let request = there
            .and_then(|item| item.parent)
            .or(locals.get(&id).map(|kept| kept.request))
            .or(old.as_ref().map(|old| old.request_id));
        let Some(request) = request else { continue };
        let project = match library::node(connection, request) {
            Ok(_) => library::project_of(connection, request)?,
            Err(crate::Error::NotFound) => {
                // Goes along with its request.
                if remote.dead.contains_key(&request) {
                    remove_base(connection, repository, id)?;
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        let mut current = None;
        let local = match locals.get(&id) {
            _ if state.dead.contains_key(&id) => Side::Dead,
            Some(kept) => {
                let old_name = old.as_ref().map(|old| &old.name);
                match (base, &kept.name) {
                    (Some(base), name) if old_name == Some(name) => Side::Live(base.hash.as_str()),
                    (_, Some(_)) if kept.share || base.is_some() || there.is_some() => {
                        let response = export::response(connection, responses::get(connection, id)?)?;
                        let hash = content_hash(&response)?;
                        Side::Live(&current.insert((response, hash)).1)
                    }
                    (Some(_), None) => Side::Dead,
                    _ => continue,
                }
            }
            None if base.is_some() => Side::Dead,
            None => Side::Missing,
        };
        let remote_side = match there {
            Some(item) => Side::Live(&item.hash),
            None if remote.dead.contains_key(&id) => Side::Dead,
            None => Side::Missing,
        };
        let step = match decide(base.map(|base| base.hash.as_str()), local, remote_side) {
            Step::Conflict(Reason::BothModified) => Step::Apply,
            Step::Conflict(Reason::DeletedRemotely) => Step::DeleteLocally,
            Step::Conflict(Reason::DeletedLocally) => Step::PushDeletion,
            Step::Conflict(Reason::MissingRemotely) => Step::Push,
            step => step,
        };
        match step {
            Step::Settle | Step::Apply => {
                let Some(item) = there else {
                    forget(id)?;
                    continue;
                };
                if step == Step::Apply {
                    let response: Response = serde_json::from_str(&item.json)?;
                    let known: Option<i64> = connection
                        .prepare_cached("SELECT 1 FROM response WHERE id = ?1")?
                        .query_row([id.to_string()], |row| row.get(0))
                        .optional()?;
                    if known.is_none() {
                        responses::insert_received(connection, &response, None)?;
                    }
                    responses::set_name(connection, id, response.name.as_deref())?;
                    connection.execute(
                        "UPDATE response SET request_id = ?2 WHERE id = ?1",
                        [id.to_string(), request.to_string()],
                    )?;
                    merged.received += 1;
                }
                if base.is_none_or(|base| base.hash != item.hash || base.json.is_none()) {
                    let (hash, json) = (item.hash.clone(), Some(item.json.clone()));
                    let base = Base { kind: item.kind, revision: 1, hash, json, pushed: None };
                    set_base(connection, repository, id, &base)?;
                }
            }
            Step::Push => {
                let published =
                    remote.live.contains_key(&request) || merged.push.iter().any(|item| item.id == request);
                let leaves = merged.push_deleted.iter().any(|dead| dead.id == request);
                if !published || leaves {
                    continue;
                }
                let response = match current {
                    Some((response, _)) => response,
                    None => export::response(connection, responses::get(connection, id)?)?,
                };
                merged.push.push(PushedItem {
                    id,
                    kind: ObjectKind::Response,
                    revision: 1,
                    hash: content_hash(&response)?,
                    json: serde_json::to_string(&response)?,
                });
            }
            Step::PushDeletion => {
                let tombstone = Tombstone {
                    id,
                    kind: ObjectKind::Response,
                    project_id: locals.get(&id).map_or(project, |kept| kept.project),
                    revision: 2,
                    deleted: true,
                    deleted_at: now(),
                    deleted_by: client,
                };
                add_tombstone(connection, &tombstone, None)?;
                merged.push_deleted.push(tombstone);
            }
            Step::DeleteLocally => {
                // The copy that is here stays in the history.
                if locals.contains_key(&id) {
                    responses::set_name(connection, id, None)?;
                }
                forget(id)?;
            }
            Step::Nothing | Step::Conflict(_) => {}
        }
    }
    Ok(())
}

fn remember(
    connection: &Connection,
    situation: &Situation<'_>,
    state: &State,
    merged: &Merged,
) -> Result<()> {
    let Situation { repository, remote, .. } = *situation;
    if let Some(manifest) = &remote.manifest {
        connection.execute(
            "UPDATE repository SET remote_id = ?2, last_global_revision = ?3, last_commit_id = ?4,
                                   last_version = ?5, last_synced_at = ?6 WHERE id = ?1",
            params![
                repository.to_string(),
                manifest.repository_id.to_string(),
                manifest.global_revision as i64,
                manifest.commit_id.to_string(),
                remote.listing.version.as_ref().map(|version| &version.0),
                to_millis(now()),
            ],
        )?;
    }
    connection.execute("DELETE FROM remote_file WHERE repository_id = ?1", [repository.to_string()])?;
    let done = remote.copies.iter().filter(|(_, copy)| merged.obsolete.contains(&copy.paths[0]));
    let copies: HashMap<&RepoPath, &String> = done.map(|(_, copy)| (&copy.paths[0], &copy.hash)).collect();
    let files = remote.listing.entries.iter().map(|entry| {
        let path = entry.path.as_str();
        let hash = remote.hashes.get(&entry.path).or_else(|| copies.get(&entry.path).copied());
        let hash = hash.map(String::as_str);
        (path, entry.version.0.as_str(), hash, state.unused.get(path).copied())
    });
    state::set_files(connection, repository, files)
}

/// How many saved changes the remote does not have yet.
pub fn waiting(connection: &Connection, repository: Uuid) -> Result<usize> {
    let count: i64 = connection
        .prepare_cached(
            "WITH node AS (
                 SELECT id, content_hash, revision FROM project WHERE deleted = 0 AND repository_id = ?1
                 UNION ALL
                 SELECT c.id, c.content_hash, c.revision FROM collection c JOIN project p ON p.id = c.project_id
                 WHERE c.deleted = 0 AND p.repository_id = ?1
                 UNION ALL
                 SELECT r.id, r.content_hash, r.revision FROM request r
                 JOIN collection c ON c.id = r.collection_id JOIN project p ON p.id = c.project_id
                 WHERE r.deleted = 0 AND p.repository_id = ?1),
             base AS (SELECT * FROM sync_base WHERE repository_id = ?1)
             SELECT (SELECT count(*) FROM node LEFT JOIN base ON base.object_id = node.id
                     WHERE node.revision > 0 AND base.content_hash IS NOT node.content_hash)
                  + (SELECT count(*) FROM base JOIN tombstone t ON t.object_id = base.object_id)
                  + (SELECT count(*) FROM tombstone WHERE accepted_hash IS NOT NULL AND global_revision IS NULL
                     AND object_id NOT IN (SELECT object_id FROM base))
                  + (SELECT count(*) FROM base WHERE kind = 'response' AND object_id NOT IN
                        (SELECT id FROM response WHERE kind = 'saved' OR base.definition LIKE '%\"name\":null%'))
                  + (SELECT count(*) FROM response s JOIN request r ON r.id = s.request_id
                     JOIN collection c ON c.id = r.collection_id JOIN project p ON p.id = c.project_id
                     LEFT JOIN base ON base.object_id = s.id
                     WHERE s.kind = 'saved' AND r.deleted = 0 AND p.repository_id = ?1
                       AND s.id NOT IN (SELECT object_id FROM tombstone)
                       AND (base.object_id IS NULL AND p.sync_responses = 1
                            OR json_extract(base.definition, '$.name') IS NOT s.name AND base.object_id IS NOT NULL))",
        )?
        .query_row([repository.to_string()], |row| row.get(0))?;
    Ok(count.unsigned_abs() as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_documented_table() {
        use Reason::*;
        use Side::*;
        use Step::*;
        let (b, l, r) = (Live("b"), Live("l"), Live("r"));
        let base = Some("b");
        for (base, local, remote, step) in [
            (base, b, b, Settle),
            (base, l, l, Settle),
            (None, l, l, Settle),
            (base, l, b, Push),
            (base, b, r, Apply),
            (base, l, r, Conflict(BothModified)),
            (None, l, Missing, Push),
            (None, Missing, r, Apply),
            (None, l, r, Conflict(BothModified)),
            (base, Dead, b, PushDeletion),
            (base, Dead, r, Conflict(DeletedLocally)),
            (None, Dead, r, Conflict(DeletedLocally)),
            (base, b, Dead, DeleteLocally),
            (base, l, Dead, Conflict(DeletedRemotely)),
            (None, l, Dead, Conflict(DeletedRemotely)),
            (base, Dead, Dead, Settle),
            (None, Missing, Dead, Settle),
            (base, b, Missing, Conflict(MissingRemotely)),
            (base, l, Missing, Conflict(MissingRemotely)),
            (base, Dead, Missing, PushDeletion),
            (None, Dead, Missing, Nothing),
        ] {
            assert_eq!(decide(base, local, remote), step, "{base:?} {local:?} {remote:?}");
        }
    }
}
