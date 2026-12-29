use super::location;
use crate::{Error, Result};
use rusqlite::{Connection, backup::Backup};
use std::path::Path;
use std::time::Duration;

/// Copies the database and compares the copy with the original. An incomplete
/// copy is removed again; an existing file is never touched.
pub fn verified_copy(source: &Connection, target: &Path) -> Result<()> {
    // Reserves the name, so that nothing can be overwritten.
    match std::fs::File::create_new(target) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(Error::TargetExists(target.into()));
        }
        Err(error) => return Err(error.into()),
    }
    let result = copy_and_verify(source, target);
    if result.is_err() {
        super::remove_files(target);
    }
    result
}

fn copy_and_verify(source: &Connection, target: &Path) -> Result<()> {
    let pages: i64 = source.pragma_query_value(None, "page_count", |row| row.get(0))?;
    let page_size: i64 = source.pragma_query_value(None, "page_size", |row| row.get(0))?;
    let needed = (pages * page_size).unsigned_abs();
    let available = location::available_space(target)?;
    if available < needed {
        return Err(Error::NotEnoughSpace { needed, available });
    }

    let mut copy = Connection::open(target)?;
    Backup::new(source, &mut copy)?.run_to_completion(1024, Duration::ZERO, None)?;

    let integrity: String = copy.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(Error::CopyDamaged(integrity));
    }
    if row_counts(source)? != row_counts(&copy)? {
        return Err(Error::CopyDamaged("the number of rows differs".into()));
    }
    copy.close().map_err(|(_, error)| error)?;
    Ok(())
}

fn row_counts(connection: &Connection) -> Result<Vec<(String, i64)>> {
    let mut statement =
        connection.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")?;
    let names = statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    names
        .into_iter()
        .map(|name| {
            let quoted = name.replace('"', "\"\"");
            let count =
                connection.query_row(&format!("SELECT count(*) FROM \"{quoted}\""), [], |r| r.get(0))?;
            Ok((name, count))
        })
        .collect()
}
