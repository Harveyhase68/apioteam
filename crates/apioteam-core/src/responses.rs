//! Received responses.

use crate::domain::{HeaderEntry, Outcome, Response, SentRequest, Timing, to_millis};
use crate::{Error, Result, bodies};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;
use ts_rs::TS;
use uuid::Uuid;

const PAGE: usize = 10;

/// A response without its body.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct ResponseInfo {
    pub id: Uuid,
    pub request_id: Uuid,
    /// Set for responses the user keeps; the others are the history.
    pub name: Option<String>,
    pub outcome: Outcome,
    pub error: Option<String>,
    pub status: Option<u16>,
    pub http_version: Option<String>,
    pub sent: SentRequest,
    pub headers: Vec<HeaderEntry>,
    pub content_type: Option<String>,
    /// Transferred bytes of the body, usually compressed.
    #[ts(type = "number")]
    pub wire_size: i64,
    #[ts(type = "number")]
    pub body_size: i64,
    pub timing: Timing,
    /// Milliseconds since 1970.
    #[ts(type = "number")]
    pub received_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct HistoryPage {
    pub responses: Vec<ResponseInfo>,
    pub more: bool,
}

/// Continues a history after this entry.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct HistoryPosition {
    #[ts(type = "number")]
    pub received_at: i64,
    pub id: Uuid,
}

/// Stores a response, at first without a body. Returns the ID for its body.
pub fn insert(connection: &Connection, info: &ResponseInfo, with_body: bool) -> Result<Option<i64>> {
    let body = with_body.then(|| bodies::create(connection)).transpose()?;
    connection.execute(
        "INSERT INTO response (id, request_id, kind, outcome, error, status, http_version, sent, headers,
                               content_type, wire_size, body_size, body_id, duration_us, timing, received_at)
         VALUES (?1, ?2, 'history', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            info.id.to_string(),
            info.request_id.to_string(),
            outcome_name(info.outcome),
            info.error,
            info.status,
            info.http_version,
            serde_json::to_string(&info.sent)?,
            serde_json::to_string(&info.headers)?,
            info.content_type,
            info.wire_size,
            info.body_size,
            body,
            info.timing.total_us as i64,
            serde_json::to_string(&info.timing)?,
            info.received_at,
        ],
    )?;
    Ok(body)
}

/// Adds a response that was received elsewhere.
pub(crate) fn insert_received(connection: &Connection, response: &Response, body: Option<i64>) -> Result<()> {
    let info = ResponseInfo {
        id: response.id,
        request_id: response.request_id,
        name: response.name.clone(),
        outcome: response.outcome,
        error: response.error.clone(),
        status: response.status,
        http_version: response.http_version.clone(),
        sent: response.sent.clone(),
        headers: response.headers.clone(),
        content_type: response.content_type.clone(),
        wire_size: response.wire_size as i64,
        body_size: response.body.as_ref().map_or(0, |body| body.size as i64),
        timing: response.timing.clone(),
        received_at: to_millis(response.received_at),
    };
    insert(connection, &info, false)?;
    connection.execute(
        "UPDATE response SET body_id = ?2, body_hash = ?3 WHERE id = ?1",
        params![info.id.to_string(), body, response.body.as_ref().map(|body| &body.hash)],
    )?;
    if let Some(name) = &info.name {
        set_name(connection, info.id, Some(name))?;
    }
    Ok(())
}

/// Records how receiving ended.
pub fn finish(connection: &Connection, info: &ResponseInfo, body: i64, hash: &str) -> Result<()> {
    bodies::finish(connection, body, info.outcome == Outcome::Completed, hash)?;
    connection.execute(
        "UPDATE response SET outcome = ?2, error = ?3, wire_size = ?4, body_size = ?5, body_hash = ?6,
                             duration_us = ?7, timing = ?8 WHERE id = ?1",
        params![
            info.id.to_string(),
            outcome_name(info.outcome),
            info.error,
            info.wire_size,
            info.body_size,
            hash,
            info.timing.total_us as i64,
            serde_json::to_string(&info.timing)?,
        ],
    )?;
    Ok(())
}

const COLUMNS: &str = "r.id, r.request_id, r.outcome, r.error, r.status, r.http_version, r.sent, r.headers,
    r.content_type, r.wire_size, coalesce(b.size, 0), r.timing, r.received_at, r.name
    FROM response r LEFT JOIN body b ON b.id = r.body_id";

/// Newest first, a page at a time.
pub fn history(
    connection: &Connection,
    request: Uuid,
    after: Option<HistoryPosition>,
) -> Result<HistoryPage> {
    let (time, id) =
        after.map_or((i64::MAX, String::new()), |after| (after.received_at, after.id.to_string()));
    let mut statement = connection.prepare_cached(&format!(
        "SELECT {COLUMNS} WHERE r.request_id = ?1 AND r.kind = 'history' AND (r.received_at, r.id) < (?2, ?3)
         ORDER BY r.received_at DESC, r.id DESC LIMIT ?4"
    ))?;
    let rows = statement.query_map(params![request.to_string(), time, id, PAGE as i64 + 1], read)?;
    let mut responses = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let more = responses.len() > PAGE;
    responses.truncate(PAGE);
    Ok(HistoryPage { responses, more })
}

/// The responses the user keeps, by name.
pub fn saved(connection: &Connection, request: Uuid) -> Result<Vec<ResponseInfo>> {
    let mut statement = connection.prepare_cached(&format!(
        "SELECT {COLUMNS} WHERE r.request_id = ?1 AND r.kind = 'saved' ORDER BY r.name COLLATE NOCASE, r.id"
    ))?;
    Ok(statement.query_map([request.to_string()], read)?.collect::<rusqlite::Result<_>>()?)
}

/// Keeps a response under a name. Without one, it returns to the history.
pub fn set_name(connection: &Connection, id: Uuid, name: Option<&str>) -> Result<ResponseInfo> {
    let name = name.map(str::trim);
    if name == Some("") {
        return Err(Error::NameMissing);
    }
    let kind = if name.is_some() { "saved" } else { "history" };
    connection.execute(
        "UPDATE response SET kind = ?2, name = ?3 WHERE id = ?1",
        params![id.to_string(), kind, name],
    )?;
    get(connection, id)
}

/// What takes up space in the database.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "app.ts")]
pub struct Storage {
    /// Size of the database file.
    #[ts(type = "number")]
    pub file_size: i64,
    /// Space in the file that nothing uses any more.
    #[ts(type = "number")]
    pub free: i64,
    #[ts(type = "number")]
    pub history_count: i64,
    #[ts(type = "number")]
    pub history_size: i64,
    #[ts(type = "number")]
    pub saved_count: i64,
    #[ts(type = "number")]
    pub saved_size: i64,
    #[ts(type = "number")]
    pub files_size: i64,
}

pub fn storage(connection: &Connection) -> Result<Storage> {
    let number = |sql: &str| connection.query_row(sql, [], |row| row.get::<_, i64>(0));
    let page = number("PRAGMA page_size")?;
    let responses = |kind: &str| {
        connection.query_row(
            "SELECT count(*), coalesce(sum(b.size), 0) FROM response r LEFT JOIN body b ON b.id = r.body_id
             WHERE r.kind = ?1",
            [kind],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    };
    let (history_count, history_size) = responses("history")?;
    let (saved_count, saved_size) = responses("saved")?;
    Ok(Storage {
        file_size: number("PRAGMA page_count")? * page,
        free: number("PRAGMA freelist_count")? * page,
        history_count,
        history_size,
        saved_count,
        saved_size,
        files_size: number(
            "SELECT coalesce(sum(size), 0) FROM body WHERE id IN (SELECT body_id FROM request_asset)",
        )?,
    })
}

/// Removes history entries of all requests that are older than `before`.
pub fn delete_older(connection: &Connection, before: i64) -> Result<()> {
    connection.execute("DELETE FROM response WHERE kind = 'history' AND received_at < ?1", [before])?;
    Ok(())
}

pub fn get(connection: &Connection, id: Uuid) -> Result<ResponseInfo> {
    let sql = format!("SELECT {COLUMNS} WHERE r.id = ?1");
    connection.query_row(&sql, [id.to_string()], read).optional()?.ok_or(Error::NotFound)
}

/// History entries are local and are removed for good.
pub fn delete(connection: &Connection, id: Uuid) -> Result<()> {
    connection.execute("DELETE FROM response WHERE id = ?1", [id.to_string()])?;
    Ok(())
}

pub fn clear_history(connection: &Connection, request: Uuid) -> Result<()> {
    connection
        .execute("DELETE FROM response WHERE request_id = ?1 AND kind = 'history'", [request.to_string()])?;
    Ok(())
}

/// Part of a body. Returns less at its end.
pub fn read_body(connection: &Connection, id: Uuid, offset: u64, length: usize) -> Result<Vec<u8>> {
    body_id(connection, id)?.map_or(Ok(Vec::new()), |body| bodies::read(connection, body, offset, length))
}

/// Writes a whole body, a chunk at a time.
pub fn write_body(connection: &Connection, id: Uuid, target: &mut impl Write) -> Result<()> {
    body_id(connection, id)?.map_or(Ok(()), |body| bodies::write(connection, body, target))
}

pub(crate) fn body_id(connection: &Connection, id: Uuid) -> Result<Option<i64>> {
    let mut statement = connection.prepare_cached("SELECT body_id FROM response WHERE id = ?1")?;
    statement.query_row([id.to_string()], |row| row.get(0)).optional()?.ok_or(Error::NotFound)
}

/// Writes a body to a file.
pub fn save_body(connection: &Connection, id: Uuid, path: &Path) -> Result<()> {
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    write_body(connection, id, &mut file)?;
    file.into_inner().map_err(std::io::IntoInnerError::into_error)?.sync_all()?;
    Ok(())
}

fn read(row: &Row<'_>) -> rusqlite::Result<ResponseInfo> {
    Ok(ResponseInfo {
        id: json(row, 0, true)?,
        request_id: json(row, 1, true)?,
        outcome: json(row, 2, true)?,
        error: row.get(3)?,
        status: row.get(4)?,
        http_version: row.get(5)?,
        sent: json(row, 6, false)?,
        headers: json(row, 7, false)?,
        content_type: row.get(8)?,
        wire_size: row.get(9)?,
        body_size: row.get(10)?,
        timing: json(row, 11, false)?,
        received_at: row.get(12)?,
        name: row.get(13)?,
    })
}

/// Reads JSON, or plain text that has the form of a JSON string.
fn json<T: serde::de::DeserializeOwned>(row: &Row<'_>, index: usize, plain: bool) -> rusqlite::Result<T> {
    let text: String = row.get(index)?;
    let value = if plain { serde_json::from_value(text.into()) } else { serde_json::from_str(&text) };
    value.map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, error.into())
    })
}

fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Completed => "completed",
        Outcome::Partial => "partial",
        Outcome::Cancelled => "cancelled",
        Outcome::Failed => "failed",
    }
}
