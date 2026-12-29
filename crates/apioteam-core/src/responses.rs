//! Received responses. Bodies are split into chunks, so that their size is
//! not limited and any part can be read on its own.

use crate::domain::{HeaderEntry, Outcome, SentRequest, Timing};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;
use ts_rs::TS;
use uuid::Uuid;

pub const CHUNK_SIZE: usize = 256 * 1024;
const PAGE: usize = 10;

/// A response without its body.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct ResponseInfo {
    pub id: Uuid,
    pub request_id: Uuid,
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
    let body = if with_body {
        connection
            .execute("INSERT INTO body (state, chunk_size) VALUES ('writing', ?1)", [CHUNK_SIZE as i64])?;
        Some(connection.last_insert_rowid())
    } else {
        None
    };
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

/// Appends chunks. All but the last chunk of a body have the full size.
pub fn append(connection: &Connection, body: i64, first: i64, data: &[u8]) -> Result<()> {
    let mut statement = connection
        .prepare_cached("INSERT INTO body_chunk (body_id, seq, codec, data) VALUES (?1, ?2, ?3, ?4)")?;
    for (seq, chunk) in (first..).zip(data.chunks(CHUNK_SIZE)) {
        let packed = zstd::bulk::compress(chunk, 1)?;
        let (codec, stored) = if packed.len() < chunk.len() { (1, &packed[..]) } else { (0, chunk) };
        statement.execute(params![body, seq, codec, stored])?;
    }
    connection.execute("UPDATE body SET size = size + ?2 WHERE id = ?1", params![body, data.len() as i64])?;
    Ok(())
}

/// Records how receiving ended.
pub fn finish(connection: &Connection, info: &ResponseInfo, body: i64, hash: &str) -> Result<()> {
    let state = if info.outcome == Outcome::Completed { "complete" } else { "partial" };
    connection.execute("UPDATE body SET state = ?2, hash = ?3 WHERE id = ?1", params![body, state, hash])?;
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
    r.content_type, r.wire_size, coalesce(b.size, 0), r.timing, r.received_at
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
        "SELECT {COLUMNS} WHERE r.request_id = ?1 AND (r.received_at, r.id) < (?2, ?3)
         ORDER BY r.received_at DESC, r.id DESC LIMIT ?4"
    ))?;
    let rows = statement.query_map(params![request.to_string(), time, id, PAGE as i64 + 1], read)?;
    let mut responses = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let more = responses.len() > PAGE;
    responses.truncate(PAGE);
    Ok(HistoryPage { responses, more })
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
    let chunk = CHUNK_SIZE as u64;
    let end = offset.saturating_add(length as u64);
    let mut data = Vec::new();
    each_chunk(connection, id, (offset / chunk) as i64, end.div_ceil(chunk) as i64, |part| {
        data.extend_from_slice(part);
        Ok(())
    })?;
    data.drain(..data.len().min((offset % chunk) as usize));
    data.truncate(length);
    Ok(data)
}

/// Writes a whole body, a chunk at a time.
pub fn write_body(connection: &Connection, id: Uuid, target: &mut impl Write) -> Result<()> {
    each_chunk(connection, id, 0, i64::MAX, |part| Ok(target.write_all(part)?))
}

/// Writes a body to a file.
pub fn save_body(connection: &Connection, id: Uuid, path: &Path) -> Result<()> {
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    write_body(connection, id, &mut file)?;
    file.into_inner().map_err(std::io::IntoInnerError::into_error)?.sync_all()?;
    Ok(())
}

fn each_chunk(
    connection: &Connection,
    id: Uuid,
    from: i64,
    to: i64,
    mut visit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut statement = connection.prepare_cached(
        "SELECT c.codec, c.data FROM response r JOIN body_chunk c ON c.body_id = r.body_id
         WHERE r.id = ?1 AND c.seq >= ?2 AND c.seq < ?3 ORDER BY c.seq",
    )?;
    let mut rows = statement.query(params![id.to_string(), from, to])?;
    while let Some(row) = rows.next()? {
        let stored = row.get_ref(1)?.as_blob().map_err(rusqlite::Error::from)?;
        match row.get::<_, i64>(0)? {
            0 => visit(stored)?,
            _ => visit(&zstd::bulk::decompress(stored, CHUNK_SIZE)?)?,
        }
    }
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
