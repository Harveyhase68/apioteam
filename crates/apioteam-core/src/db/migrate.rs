use super::{backup, with_suffix};
use crate::{Error, Result};
use rusqlite::{Connection, TransactionBehavior};
use std::path::Path;

/// Forward-only. Never edit a released migration; add a new one.
pub const MIGRATIONS: &[&str] = &[
    include_str!("../../migrations/0001_initial.sql"),
    include_str!("../../migrations/0002_tabs_for_all_kinds.sql"),
    include_str!("../../migrations/0003_synchronization.sql"),
];

/// "APIO", stored in the file header to recognise our databases.
const APPLICATION_ID: i32 = 0x4150_494F;

/// Refuses files of other applications before anything is written to them.
pub fn check_file(connection: &Connection, path: &Path) -> Result<()> {
    let not_ours = || Error::NotOurDatabase(path.into());
    let tables: i64 = match connection.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0)) {
        Err(error) if error.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase) => {
            return Err(not_ours());
        }
        result => result?,
    };
    let id: i32 = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    if tables > 0 && id != APPLICATION_ID {
        return Err(not_ours());
    }
    Ok(())
}

pub fn run(connection: &mut Connection, path: &Path, migrations: &[&str]) -> Result<()> {
    let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let current = version as usize;
    if current > migrations.len() {
        return Err(Error::DatabaseTooNew(path.into()));
    }
    if current > 0 && current < migrations.len() {
        let target = with_suffix(path, &format!(".before-v{}", migrations.len()));
        // A leftover from an interrupted attempt may be incomplete.
        if target.exists() {
            std::fs::remove_file(&target)?;
        }
        backup::verified_copy(connection, &target)?;
    }
    for (index, sql) in migrations.iter().enumerate().skip(current) {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(sql)?;
        transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
        transaction.pragma_update(None, "user_version", index as u32 + 1)?;
        transaction.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    const V1: &str = "CREATE TABLE a (x INTEGER) STRICT; INSERT INTO a VALUES (7);";

    fn version(connection: &Connection) -> u32 {
        connection.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap()
    }

    #[test]
    fn upgrades_in_steps_and_keeps_a_backup() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("a.db");
        let mut connection = Connection::open(&path).unwrap();
        run(&mut connection, &path, &[V1]).unwrap();
        run(&mut connection, &path, &[V1, "ALTER TABLE a ADD COLUMN y TEXT;"]).unwrap();
        assert_eq!(version(&connection), 2);
        let backup = Connection::open(folder.path().join("a.db.before-v2")).unwrap();
        assert_eq!(version(&backup), 1);
        assert_eq!(backup.query_row("SELECT x FROM a", [], |r| r.get::<_, i32>(0)).unwrap(), 7);
    }

    #[test]
    fn a_failing_migration_changes_nothing() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("a.db");
        let mut connection = Connection::open(&path).unwrap();
        run(&mut connection, &path, &[V1]).unwrap();
        assert!(run(&mut connection, &path, &[V1, "CREATE TABLE b (x); BROKEN;"]).is_err());
        assert_eq!(version(&connection), 1);
        assert!(connection.prepare("SELECT * FROM b").is_err());
    }

    #[test]
    fn newer_and_foreign_files_are_refused_unchanged() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("a.db");
        let mut connection = Connection::open(&path).unwrap();
        run(&mut connection, &path, &[V1, "SELECT 1;"]).unwrap();
        assert!(matches!(run(&mut connection, &path, &[V1]), Err(Error::DatabaseTooNew(_))));
        assert_eq!(version(&connection), 2);

        let foreign = folder.path().join("b.db");
        Connection::open(&foreign).unwrap().execute_batch("CREATE TABLE theirs (x);").unwrap();
        let text = folder.path().join("c.db");
        std::fs::write(&text, "just some text, long enough to not look empty".repeat(20)).unwrap();
        for file in [foreign, text] {
            let before = std::fs::read(&file).unwrap();
            let result = super::super::Database::open(&file, super::super::IfMissing::Fail);
            assert!(matches!(result, Err(Error::NotOurDatabase(_))));
            assert_eq!(std::fs::read(&file).unwrap(), before);
        }
    }
}
