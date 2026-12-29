//! Files that are sent with requests. Small ones are copied into the database;
//! large ones stay where they are and are only linked.
//!
//! Like secrets, they never change: another file gets a new ID.

use crate::app::App;
use crate::bodies::{self, CHUNK_SIZE};
use crate::domain::{BlobRef, Body, FileRef, references};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use ts_rs::TS;
use uuid::Uuid;

/// Larger files are linked, unless the user wants a copy.
const COPY_LIMIT: u64 = 10 * 1024 * 1024;
const BATCH: usize = 16 * CHUNK_SIZE;

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct FileInfo {
    #[ts(type = "number")]
    pub size: u64,
    /// Where a linked file is; `None` for a copy in the database.
    pub path: Option<String>,
}

/// Where the bytes of a file are.
#[derive(Clone)]
pub struct Source {
    pub size: u64,
    pub place: Place,
}

#[derive(Clone)]
pub enum Place {
    Database(i64),
    Disk(PathBuf),
}

/// Adds a file to a request. `copy` decides where it is kept; by default its size does.
pub async fn add(app: &App, request: Uuid, path: PathBuf, copy: Option<bool>) -> Result<FileRef> {
    let path = std::path::absolute(path)?;
    let metadata = std::fs::metadata(&path)?;
    if !metadata.is_file() {
        return Err(Error::InvalidRequest(format!("{} is not a file.", path.display())));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let media_type = mime_guess::from_path(&path).first().map(|kind| kind.to_string());
    if copy.unwrap_or(metadata.len() <= COPY_LIMIT) {
        let file = std::fs::File::open(&path)?;
        return store(app, request, name, media_type, file).await;
    }
    let reference = FileRef { asset_id: Uuid::now_v7(), file_name: name, media_type, content: None };
    let (id, name) = (reference.asset_id, reference.file_name.clone());
    app.write(move |db, _| {
        db.execute(
            "INSERT INTO request_asset (id, request_id, file_name, link_path) VALUES (?1, ?2, ?3, ?4)",
            params![id.to_string(), request.to_string(), name, path.to_string_lossy()],
        )?;
        Ok(())
    })
    .await?;
    Ok(reference)
}

/// Copies what `source` delivers into the database, a batch at a time.
pub async fn store(
    app: &App,
    request: Uuid,
    file_name: String,
    media_type: Option<String>,
    mut source: impl Read + Send + 'static,
) -> Result<FileRef> {
    let (body, content) = store_body(app, move |send| send_all(&mut source, send)).await?;
    let reference = FileRef { asset_id: Uuid::now_v7(), file_name, media_type, content: Some(content) };
    let (id, name) = (reference.asset_id, reference.file_name.clone());
    app.write(move |db, _| add_stored(db, id, request, &name, body)).await?;
    Ok(reference)
}

type Deliver<'a> = &'a mut dyn FnMut(Vec<u8>) -> Result<()>;

/// Creates a body from what `read` delivers on another thread. Until something
/// refers to it, it belongs to the caller.
pub(crate) async fn store_body(
    app: &App,
    read: impl FnOnce(Deliver<'_>) -> Result<()> + Send + 'static,
) -> Result<(i64, BlobRef)> {
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<Vec<u8>>(2);
    let reader = tokio::task::spawn_blocking(move || {
        read(&mut |data| sender.blocking_send(data).map_err(|_| Error::DatabaseClosed))
    });
    let body = app.write(|db, _| bodies::create(db)).await?;
    let mut hasher = blake3::Hasher::new();
    let (mut size, mut chunks) = (0, 0);
    while let Some(data) = receiver.recv().await {
        hasher.update(&data);
        size += data.len() as u64;
        let first = chunks;
        chunks += data.len().div_ceil(CHUNK_SIZE) as i64;
        app.write(move |db, _| bodies::append(db, body, first, &data)).await?;
    }
    let hash = bodies::hash_text(&hasher);
    let content = BlobRef { hash: hash.clone(), size };
    match reader.await.map_err(|_| Error::Panicked)? {
        Ok(()) => app.write(move |db, _| bodies::finish(db, body, true, &hash)).await?,
        Err(error) => {
            app.write(move |db, _| bodies::remove(db, body)).await?;
            return Err(error);
        }
    }
    Ok((body, content))
}

/// Every batch but the last one is full, which [`bodies::append`] relies on.
pub(crate) fn send_all(source: &mut dyn Read, send: Deliver<'_>) -> Result<()> {
    loop {
        let mut data = Vec::with_capacity(BATCH);
        source.take(BATCH as u64).read_to_end(&mut data)?;
        if data.is_empty() {
            return Ok(());
        }
        send(data)?;
    }
}

fn add_stored(connection: &Connection, id: Uuid, request: Uuid, name: &str, body: i64) -> Result<()> {
    connection.execute(
        "INSERT INTO request_asset (id, request_id, file_name, body_id) VALUES (?1, ?2, ?3, ?4)",
        params![id.to_string(), request.to_string(), name, body],
    )?;
    Ok(())
}

/// Adds the content of a file that a request from elsewhere refers to.
pub(crate) fn attach(connection: &Connection, id: Uuid, request: Uuid, name: &str, body: i64) -> Result<()> {
    let known = connection
        .prepare_cached(
            "SELECT 1 WHERE EXISTS (SELECT 1 FROM request_asset WHERE id = ?1)
             OR NOT EXISTS (SELECT 1 FROM request WHERE id = ?2)",
        )?
        .exists([id.to_string(), request.to_string()])?;
    if known { Ok(()) } else { add_stored(connection, id, request, name, body) }
}

/// Connects the files of a request from elsewhere with contents in the
/// database, by hash. Returns whether references had to change, because their
/// IDs are used by another request or for something else.
pub(crate) fn adopt(
    connection: &Connection,
    request: Uuid,
    body: &mut Body,
    stored: &HashMap<String, i64>,
) -> Result<bool> {
    let mut changed = false;
    for file in body.files_mut().into_iter().filter(|file| !file.file_name.is_empty()) {
        let existing: Option<(String, Option<String>)> = connection
            .prepare_cached(
                "SELECT a.request_id, b.hash FROM request_asset a LEFT JOIN body b ON b.id = a.body_id
                 WHERE a.id = ?1",
            )?
            .query_row([file.asset_id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let hash = file.content.as_ref().map(|content| &content.hash);
        let usable = existing.as_ref().is_some_and(|(owner, content)| {
            *owner == request.to_string() && (hash.is_none() || content.as_ref() == hash)
        });
        if usable {
            continue;
        }
        if existing.is_some() {
            file.asset_id = Uuid::now_v7();
            changed = true;
        }
        if let Some(body) = hash.and_then(|hash| stored.get(hash)) {
            add_stored(connection, file.asset_id, request, &file.file_name, *body)?;
        }
    }
    Ok(changed)
}

/// `None` if this computer does not have the file.
pub fn source(connection: &Connection, id: Uuid) -> Result<Option<Source>> {
    let row: Option<(Option<i64>, Option<String>, Option<i64>)> = connection
        .prepare_cached(
            "SELECT a.body_id, a.link_path, b.size FROM request_asset a LEFT JOIN body b ON b.id = a.body_id
             WHERE a.id = ?1",
        )?
        .query_row([id.to_string()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()?;
    Ok(match row {
        Some((Some(body), _, size)) => {
            Some(Source { size: size.unwrap_or(0).unsigned_abs(), place: Place::Database(body) })
        }
        Some((None, Some(path), _)) => {
            let path = PathBuf::from(path);
            let metadata = std::fs::metadata(&path).ok().filter(std::fs::Metadata::is_file);
            metadata.map(|metadata| Source { size: metadata.len(), place: Place::Disk(path) })
        }
        _ => None,
    })
}

pub fn info(connection: &Connection, id: Uuid) -> Result<Option<FileInfo>> {
    Ok(source(connection, id)?.map(|source| FileInfo {
        size: source.size,
        path: match source.place {
            Place::Database(_) => None,
            Place::Disk(path) => Some(path.display().to_string()),
        },
    }))
}

/// Part of a file, for the HEX view.
pub fn read(connection: &Connection, id: Uuid, offset: u64, length: usize) -> Result<Vec<u8>> {
    let source = source(connection, id)?.ok_or(Error::NotFound)?;
    match source.place {
        Place::Database(body) => bodies::read(connection, body, offset, length),
        Place::Disk(path) => read_disk(&path, offset, length),
    }
}

fn read_disk(path: &Path, offset: u64, length: usize) -> Result<Vec<u8>> {
    use std::io::{Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut data = Vec::new();
    file.take(length as u64).read_to_end(&mut data)?;
    Ok(data)
}

/// Gives a copied request its own entries for the same contents. Returns the
/// old and new IDs.
pub fn copy(connection: &Connection, from: Uuid, to: Uuid) -> Result<Vec<(String, String)>> {
    let mut statement = connection.prepare_cached("SELECT id FROM request_asset WHERE request_id = ?1")?;
    let ids = statement
        .query_map([from.to_string()], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let mut pairs = Vec::new();
    for old in ids {
        let new = Uuid::now_v7().to_string();
        connection.execute(
            "INSERT INTO request_asset (id, request_id, file_name, body_id, link_path)
             SELECT ?2, ?3, file_name, body_id, link_path FROM request_asset WHERE id = ?1",
            params![old, new, to.to_string()],
        )?;
        pairs.push((old, new));
    }
    Ok(pairs)
}

/// Called when a database is opened, when no undo step can bring one back.
pub fn remove_unused(connection: &Connection) -> Result<()> {
    let any: bool = connection.query_row("SELECT EXISTS (SELECT 1 FROM request_asset)", [], |r| r.get(0))?;
    if any {
        let sql = format!("DELETE FROM request_asset WHERE id NOT IN ({})", references("asset_id"));
        connection.execute(&sql, [])?;
    }
    bodies::remove_unused(connection)
}
