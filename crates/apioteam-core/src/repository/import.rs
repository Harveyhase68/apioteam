use super::archive::Reader;
use super::credentials::secrets_of;
use super::export::MissingFile;
use super::format::{asset_path, decode, hash_bytes, index_path, object_path};
use super::{Bundle, kind_name};
use crate::app::App;
use crate::domain::{
    BlobRef, Collection, Content, Manifest, ObjectKind, Outcome, Project, ProjectIndex, Request, Response,
    SecretOrText, content_hash,
};
use crate::library::{self, Known, Object};
use crate::secrets::Vault;
use crate::{Error, Result, bodies, db::location, files, interop, responses};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Deserialize, TS)]
#[ts(export, export_to = "repository.ts")]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImportSource {
    /// A folder, a ZIP file or a Postman collection.
    File { path: PathBuf },
    /// Goes into a collection, or into a new project.
    Curl { command: String, collection: Option<Uuid> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "repository.ts")]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    New,
    /// Nothing to do.
    Same,
    Different,
    /// Its UUID belongs to something that was deleted here.
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TS)]
#[ts(export, export_to = "repository.ts")]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Skip,
    /// Adds what is new. Replaces what is different and keeps the old version in the trash.
    Take,
    /// With a new UUID, including everything inside.
    Copy,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "repository.ts")]
pub struct ImportItem {
    pub id: Uuid,
    pub kind: ObjectKind,
    pub parent: Option<Uuid>,
    pub name: String,
    pub method: Option<String>,
    pub status: ItemStatus,
    /// Only names the place of the other items.
    pub partial: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "repository.ts")]
pub struct ImportPreview {
    /// Containers before their contents.
    pub items: Vec<ImportItem>,
    pub responses: usize,
    pub missing_files: Vec<MissingFile>,
    /// Items that refer to passwords or tokens this computer does not have.
    pub missing_secrets: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[ts(export, export_to = "repository.ts")]
pub struct ImportReport {
    pub added: usize,
    pub replaced: usize,
    pub copied: usize,
    pub responses: usize,
    /// The first request or otherwise the first item that was added.
    pub first: Option<Uuid>,
}

/// Validates everything and compares it with the database, without changing it.
pub async fn inspect_import(app: &App, source: ImportSource) -> Result<ImportPreview> {
    let bundle = read(source).await?;
    app.read(move |db| preview(db, &bundle)).await
}

async fn read(source: ImportSource) -> Result<Bundle> {
    tokio::task::spawn_blocking(move || match source {
        ImportSource::Curl { command, collection } => interop::curl::parse(&command, collection),
        ImportSource::File { path } if is_repository(&path)? => read_repository(&mut Reader::open(&path)?),
        ImportSource::File { path } => {
            let file = std::fs::File::open(&path)?;
            let mut bytes = Vec::new();
            file.take(256 * 1024 * 1024).read_to_end(&mut bytes)?;
            interop::postman::parse(&bytes, &path.display().to_string())
        }
    })
    .await
    .map_err(|_| Error::Panicked)?
}

fn is_repository(path: &Path) -> Result<bool> {
    if path.is_dir() {
        return Ok(true);
    }
    let mut start = Vec::new();
    std::fs::File::open(path)?.take(4).read_to_end(&mut start)?;
    Ok(start.starts_with(b"PK"))
}

fn read_repository(reader: &mut Reader) -> Result<Bundle> {
    let manifest: Manifest = decode("repository.json", "repository", &reader.json("repository.json")?)?;
    let mut bundle = Bundle::default();
    let mut seen = HashSet::new();
    let mut edited = 0;
    for (project, hash) in &manifest.projects {
        let path = index_path(*project);
        let bytes = reader.json(&path)?;
        let index: ProjectIndex = decode(&path, "index", &bytes)?;
        if hash_bytes(&bytes) != *hash || index.project_id != *project {
            return Err(Error::InvalidFile { path, reason: "it does not match repository.json".into() });
        }
        // Containers first: each object is checked against what was read before.
        for kind in [ObjectKind::Project, ObjectKind::Collection, ObjectKind::Request, ObjectKind::Response] {
            for (id, entry) in index.objects.iter().filter(|(_, entry)| entry.kind == kind) {
                // Without a hash, it was deleted; an import deletes nothing.
                let Some(hash) = &entry.hash else { continue };
                let path = object_path(*project, kind, *id);
                let bytes = reader.json(&path)?;
                let invalid = |reason: &str| Error::InvalidFile { path: path.clone(), reason: reason.into() };
                if !seen.insert(*id) {
                    return Err(invalid("its UUID is used twice"));
                }
                if kind == ObjectKind::Response {
                    let response: Response = decode(&path, kind_name(kind), &bytes)?;
                    check_response(&response, *id, &seen).map_err(invalid)?;
                    if let Some(body) = &response.body {
                        check_asset(reader, *project, body)?;
                    }
                    edited += usize::from(content_hash(&response)? != *hash);
                    bundle.responses.push(response);
                    continue;
                }
                let mut object = parse_object(&path, kind, &bytes)?;
                check_object(&object, *project, *id, &seen).map_err(invalid)?;
                edited += usize::from(content_hash(&object)? != *hash);
                if let Object::Request(request) = &object {
                    for content in
                        request.content.body.files().iter().filter_map(|file| file.content.as_ref())
                    {
                        check_asset(reader, *project, content)?;
                    }
                }
                if object.take_partial() {
                    bundle.partial.insert(*id);
                }
                bundle.objects.push(object);
            }
        }
    }
    if edited > 0 {
        bundle.notes.push(format!("{edited} files were edited after the export."));
    }
    // Containers first, across all projects.
    bundle.objects.sort_by_key(|object| object.kind() as u8);
    Ok(bundle)
}

pub fn parse_object(path: &str, kind: ObjectKind, bytes: &[u8]) -> Result<Object> {
    let name = kind_name(kind);
    Ok(match kind {
        ObjectKind::Project => Object::Project(decode::<Project>(path, name, bytes)?),
        ObjectKind::Collection => Object::Collection(decode::<Collection>(path, name, bytes)?),
        _ => Object::Request(decode::<Request>(path, name, bytes)?),
    })
}

fn check_object(
    object: &Object,
    project: Uuid,
    id: Uuid,
    seen: &HashSet<Uuid>,
) -> std::result::Result<(), &'static str> {
    let place = match object {
        Object::Project(_) => id == project,
        Object::Collection(collection) => collection.project_id == project,
        Object::Request(request) => seen.contains(&request.collection_id) && request.collection_id != project,
    };
    if object.meta().id != id {
        Err("its name and its ID are different")
    } else if !place {
        Err("the item it belongs to is missing")
    } else if object.name().trim().is_empty() {
        Err("it has no name")
    } else if object.meta().deleted {
        Err("it is marked as deleted")
    } else {
        Ok(())
    }
}

fn check_response(
    response: &Response,
    id: Uuid,
    seen: &HashSet<Uuid>,
) -> std::result::Result<(), &'static str> {
    if response.id != id {
        Err("its name and its ID are different")
    } else if !seen.contains(&response.request_id) {
        Err("the request it belongs to is missing")
    } else if response.outcome == Outcome::Completed && response.status.is_none() {
        Err("it has no status")
    } else {
        Ok(())
    }
}

/// The content itself is only checked while it is imported.
fn check_asset(reader: &mut Reader, project: Uuid, content: &BlobRef) -> Result<()> {
    let invalid = |path: &str, reason: &str| Error::InvalidFile { path: path.into(), reason: reason.into() };
    let path =
        asset_path(project, &content.hash).ok_or_else(|| invalid(&content.hash, "it is no valid hash"))?;
    reader.with(&path, |size, _| {
        if size == content.size { Ok(()) } else { Err(invalid(&path, "it has the wrong size")) }
    })
}

fn status(connection: &Connection, object: &Object, partial: bool) -> Result<ItemStatus> {
    let id = object.meta().id;
    Ok(match library::known(connection, id)? {
        Known::Nothing => ItemStatus::New,
        Known::Existing(kind) | Known::Deleted(kind) if kind != object.kind() => {
            let reason = "its UUID belongs to another kind of item here".into();
            return Err(Error::InvalidFile { path: object.name().into(), reason });
        }
        Known::Deleted(_) => ItemStatus::Deleted,
        Known::Existing(_) if partial => ItemStatus::Same,
        Known::Existing(_) => {
            let hash = content_hash(object)?;
            let same = content_hash(&library::current(connection, id)?)? == hash;
            if same { ItemStatus::Same } else { ItemStatus::Different }
        }
    })
}

fn preview(connection: &Connection, bundle: &Bundle) -> Result<ImportPreview> {
    let mut preview = ImportPreview {
        items: Vec::new(),
        responses: bundle.responses.len(),
        missing_files: Vec::new(),
        missing_secrets: Vec::new(),
        notes: bundle.notes.clone(),
    };
    for object in &bundle.objects {
        let id = object.meta().id;
        let partial = bundle.partial.contains(&id);
        let status = status(connection, object, partial)?;
        let method = match object {
            Object::Request(request) => {
                for file in request.content.body.files() {
                    let missing =
                        file.content.is_none() && files::source(connection, file.asset_id)?.is_none();
                    if missing && !file.file_name.is_empty() {
                        preview.missing_files.push(MissingFile {
                            request: request.name.clone(),
                            file: file.file_name.clone(),
                        });
                    }
                }
                Some(request.content.method.clone())
            }
            _ => None,
        };
        if status != ItemStatus::Same && lacks_secret(connection, object)? {
            preview.missing_secrets.push(object.name().into());
        }
        preview.items.push(ImportItem {
            id,
            kind: object.kind(),
            parent: object.parent(),
            name: object.name().into(),
            method,
            status,
            partial,
        });
    }
    Ok(preview)
}

fn lacks_secret(connection: &Connection, object: &Object) -> Result<bool> {
    fn any(value: &serde_json::Value, check: &mut dyn FnMut(&str) -> Result<bool>) -> Result<bool> {
        match value {
            serde_json::Value::Object(fields) => {
                for (name, value) in fields {
                    let found = match value.as_str() {
                        Some(id) if name == "secret_ref" => check(id)?,
                        _ => any(value, check)?,
                    };
                    if found {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    if any(item, check)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }
    let mut statement = connection.prepare_cached("SELECT 1 FROM secret WHERE id = ?1")?;
    any(&serde_json::to_value(object)?, &mut |id| Ok(!statement.exists([id])?))
}

/// Imports everything in one transaction, or changes nothing. Items without a
/// choice are added if they are new and otherwise left alone.
pub async fn import(app: &App, source: ImportSource, choices: HashMap<Uuid, Choice>) -> Result<ImportReport> {
    let path = match &source {
        ImportSource::File { path } => Some(path.clone()),
        ImportSource::Curl { .. } => None,
    };
    let bundle = read(source).await?;
    let stored = match path {
        Some(path) => store_assets(app, &bundle, path).await?,
        None => HashMap::new(),
    };
    let bodies: Vec<i64> = stored.values().copied().collect();
    let vault = app.vault();
    let result = app.write(move |db, client| apply(db, client, &vault, bundle, &choices, &stored)).await;
    // Whatever nothing refers to in the end.
    app.write(move |db, _| bodies.into_iter().try_for_each(|body| bodies::remove(db, body))).await?;
    result
}

/// Large contents are copied before the transaction, which stays short.
async fn store_assets(app: &App, bundle: &Bundle, path: PathBuf) -> Result<HashMap<String, i64>> {
    let mut project_of = HashMap::new();
    let mut needed: BTreeMap<String, (Uuid, u64)> = BTreeMap::new();
    for object in &bundle.objects {
        let project = object.parent().map_or(object.meta().id, |parent| project_of[&parent]);
        project_of.insert(object.meta().id, project);
        if let Object::Request(request) = object {
            for content in request.content.body.files().into_iter().filter_map(|file| file.content.as_ref()) {
                needed.insert(content.hash.clone(), (project, content.size));
            }
        }
    }
    for response in &bundle.responses {
        if let Some(content) = &response.body {
            needed.insert(content.hash.clone(), (project_of[&response.request_id], content.size));
        }
    }
    let total: u64 = needed.values().map(|(_, size)| *size).fold(0, u64::saturating_add);
    let available = location::available_space(app.database().await?.path())?;
    if total > available {
        return Err(Error::NotEnoughSpace { needed: total, available });
    }

    let mut stored = HashMap::new();
    for (hash, (project, size)) in needed {
        let source = path.clone();
        let file = asset_path(project, &hash).ok_or(Error::NotFound)?;
        let name = file.clone();
        // Never more than announced, whatever an archive unpacks to.
        let read = move |send: &mut dyn FnMut(Vec<u8>) -> Result<()>| {
            Reader::open(&source)?.with(&file, |_, source| files::send_all(&mut source.take(size + 1), send))
        };
        let result = files::store_body(app, read).await.and_then(|(body, content)| {
            stored.insert(hash.clone(), body);
            if content.hash == hash {
                Ok(())
            } else {
                Err(Error::InvalidFile { path: name, reason: "its content is damaged".into() })
            }
        });
        if let Err(error) = result {
            let bodies: Vec<i64> = stored.into_values().collect();
            app.write(move |db, _| bodies.into_iter().try_for_each(|body| bodies::remove(db, body))).await?;
            return Err(error);
        }
    }
    Ok(stored)
}

fn apply(
    connection: &Connection,
    client: Uuid,
    vault: &Vault,
    bundle: Bundle,
    choices: &HashMap<Uuid, Choice>,
    stored: &HashMap<String, i64>,
) -> Result<ImportReport> {
    let mut report = ImportReport::default();
    let mut first_is_request = false;
    // Under which ID each imported item can be found now.
    let mut placed: HashMap<Uuid, Uuid> = HashMap::new();
    for mut object in bundle.objects {
        let id = object.meta().id;
        let parent = match object.parent() {
            None => None,
            // A cURL command goes into a collection that is already there.
            Some(parent) if bundle.foreign && !placed.contains_key(&parent) => {
                library::node(connection, parent)?;
                Some(parent)
            }
            Some(parent) => match placed.get(&parent) {
                Some(place) => Some(*place),
                None => continue,
            },
        };
        let with_parent = object.parent() != parent;
        let status = status(connection, &object, bundle.partial.contains(&id))?;
        let choice = match (status, choices.get(&id)) {
            _ if with_parent => Choice::Copy,
            (_, Some(choice)) => *choice,
            (ItemStatus::New, None) => Choice::Take,
            (_, None) => Choice::Skip,
        };
        match (choice, status) {
            (Choice::Skip, ItemStatus::New | ItemStatus::Deleted) => continue,
            (Choice::Skip | Choice::Take, ItemStatus::Same) | (Choice::Skip, ItemStatus::Different) => {
                placed.insert(id, id);
                continue;
            }
            // A deleted UUID never returns.
            (Choice::Copy, _) | (Choice::Take, ItemStatus::Deleted) => {
                object.meta_mut().id = Uuid::now_v7();
                object.meta_mut().revision = 1;
                if !with_parent && matches!(status, ItemStatus::Same | ItemStatus::Different) {
                    object.set_name(format!("{} - imported", object.name()));
                }
                report.copied += 1;
            }
            (Choice::Take, ItemStatus::New) => report.added += 1,
            (Choice::Take, ItemStatus::Different) => report.replaced += 1,
        }
        if let Some(parent) = parent {
            object.set_parent(parent);
        }
        if bundle.foreign {
            protect(connection, vault, &mut object, id, &bundle.secret_variables)?;
        }
        let new_id = object.meta().id;
        if choice == Choice::Take && status == ItemStatus::Different {
            library::replace(connection, client, &mut object)?;
        } else {
            library::insert(connection, &object)?;
        }
        if let Object::Request(request) = &mut object
            && files::adopt(connection, new_id, &mut request.content.body, stored)?
        {
            library::overwrite(connection, &object)?;
        }
        let is_request = object.kind() == ObjectKind::Request;
        if report.first.is_none() || is_request && !first_is_request {
            report.first = Some(new_id);
            first_is_request = is_request;
        }
        placed.insert(id, new_id);
    }
    for mut response in bundle.responses {
        let Some(request) = placed.get(&response.request_id).copied() else { continue };
        if request != response.request_id {
            response.id = Uuid::now_v7();
            response.request_id = request;
        }
        let known: Option<i64> = connection
            .prepare_cached(
                "SELECT 1 FROM response WHERE id = ?1 UNION SELECT 1 FROM tombstone WHERE object_id = ?1",
            )?
            .query_row([response.id.to_string()], |row| row.get(0))
            .optional()?;
        if known.is_none() {
            let body = response.body.as_ref().and_then(|body| stored.get(&body.hash)).copied();
            responses::insert_received(connection, &response, body)?;
            report.responses += 1;
        }
    }
    Ok(report)
}

/// Encrypts credentials that came as readable text.
fn protect(
    connection: &Connection,
    vault: &Vault,
    object: &mut Object,
    original: Uuid,
    secret_variables: &HashSet<(Uuid, String)>,
) -> Result<()> {
    let mut content = object.content();
    let hide = |value: &mut SecretOrText| {
        if let SecretOrText::Text(text) = &*value
            && !text.contains("{{")
        {
            *value = vault.protect(connection, text)?.value;
        }
        Ok::<_, Error>(())
    };
    let variables = match &mut content {
        Content::Project(project) => &mut project.variables,
        Content::Collection(collection) => &mut collection.variables,
        Content::Request(request) => {
            for (_, value) in secrets_of(&mut request.auth) {
                hide(value)?;
            }
            return object.set_content(content);
        }
    };
    for variable in variables {
        if secret_variables.contains(&(original, variable.name.clone())) {
            hide(&mut variable.value)?;
        }
    }
    object.set_content(content)
}
