use super::archive::Writer;
use super::credentials::{Credential, find};
use super::format::{asset_path, encode, hash_bytes, index_path, object_path};
use super::{Bundle, kind_name};
use crate::app::App;
use crate::domain::{
    BlobRef, HeaderEntry, IndexEntry, Manifest, ObjectKind, ProjectIndex, Response, content_hash,
    from_millis, now,
};
use crate::http::is_sensitive;
use crate::library::{self, Object};
use crate::responses::{self, ResponseInfo};
use crate::{Error, Result, bodies, db, files};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "repository.ts")]
#[serde(rename_all = "snake_case")]
pub enum ResponseChoice {
    None,
    /// Those with a name.
    Kept,
    /// Also the history.
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TS)]
#[ts(export, export_to = "repository.ts")]
pub struct ExportOptions {
    /// Drafts instead of the saved versions, and requests that were never saved.
    pub unsaved: bool,
    pub responses: ResponseChoice,
    /// A ZIP file; otherwise a folder.
    pub zip: bool,
}

/// What the user should know before exporting.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "repository.ts")]
pub struct ExportCheck {
    pub credentials: Vec<Credential>,
    pub missing_files: Vec<MissingFile>,
    /// Items with changes that are not saved.
    pub unsaved: usize,
    pub kept_responses: usize,
    pub history: usize,
}

/// A file that is only linked or that this computer does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "repository.ts")]
pub struct MissingFile {
    pub request: String,
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "repository.ts")]
pub struct ExportReport {
    pub path: String,
    pub items: usize,
    pub responses: usize,
}

/// `root` is a project, collection or request; `None` means everything.
pub fn check_export(connection: &Connection, root: Option<Uuid>) -> Result<ExportCheck> {
    let bundle = collect(connection, root, true, ResponseChoice::None)?;
    let mut check = ExportCheck {
        credentials: Vec::new(),
        missing_files: missing_files(&bundle),
        unsaved: 0,
        kept_responses: 0,
        history: 0,
    };
    for object in bundle.objects.iter().filter(|object| !bundle.partial.contains(&object.meta().id)) {
        find(object, &mut check.credentials)?;
        let id = object.meta().id;
        let states = library::node(connection, id)?.states;
        let unsaved = [library::ItemState::New, library::ItemState::Modified];
        check.unsaved += usize::from(states.iter().any(|state| unsaved.contains(state)));
        if object.kind() == ObjectKind::Request {
            let count = |kind: &str| -> Result<usize> {
                let sql = "SELECT count(*) FROM response WHERE request_id = ?1 AND kind = ?2";
                let count: i64 =
                    connection.prepare_cached(sql)?.query_row([&id.to_string(), kind], |row| row.get(0))?;
                Ok(count.unsigned_abs() as usize)
            };
            check.kept_responses += count("saved")?;
            check.history += count("history")?;
        }
    }
    Ok(check)
}

fn missing_files(bundle: &Bundle) -> Vec<MissingFile> {
    let mut missing = Vec::new();
    for object in &bundle.objects {
        if let Object::Request(request) = object {
            let files = request.content.body.files().into_iter();
            missing.extend(
                files
                    .filter(|file| file.content.is_none() && !file.file_name.is_empty())
                    .map(|file| MissingFile { request: request.name.clone(), file: file.file_name.clone() }),
            );
        }
    }
    missing
}

/// Reads what is exported. Files that are not in the database lose their content reference.
pub(super) fn collect(
    connection: &Connection,
    root: Option<Uuid>,
    unsaved: bool,
    responses: ResponseChoice,
) -> Result<Bundle> {
    let mut bundle = Bundle::default();
    let mut ids = library::subtree(connection, root)?;
    let mut above = Vec::new();
    let mut at = root;
    while let Some(id) = at {
        at = library::node(connection, id)?.parent;
        above.extend(at);
    }
    above.reverse();
    bundle.partial.extend(&above);
    ids.splice(0..0, above);
    for id in ids {
        let mut object = if unsaved || bundle.partial.contains(&id) {
            library::current(connection, id)?
        } else {
            library::committed(connection, id)?
        };
        if object.meta().revision == 0 && !unsaved && !bundle.partial.contains(&id) {
            continue;
        }
        if bundle.partial.contains(&id) {
            object.reduce();
        }
        let meta = object.meta_mut();
        meta.revision = meta.revision.max(1);
        if let Object::Request(request) = &mut object {
            for file in request.content.body.files_mut() {
                file.content = match files::source(connection, file.asset_id)? {
                    Some(files::Source { place: files::Place::Database(_), .. }) => file.content.take(),
                    _ => None,
                };
            }
            collect_responses(connection, id, responses, &mut bundle.responses)?;
        }
        bundle.objects.push(object);
    }
    Ok(bundle)
}

fn collect_responses(
    connection: &Connection,
    request: Uuid,
    choice: ResponseChoice,
    all: &mut Vec<Response>,
) -> Result<()> {
    if choice != ResponseChoice::None {
        for info in responses::saved(connection, request)? {
            all.push(response(connection, info)?);
        }
    }
    if choice == ResponseChoice::All {
        let mut position = None;
        loop {
            let page = responses::history(connection, request, position)?;
            position = page
                .responses
                .last()
                .map(|last| responses::HistoryPosition { received_at: last.received_at, id: last.id });
            for info in page.responses {
                all.push(response(connection, info)?);
            }
            if !page.more {
                break;
            }
        }
    }
    Ok(())
}

pub(crate) fn response(connection: &Connection, info: ResponseInfo) -> Result<Response> {
    let body: Option<(Option<String>, i64)> = connection
        .prepare_cached(
            "SELECT b.hash, b.size FROM response r JOIN body b ON b.id = r.body_id WHERE r.id = ?1",
        )?
        .query_row([info.id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let redact = |headers: Vec<HeaderEntry>| -> Vec<HeaderEntry> {
        let hide = |header: HeaderEntry| match is_sensitive(&header.name) {
            true => HeaderEntry { name: header.name, value: "[redacted]".into(), value_hex: None },
            false => header,
        };
        headers.into_iter().map(hide).collect()
    };
    let mut sent = info.sent;
    sent.headers = redact(sent.headers);
    Ok(Response {
        id: info.id,
        request_id: info.request_id,
        name: info.name,
        outcome: info.outcome,
        error: info.error,
        status: info.status,
        http_version: info.http_version,
        sent,
        headers: redact(info.headers),
        content_type: info.content_type,
        wire_size: info.wire_size.unsigned_abs(),
        timing: info.timing,
        received_at: from_millis(info.received_at),
        body: body.and_then(|(hash, size)| Some(BlobRef { hash: hash?, size: size.unsigned_abs() })),
        extra: Default::default(),
    })
}

/// Writes a ZIP file, or a new folder inside of `target`.
pub async fn export(
    app: &App,
    root: Option<Uuid>,
    options: ExportOptions,
    target: PathBuf,
) -> Result<ExportReport> {
    let database = app.database().await?;
    let path = database.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut connection = db::open_reader(&path)?;
        // One state of the database, whatever is edited meanwhile.
        let snapshot = connection.transaction()?;
        let bundle = collect(&snapshot, root, options.unsaved, options.responses)?;
        if options.zip {
            let mut writer = Writer::zip(&target)?;
            write(&snapshot, &bundle, &mut writer)?;
            writer.finish()?;
            return Ok(report(&target, &bundle));
        }
        let name = bundle.objects.iter().find(|object| Some(object.meta().id) == root);
        let folder = free_folder(&target, name.map_or("ApiOTeam", Object::name));
        let mut writer = Writer::folder(&folder)?;
        if let Err(error) = write(&snapshot, &bundle, &mut writer) {
            // Created a moment ago, and incomplete.
            let _ = std::fs::remove_dir_all(&folder);
            return Err(error);
        }
        Ok(report(&folder, &bundle))
    })
    .await
    .map_err(|_| Error::Panicked)?
}

fn report(path: &Path, bundle: &Bundle) -> ExportReport {
    ExportReport {
        path: path.display().to_string(),
        items: bundle.objects.len() - bundle.partial.len(),
        responses: bundle.responses.len(),
    }
}

/// A name that every system allows and that is not taken.
fn free_folder(parent: &Path, name: &str) -> PathBuf {
    let safe: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' })
        .take(80)
        .collect();
    let safe = format!("{} export", safe.trim());
    let mut path = parent.join(&safe);
    let mut number = 2;
    while path.exists() {
        path = parent.join(format!("{safe} {number}"));
        number += 1;
    }
    path
}

fn write(connection: &Connection, bundle: &Bundle, writer: &mut Writer) -> Result<()> {
    let mut projects: BTreeMap<Uuid, BTreeMap<Uuid, IndexEntry>> = BTreeMap::new();
    let mut project_of = BTreeMap::new();
    // By path, so that identical content is stored once.
    let mut assets: BTreeMap<String, i64> = BTreeMap::new();
    let mut add_asset = |project: Uuid, content: &BlobRef, body: Option<i64>| {
        if let (Some(path), Some(body)) = (asset_path(project, &content.hash), body) {
            assets.insert(path, body);
        }
    };
    for object in &bundle.objects {
        let (id, kind) = (object.meta().id, object.kind());
        let project = match object.parent() {
            None => id,
            Some(parent) => *project_of.get(&parent).ok_or(Error::NotFound)?,
        };
        project_of.insert(id, project);
        writer.put(&object_path(project, kind, id), &encode(kind_name(kind), object)?)?;
        let entry = IndexEntry { kind, revision: object.meta().revision, hash: Some(content_hash(object)?) };
        projects.entry(project).or_default().insert(id, entry);
        if let Object::Request(request) = object {
            for file in request.content.body.files() {
                if let Some(content) = &file.content {
                    let place = files::source(connection, file.asset_id)?.map(|source| source.place);
                    let body = match place {
                        Some(files::Place::Database(body)) => Some(body),
                        _ => None,
                    };
                    add_asset(project, content, body);
                }
            }
        }
    }
    for response in &bundle.responses {
        let (id, kind) = (response.id, ObjectKind::Response);
        let project = *project_of.get(&response.request_id).ok_or(Error::NotFound)?;
        writer.put(&object_path(project, kind, id), &encode(kind_name(kind), response)?)?;
        let entry = IndexEntry { kind, revision: 1, hash: Some(content_hash(response)?) };
        projects.entry(project).or_default().insert(id, entry);
        if let Some(content) = &response.body {
            add_asset(project, content, responses::body_id(connection, id)?);
        }
    }
    for (path, body) in assets {
        writer.put_with(&path, |mut target| bodies::write(connection, body, &mut target))?;
    }
    let mut hashes = BTreeMap::new();
    for (project_id, objects) in projects {
        let bytes = encode("index", &ProjectIndex { project_id, objects })?;
        writer.put(&index_path(project_id), &bytes)?;
        hashes.insert(project_id, hash_bytes(&bytes));
    }
    let manifest = Manifest {
        repository_id: Uuid::now_v7(),
        global_revision: 1,
        commit_id: Uuid::now_v7(),
        recent_commits: Vec::new(),
        updated_at: now(),
        projects: hashes,
        clients: BTreeMap::new(),
        extra: Default::default(),
    };
    writer.put("repository.json", &encode("repository", &manifest)?)
}
