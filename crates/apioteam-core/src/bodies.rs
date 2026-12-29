//! Large contents in the database: response bodies and files of requests.
//! They are split into chunks, so that their size is not limited and any part
//! can be read on its own.

use crate::Result;
use rusqlite::{Connection, params};
use std::io::Write;

pub const CHUNK_SIZE: usize = 256 * 1024;

/// Starts an empty body.
pub fn create(connection: &Connection) -> Result<i64> {
    connection.execute("INSERT INTO body (state, chunk_size) VALUES ('writing', ?1)", [CHUNK_SIZE as i64])?;
    Ok(connection.last_insert_rowid())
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

pub fn finish(connection: &Connection, body: i64, complete: bool, hash: &str) -> Result<()> {
    let state = if complete { "complete" } else { "partial" };
    connection.execute("UPDATE body SET state = ?2, hash = ?3 WHERE id = ?1", params![body, state, hash])?;
    Ok(())
}

pub fn hash_text(hasher: &blake3::Hasher) -> String {
    format!("blake3:{}", hasher.finalize())
}

/// Part of a body. Returns less at its end.
pub fn read(connection: &Connection, body: i64, offset: u64, length: usize) -> Result<Vec<u8>> {
    let chunk = CHUNK_SIZE as u64;
    let end = offset.saturating_add(length as u64);
    let mut data = Vec::new();
    each_chunk(connection, body, (offset / chunk) as i64, end.div_ceil(chunk) as i64, |part| {
        data.extend_from_slice(part);
        Ok(())
    })?;
    data.drain(..data.len().min((offset % chunk) as usize));
    data.truncate(length);
    Ok(data)
}

/// Writes a whole body, a chunk at a time.
pub fn write(connection: &Connection, body: i64, target: &mut impl Write) -> Result<()> {
    each_chunk(connection, body, 0, i64::MAX, |part| Ok(target.write_all(part)?))
}

fn each_chunk(
    connection: &Connection,
    body: i64,
    from: i64,
    to: i64,
    mut visit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut statement = connection.prepare_cached(
        "SELECT codec, data FROM body_chunk WHERE body_id = ?1 AND seq >= ?2 AND seq < ?3 ORDER BY seq",
    )?;
    let mut rows = statement.query(params![body, from, to])?;
    while let Some(row) = rows.next()? {
        let stored = row.get_ref(1)?.as_blob().map_err(rusqlite::Error::from)?;
        match row.get::<_, i64>(0)? {
            0 => visit(stored)?,
            _ => visit(&zstd::bulk::decompress(stored, CHUNK_SIZE)?)?,
        }
    }
    Ok(())
}

/// Removes a body that nothing refers to; otherwise it stays.
pub fn remove(connection: &Connection, body: i64) -> Result<()> {
    connection.execute(
        "DELETE FROM body WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM response WHERE body_id = ?1)
         AND NOT EXISTS (SELECT 1 FROM request_asset WHERE body_id = ?1)",
        [body],
    )?;
    Ok(())
}

/// Called when a database is opened: a crash can leave unfinished ones.
pub fn remove_unused(connection: &Connection) -> Result<()> {
    connection.execute(
        "DELETE FROM body WHERE NOT EXISTS (SELECT 1 FROM response WHERE body_id = body.id)
         AND NOT EXISTS (SELECT 1 FROM request_asset WHERE body_id = body.id)",
        [],
    )?;
    Ok(())
}
