//! SQLite access: one writer thread, a few readers, migrations and relocation.

mod backup;
pub mod location;
mod migrate;

use crate::{Error, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;
use tokio::sync::oneshot;
use uuid::Uuid;

const MAX_IDLE_READERS: usize = 4;

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// What [`Database::open`] may do if the file does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IfMissing {
    Create,
    Fail,
}

/// An open database. Dropping it finishes queued writes and closes the file.
pub struct Database {
    path: PathBuf,
    client_id: Uuid,
    recovered: bool,
    readers: Arc<Mutex<Vec<Connection>>>,
    jobs: Option<mpsc::Sender<Job>>,
    writer: Option<JoinHandle<()>>,
    /// Held for as long as the database is open; released last.
    instance_lock: File,
}

impl Database {
    /// Opens the database and brings its schema up to date. Blocking.
    pub fn open(path: &Path, if_missing: IfMissing) -> Result<Self> {
        if location::is_network_path(path) {
            return Err(Error::NetworkLocation(path.into()));
        }
        if !path.exists() {
            if if_missing == IfMissing::Fail {
                return Err(Error::DatabaseMissing(path.into()));
            }
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
        }
        let instance_lock = lock_instance(path)?;

        // SQLite removes the WAL on a clean shutdown.
        let recovered = with_suffix(path, "-wal").metadata().is_ok_and(|wal| wal.len() > 0);

        let mut connection = Connection::open(path)?;
        migrate::check_file(&connection, path)?;
        configure(&connection)?;
        migrate::run(&mut connection, path, migrate::MIGRATIONS)?;
        connection.execute("UPDATE body SET state = 'partial' WHERE state = 'writing'", [])?;
        let client_id = client_id(&mut connection)?;

        let (jobs, queue) = mpsc::channel::<Job>();
        let writer = std::thread::Builder::new().name("database-writer".into()).spawn(move || {
            for job in queue {
                job(&mut connection);
            }
        })?;

        Ok(Self {
            path: path.into(),
            client_id,
            recovered,
            readers: Arc::default(),
            jobs: Some(jobs),
            writer: Some(writer),
            instance_lock,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Random identifier of this installation, used for `updated_by`.
    pub fn client_id(&self) -> Uuid {
        self.client_id
    }

    /// True if the application did not shut down cleanly last time.
    pub fn recovered(&self) -> bool {
        self.recovered
    }

    /// Runs `work` in a transaction on the writer thread. It is committed only
    /// if `work` succeeds, and is durable once this returns.
    pub async fn write<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        self.on_writer(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let value = work(&transaction)?;
            transaction.commit()?;
            Ok(value)
        })
        .await
    }

    /// Runs `work` on a read-only connection without blocking writes.
    pub async fn read<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        let path = self.path.clone();
        let readers = Arc::clone(&self.readers);
        let task = move || {
            let idle = readers.lock().unwrap_or_else(PoisonError::into_inner).pop();
            let connection = match idle {
                Some(connection) => connection,
                None => open_reader(&path)?,
            };
            let value = work(&connection);
            let mut readers = readers.lock().unwrap_or_else(PoisonError::into_inner);
            if readers.len() < MAX_IDLE_READERS {
                readers.push(connection);
            }
            value
        };
        tokio::task::spawn_blocking(task).await.map_err(|_| Error::Panicked)?
    }

    /// Moves everything from the write-ahead log into the database file.
    pub async fn checkpoint(&self) -> Result<()> {
        self.on_writer(|connection| {
            connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
            Ok(())
        })
        .await
    }

    /// Gives unused space back to the disk. Needs room for a second copy meanwhile.
    pub async fn compact(&self) -> Result<()> {
        let needed = 2 * std::fs::metadata(&self.path)?.len();
        let available = location::available_space(&self.path)?;
        if available < needed {
            return Err(Error::NotEnoughSpace { needed, available });
        }
        self.on_writer(|connection| Ok(connection.execute_batch("VACUUM")?)).await?;
        self.checkpoint().await
    }

    /// Looks for damage. `None` means that everything is fine.
    pub async fn check(&self) -> Result<Option<String>> {
        self.read(|connection| {
            let result: String = connection.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
            Ok((result != "ok").then_some(result))
        })
        .await
    }

    /// Creates a verified copy. `target` must not exist.
    pub async fn copy_to(&self, target: PathBuf) -> Result<()> {
        self.on_writer(move |connection| backup::verified_copy(connection, &target)).await
    }

    pub async fn setting<T: DeserializeOwned + Send + 'static>(
        &self,
        key: &'static str,
    ) -> Result<Option<T>> {
        self.read(move |connection| {
            let json: Option<String> = connection
                .query_row("SELECT value FROM setting WHERE key = ?1", [key], |row| row.get(0))
                .optional()?;
            Ok(json.map(|json| serde_json::from_str(&json)).transpose()?)
        })
        .await
    }

    pub async fn set_setting<T: Serialize>(&self, key: &'static str, value: &T) -> Result<()> {
        let json = serde_json::to_string(value)?;
        self.write(move |transaction| store_setting(transaction, key, &json)).await
    }

    async fn on_writer<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let (reply, answer) = oneshot::channel();
        let job: Job = Box::new(move |connection| {
            // A panic rolls the transaction back while unwinding; the thread lives on.
            let result = catch_unwind(AssertUnwindSafe(|| work(connection)));
            let _ = reply.send(result.unwrap_or(Err(Error::Panicked)));
        });
        self.jobs.as_ref().ok_or(Error::DatabaseClosed)?.send(job).map_err(|_| Error::DatabaseClosed)?;
        answer.await.map_err(|_| Error::DatabaseClosed)?
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        // The last connection to close checkpoints and removes the WAL. That has
        // to be the writer, because readers are not allowed to write.
        self.readers.lock().unwrap_or_else(PoisonError::into_inner).clear();
        drop(self.jobs.take());
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        // Closing the file is not enough while a process that was just started still has it.
        let _ = self.instance_lock.unlock();
    }
}

fn configure(connection: &Connection) -> Result<()> {
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "FULL")?;
    connection.pragma_update(None, "foreign_keys", true)?;
    // Text that was replaced by a secret must not stay behind in unused space.
    connection.execute_batch("PRAGMA secure_delete = FAST")?;
    Ok(())
}

/// An empty database in memory, for simulations.
#[cfg(test)]
pub(crate) fn in_memory() -> Connection {
    let mut connection = Connection::open_in_memory().unwrap();
    connection.pragma_update(None, "foreign_keys", true).unwrap();
    connection.set_prepared_statement_cache_capacity(256);
    migrate::run(&mut connection, Path::new("memory"), migrate::MIGRATIONS).unwrap();
    connection
}

pub fn open_reader(path: &Path) -> Result<Connection> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    connection.pragma_update(None, "query_only", true)?;
    Ok(connection)
}

/// Deletes a database that this process created and closed.
pub(crate) fn remove_files(path: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal", "-instance"] {
        let _ = std::fs::remove_file(with_suffix(path, suffix));
    }
}

/// Keeps a second process from using the same database.
fn lock_instance(path: &Path) -> Result<File> {
    let file =
        File::options().create(true).truncate(false).write(true).open(with_suffix(path, "-instance"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::DatabaseInUse(path.into())),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

fn client_id(connection: &mut Connection) -> Result<Uuid> {
    const KEY: &str = "client_id";
    let transaction = connection.transaction()?;
    let stored: Option<String> = transaction
        .query_row("SELECT value FROM setting WHERE key = ?1", [KEY], |row| row.get(0))
        .optional()?;
    if let Some(json) = stored {
        return Ok(serde_json::from_str(&json)?);
    }
    let id = Uuid::new_v4();
    store_setting(&transaction, KEY, &serde_json::to_string(&id)?)?;
    transaction.commit()?;
    Ok(id)
}

fn store_setting(connection: &Connection, key: &str, json: &str) -> Result<()> {
    connection.execute(
        "INSERT INTO setting (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, json],
    )?;
    Ok(())
}

/// `data.db` + `-wal` → `data.db-wal`
pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn failed_and_panicking_writes_leave_nothing_behind() {
        let folder = tempdir().unwrap();
        let db = Database::open(&folder.path().join("a.db"), IfMissing::Create).unwrap();
        let failed: Result<()> = db
            .write(|t| {
                store_setting(t, "x", "1")?;
                Err(Error::DatabaseClosed)
            })
            .await;
        assert!(failed.is_err());
        let panicked: Result<()> = db
            .write(|t| {
                store_setting(t, "x", "1")?;
                panic!("expected in this test")
            })
            .await;
        assert!(matches!(panicked, Err(Error::Panicked)));
        assert_eq!(db.setting::<i32>("x").await.unwrap(), None);
        db.set_setting("x", &2).await.unwrap();
        assert_eq!(db.setting::<i32>("x").await.unwrap(), Some(2));
    }

    #[tokio::test]
    async fn readers_cannot_write() {
        let folder = tempdir().unwrap();
        let db = Database::open(&folder.path().join("a.db"), IfMissing::Create).unwrap();
        assert!(db.read(|c| store_setting(c, "x", "1")).await.is_err());
    }

    #[tokio::test]
    async fn reopening_keeps_the_client_id_and_is_not_a_recovery() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("a.db");
        let db = Database::open(&path, IfMissing::Create).unwrap();
        let id = db.client_id();
        db.setting::<i32>("x").await.unwrap();
        drop(db);
        let db = Database::open(&path, IfMissing::Fail).unwrap();
        assert_eq!(db.client_id(), id);
        assert!(!db.recovered());
        assert_eq!(db.check().await.unwrap(), None);
    }

    #[test]
    fn a_program_that_is_being_started_does_not_keep_the_lock() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.db");
        let database = Database::open(&path, IfMissing::Create).unwrap();
        // For a moment, a new process has everything that its parent has open.
        let _inherited = database.instance_lock.try_clone().unwrap();
        drop(database);
        Database::open(&path, IfMissing::Fail).unwrap();
    }

    #[test]
    fn a_missing_database_is_not_silently_replaced() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("a.db");
        assert!(matches!(Database::open(&path, IfMissing::Fail), Err(Error::DatabaseMissing(_))));
        assert!(!path.exists());
    }

    #[test]
    fn the_same_database_cannot_be_opened_twice() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("a.db");
        let _first = Database::open(&path, IfMissing::Create).unwrap();
        assert!(matches!(Database::open(&path, IfMissing::Create), Err(Error::DatabaseInUse(_))));
    }

    #[tokio::test]
    async fn unfinished_bodies_become_partial() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("a.db");
        let db = Database::open(&path, IfMissing::Create).unwrap();
        db.write(|t| Ok(t.execute("INSERT INTO body (state, chunk_size) VALUES ('writing', 1)", [])?))
            .await
            .unwrap();
        drop(db);
        let db = Database::open(&path, IfMissing::Fail).unwrap();
        let state: String =
            db.read(|c| Ok(c.query_row("SELECT state FROM body", [], |r| r.get(0))?)).await.unwrap();
        assert_eq!(state, "partial");
    }
}
