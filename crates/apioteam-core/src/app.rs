//! The running application: opens, moves and closes the database.

use crate::db::{Database, IfMissing, location, location::Paths, remove_files};
use crate::http::Http;
use crate::library;
use crate::preferences::Preferences;
use crate::secrets::{self, KeyStore, SystemKeys, Vault};
use crate::{Error, Result, files};
use rusqlite::{Connection, Transaction};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{RwLock, RwLockReadGuard};
use ts_rs::TS;
use uuid::Uuid;

const PREFERENCES: &str = "preferences";

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "app.ts")]
pub struct DatabaseInfo {
    pub path: String,
    /// The application was not closed properly last time.
    pub recovered: bool,
    /// Service that synchronizes this folder and could damage the database.
    pub synced_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "app.ts")]
pub struct MovedDatabase {
    pub database: DatabaseInfo,
    /// The previous file. It is no longer used and can be deleted.
    pub old_path: String,
}

pub struct App {
    pub(crate) http: Http,
    vault: Arc<Vault>,
    paths: Paths,
    database: RwLock<Option<Database>>,
    /// Only one synchronization runs at a time.
    pub(crate) synchronizing: tokio::sync::Mutex<()>,
}

impl App {
    pub fn new(paths: Paths) -> Arc<Self> {
        Self::with_keys(paths, Box::new(SystemKeys))
    }

    pub fn with_keys(paths: Paths, keys: Box<dyn KeyStore>) -> Arc<Self> {
        let vault = Arc::new(Vault::new(keys));
        Arc::new(Self {
            http: Http::default(),
            vault,
            paths,
            database: RwLock::new(None),
            synchronizing: Default::default(),
        })
    }

    pub fn vault(&self) -> Arc<Vault> {
        Arc::clone(&self.vault)
    }

    /// Opens the remembered database, or creates one on the first start.
    /// Does nothing if a database is already open.
    pub async fn open(&self) -> Result<DatabaseInfo> {
        let mut slot = self.database.write().await;
        if let Some(database) = &*slot {
            return Ok(info(database));
        }
        let (path, if_missing) = match self.paths.remembered_database()? {
            Some(path) => (path, IfMissing::Fail),
            None => (self.paths.default_database(), IfMissing::Create),
        };
        self.open_into(&mut slot, path, if_missing).await
    }

    /// Switches to another existing database file.
    pub async fn open_other(&self, path: PathBuf) -> Result<DatabaseInfo> {
        self.http.cancel_all();
        let mut slot = self.database.write().await;
        if slot.as_ref().is_some_and(|current| same_file(current.path(), &path)) {
            return Err(Error::DatabaseInUse(path));
        }
        self.open_into(&mut slot, path, IfMissing::Fail).await
    }

    /// Creates an empty database next to whatever is there already.
    pub async fn create_new(&self) -> Result<DatabaseInfo> {
        self.http.cancel_all();
        let mut slot = self.database.write().await;
        let first = self.paths.default_database();
        let path = std::iter::once(first)
            .chain((2..).map(|n| self.paths.data_dir.join(format!("apioteam-{n}.db"))))
            .find(|path| !path.exists())
            .ok_or(Error::DatabaseClosed)?;
        self.open_into(&mut slot, path, IfMissing::Create).await
    }

    /// Moves the database. The old file stays where it is; its path is returned.
    /// If anything fails, the old database remains in use.
    pub async fn relocate(&self, target: PathBuf) -> Result<MovedDatabase> {
        if location::is_network_path(&target) {
            return Err(Error::NetworkLocation(target));
        }
        // Waits for running operations and holds back new ones.
        self.http.cancel_all();
        let mut slot = self.database.write().await;
        let current = slot.as_ref().ok_or(Error::DatabaseClosed)?;
        let old_path = current.path().display().to_string();
        current.copy_to(target.clone()).await?;
        match self.open_into(&mut slot, target.clone(), IfMissing::Fail).await {
            Ok(database) => Ok(MovedDatabase { database, old_path }),
            Err(error) => {
                // Our own copy, which nothing uses.
                remove_files(&target);
                Err(error)
            }
        }
    }

    /// Finishes pending writes and closes the database.
    pub async fn close(&self) {
        self.http.cancel_all();
        let database = self.database.write().await.take();
        let _ = tokio::task::spawn_blocking(move || drop(database)).await;
    }

    /// The open database. It cannot be moved or closed while the guard exists.
    pub async fn database(&self) -> Result<RwLockReadGuard<'_, Database>> {
        RwLockReadGuard::try_map(self.database.read().await, Option::as_ref)
            .map_err(|_| Error::DatabaseClosed)
    }

    /// Runs `work` in a transaction. It also receives the client ID.
    pub async fn write<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>, Uuid) -> Result<T> + Send + 'static,
    {
        let database = self.database().await?;
        let client_id = database.client_id();
        database.write(move |transaction| work(transaction, client_id)).await
    }

    pub async fn read<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        self.database().await?.read(work).await
    }

    pub async fn preferences(&self) -> Result<Preferences> {
        Ok(self.database().await?.setting(PREFERENCES).await?.unwrap_or_default())
    }

    pub async fn set_preferences(&self, preferences: Preferences) -> Result<()> {
        self.database().await?.set_setting(PREFERENCES, &preferences).await
    }

    /// Stops sending. What has arrived is kept.
    pub fn cancel_request(&self, id: Uuid) {
        self.http.cancel(id);
    }

    /// Opens a database and only then replaces the current one.
    async fn open_into(
        &self,
        slot: &mut Option<Database>,
        path: PathBuf,
        if_missing: IfMissing,
    ) -> Result<DatabaseInfo> {
        let path = std::path::absolute(path)?;
        let paths = self.paths.clone();
        let opened = tokio::task::spawn_blocking(move || {
            let database = Database::open(&path, if_missing)?;
            paths.remember_database(&path)?;
            Ok::<_, Error>(database)
        })
        .await
        .map_err(|_| Error::Panicked)??;
        opened
            .write(|transaction| {
                library::remove_expired(transaction)?;
                secrets::remove_unused(transaction)?;
                files::remove_unused(transaction)
            })
            .await?;
        let info = info(&opened);
        let previous = slot.replace(opened);
        let _ = tokio::task::spawn_blocking(move || drop(previous)).await;
        Ok(info)
    }
}

fn info(database: &Database) -> DatabaseInfo {
    DatabaseInfo {
        path: database.path().display().to_string(),
        recovered: database.recovered(),
        synced_by: location::synced_by(database.path()).map(Into::into),
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
