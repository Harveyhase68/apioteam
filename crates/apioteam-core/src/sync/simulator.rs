//! Several clients, a shared remote, and everything that can go wrong. Checks
//! the guarantees of `docs/architecture/05-synchronization.md`.
//!
//! `SYNC_RUNS=100000 cargo test --release simulated` runs it at length, and
//! `SYNC_SEED=7` repeats one run and shows what happened. `SYNC_SERVICE=Copied`
//! only simulates that service.

use super::conflicts::{ConflictReason, Resolution, conflicts, resolve};
use super::engine::{Store, SyncReport, run};
use super::files::{Condition, FileProvider, FileStore, MANIFEST};
use super::provider::*;
use crate::db;
use crate::domain::{Content, ObjectKind, RequestContent};
use crate::library::{self, Action, Position};
use crate::{Error, Result};
use async_trait::async_trait;
use rusqlite::{Connection, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;
use time::OffsetDateTime;
use tokio::time::Instant;
use uuid::Uuid;

type R<T> = super::provider::Result<T>;

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit.max(1) as u64) as usize
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn pick<T: Clone>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.below(items.len())].clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Service {
    /// Like GitHub and GitLab.
    Atomic,
    /// Like a NAS or OneDrive.
    Exclusive,
    /// Like Google Drive: two clients can write at the same time.
    BestEffort,
    /// A folder on every computer, which a program like Dropbox keeps in step.
    Copied,
}

/// What such a program does. Every client has its own folder.
#[derive(Default)]
struct Copier {
    server: BTreeMap<RepoPath, (u64, Vec<u8>)>,
    counter: u64,
    /// By client: the versions on the server and in the folder that belong together.
    seen: Vec<BTreeMap<RepoPath, (u64, Version)>>,
}

impl Copier {
    /// Returns whether there was something to do.
    fn step(&mut self, index: usize, folder: &mut Remote, path: &RepoPath) -> bool {
        let here = folder.files.get(path).cloned();
        let there = self.server.get(path).cloned();
        let seen = self.seen[index].get(path).cloned();
        let here_changed = here.as_ref().map(|(version, _)| version) != seen.as_ref().map(|(_, v)| v);
        let there_changed = there.as_ref().map(|(number, _)| number) != seen.as_ref().map(|(n, _)| n);
        if !here_changed && !there_changed {
            return false;
        }
        self.counter += 1;
        match (here, there) {
            (None, None) => {
                self.seen[index].remove(path);
            }
            (Some((version, bytes)), Some((number, other))) if bytes == other => {
                self.seen[index].insert(path.clone(), (number, version));
            }
            (Some((version, bytes)), _) if !there_changed => {
                self.server.insert(path.clone(), (self.counter, bytes));
                self.seen[index].insert(path.clone(), (self.counter, version));
            }
            // Changed here, deleted there: the change stays.
            (Some((version, bytes)), None) if here_changed => {
                self.server.insert(path.clone(), (self.counter, bytes));
                self.seen[index].insert(path.clone(), (self.counter, version));
            }
            (None, Some(_)) if !there_changed => {
                self.server.remove(path);
                self.seen[index].remove(path);
            }
            (Some(_), None) => {
                folder.files.remove(path);
                self.seen[index].remove(path);
            }
            (here, Some((number, bytes))) => {
                if let Some((_, ours)) = here.filter(|_| here_changed) {
                    let (stem, end) = path.as_str().rsplit_once('.').unwrap();
                    let copy = RepoPath::new(format!("{stem} {}.{end}", self.counter)).unwrap();
                    put(folder, &copy, ours);
                }
                let version = put(folder, path, bytes);
                self.seen[index].insert(path.clone(), (number, version));
            }
        }
        true
    }

    fn paths(&self, index: usize, folder: &Remote) -> Vec<RepoPath> {
        let paths = folder.files.keys().chain(self.server.keys()).chain(self.seen[index].keys());
        paths.cloned().collect::<BTreeSet<_>>().into_iter().collect()
    }
}

struct Remote {
    files: BTreeMap<RepoPath, (Version, Vec<u8>)>,
    counter: u64,
    random: Random,
    faults: bool,
}

/// The remote as one client sees it.
#[derive(Clone)]
struct Link {
    remote: Arc<Mutex<Remote>>,
    service: Service,
    /// How wrong the clock of this client is.
    skew: time::Duration,
    started: Instant,
}

enum Fault {
    None,
    Before,
    After,
}

impl Link {
    /// Every operation takes a while and may fail before or after it had its effect.
    async fn trouble(&self) -> (Fault, Duration) {
        let (fault, delay, later) = {
            let mut remote = self.remote.lock().unwrap();
            let faults = remote.faults;
            let fault = match remote.random.below(1000) {
                0..12 if faults => Fault::Before,
                12..24 if faults => Fault::After,
                _ => Fault::None,
            };
            let delay = match remote.random.below(200) {
                0 if faults => 100 + remote.random.below(500),
                1..20 => remote.random.below(10),
                _ => 0,
            };
            let later = if remote.random.chance(20) { remote.random.below(3000) } else { 0 };
            (fault, delay, later)
        };
        tokio::time::sleep(Duration::from_secs(delay as u64)).await;
        tokio::task::yield_now().await;
        (fault, Duration::from_millis(later as u64))
    }

    fn lost<T>() -> R<T> {
        Err(ProviderError::Network("simulated".into()))
    }

    fn entries(&self) -> Vec<RemoteEntry> {
        let remote = self.remote.lock().unwrap();
        let entry = |(path, (version, bytes)): (&RepoPath, &(Version, Vec<u8>))| RemoteEntry {
            path: path.clone(),
            version: version.clone(),
            size: bytes.len() as u64,
        };
        remote.files.iter().map(entry).collect()
    }
}

fn put(remote: &mut Remote, path: &RepoPath, bytes: Vec<u8>) -> Version {
    remote.counter += 1;
    let version = Version(remote.counter.to_string());
    remote.files.insert(path.clone(), (version.clone(), bytes));
    version
}

#[async_trait]
impl FileStore for Link {
    fn exclusive(&self) -> bool {
        self.service == Service::Exclusive
    }

    fn copied(&self) -> bool {
        self.service == Service::Copied
    }

    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000) + self.started.elapsed() + self.skew
    }

    async fn list(&self) -> R<Vec<RemoteEntry>> {
        // Folder by folder, so that the result can mix two states.
        let (fault, _) = self.trouble().await;
        if !matches!(fault, Fault::None) {
            return Self::lost();
        }
        let folders: BTreeSet<String> = self.entries().iter().map(folder).collect();
        let mut entries = Vec::new();
        for name in folders {
            tokio::task::yield_now().await;
            entries.extend(self.entries().into_iter().filter(|entry| folder(entry) == name));
        }
        Ok(entries)
    }

    async fn read(&self, path: &RepoPath, target: Target<'_>) -> R<Option<Version>> {
        let (fault, _) = self.trouble().await;
        if !matches!(fault, Fault::None) {
            return Self::lost();
        }
        let file = self.remote.lock().unwrap().files.get(path).cloned();
        let Some((version, bytes)) = file else { return Ok(None) };
        tokio::io::AsyncWriteExt::write_all(target, &bytes).await?;
        Ok(Some(version))
    }

    async fn write(&self, path: &RepoPath, contents: &Contents, condition: Condition) -> R<Option<Version>> {
        let (fault, later) = self.trouble().await;
        if matches!(fault, Fault::Before) {
            return Self::lost();
        }
        let bytes = contents.bytes().await?;
        let met = |remote: &Remote| {
            let current = remote.files.get(path).map(|(version, _)| version);
            match &condition {
                Condition::Missing => current.is_none(),
                Condition::Is(version) => current == Some(version),
            }
        };
        if !met(&self.remote.lock().unwrap()) {
            return Ok(None);
        }
        if self.service == Service::BestEffort {
            // Something can happen between looking and writing.
            tokio::time::sleep(later).await;
        }
        let version = put(&mut self.remote.lock().unwrap(), path, bytes);
        if matches!(fault, Fault::After) { Self::lost() } else { Ok(Some(version)) }
    }

    async fn delete(&self, path: &RepoPath, version: &Version) -> R<bool> {
        let (fault, _) = self.trouble().await;
        if matches!(fault, Fault::Before) {
            return Self::lost();
        }
        let mut remote = self.remote.lock().unwrap();
        if remote.files.get(path).is_some_and(|(found, _)| found != version) {
            return Ok(false);
        }
        remote.files.remove(path);
        if matches!(fault, Fault::After) { Self::lost() } else { Ok(true) }
    }
}

fn folder(entry: &RemoteEntry) -> String {
    entry.path.as_str().rsplit_once('/').map_or(String::new(), |(folder, _)| folder.into())
}

/// All files change at once, like with a Git commit.
struct Atomic(Link);

const HEAD: &str = "head";

#[async_trait]
impl StorageProvider for Atomic {
    fn guarantees(&self) -> Guarantees {
        Guarantees { atomic: true, exclusive: true, copied: false, max_file_size: None }
    }

    async fn version(&self) -> R<Option<Version>> {
        Ok(self.list().await?.version)
    }

    async fn list(&self) -> R<Listing> {
        if !matches!(self.0.trouble().await.0, Fault::None) {
            return Link::lost();
        }
        let mut entries = self.0.entries();
        let head = entries.iter().position(|entry| entry.path.as_str() == HEAD);
        let version = head.map(|index| entries.remove(index).version);
        Ok(Listing { version, entries })
    }

    async fn read(&self, entry: &RemoteEntry, target: Target<'_>) -> R<()> {
        // A real service returns the old version; starting again is as good.
        match FileStore::read(&self.0, &entry.path, target).await? {
            Some(version) if version == entry.version => Ok(()),
            _ => Err(ProviderError::Busy),
        }
    }

    async fn commit(&self, changes: ChangeSet) -> R<CommitOutcome> {
        let (fault, _) = self.0.trouble().await;
        if matches!(fault, Fault::Before) {
            return Link::lost();
        }
        let head = RepoPath::new(HEAD).unwrap();
        let mut remote = self.0.remote.lock().unwrap();
        if remote.files.get(&head).map(|(version, _)| version) != changes.based_on.version.as_ref() {
            return Ok(CommitOutcome::Stale);
        }
        let mut files = Vec::new();
        for (path, contents) in &changes.put {
            let Contents::Bytes(bytes) = contents else { panic!("no files in simulations") };
            let version = put(&mut remote, path, bytes.to_vec());
            files.push((path.clone(), version));
        }
        for path in &changes.delete {
            remote.files.remove(path);
        }
        put(&mut remote, &RepoPath::new(MANIFEST).unwrap(), changes.manifest.to_vec());
        let version = put(&mut remote, &head, Vec::new());
        if matches!(fault, Fault::After) {
            Link::lost()
        } else {
            Ok(CommitOutcome::Committed { version, files })
        }
    }
}

struct Client {
    id: Uuid,
    db: Mutex<Connection>,
    repository: Uuid,
    provider: Box<dyn StorageProvider>,
}

impl Store for Client {
    async fn client(&self) -> Result<Uuid> {
        Ok(self.id)
    }
    async fn read<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        tokio::task::yield_now().await;
        work(&self.db.lock().unwrap())
    }
    async fn write<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        tokio::task::yield_now().await;
        let mut db = self.db.lock().unwrap();
        let transaction = db.transaction()?;
        let value = work(&transaction)?;
        transaction.commit()?;
        Ok(value)
    }
    async fn store_asset(&self, _: &dyn StorageProvider, _: &RemoteEntry, _: &str) -> Result<Option<i64>> {
        unreachable!("no files in simulations")
    }
}

struct World {
    clients: Vec<Arc<Client>>,
    remote: Arc<Mutex<Remote>>,
    /// Only for [`Service::Copied`]; otherwise all clients share one.
    folders: Vec<Arc<Mutex<Remote>>>,
    copier: Copier,
    random: Random,
    /// Every saved edit leaves its number behind, together with those it was based on.
    edits: u64,
    log: Vec<String>,
    seed: u64,
}

impl World {
    fn new(seed: u64, template: &Connection) -> Self {
        let mut random = Random(seed);
        let services = [Service::Atomic, Service::Exclusive, Service::BestEffort, Service::Copied];
        let mut service = services[random.below(4)];
        if let Ok(only) = std::env::var("SYNC_SERVICE") {
            service = services.into_iter().find(|service| format!("{service:?}") == only).unwrap();
        }
        let faults = random.chance(80);
        let new_remote = |random: &mut Random| {
            let random = Random(random.next());
            Arc::new(Mutex::new(Remote { files: BTreeMap::new(), counter: 0, random, faults }))
        };
        let remote = new_remote(&mut random);
        let count = 2 + random.below(2);
        let folders = match service {
            Service::Copied => (0..count).map(|_| new_remote(&mut random)).collect(),
            _ => Vec::new(),
        };
        let clients = (0..count)
            .map(|index| {
                let mut db = Connection::open_in_memory().unwrap();
                rusqlite::backup::Backup::new(template, &mut db)
                    .unwrap()
                    .run_to_completion(1000, Duration::ZERO, None)
                    .unwrap();
                db.pragma_update(None, "foreign_keys", true).unwrap();
                db.set_prepared_statement_cache_capacity(256);
                let skew = if random.chance(30) { random.below(1200) as i64 - 600 } else { 0 };
                let link = Link {
                    remote: Arc::clone(folders.get(index).unwrap_or(&remote)),
                    service,
                    skew: time::Duration::seconds(skew),
                    started: Instant::now(),
                };
                let provider: Box<dyn StorageProvider> = match service {
                    Service::Atomic => Box::new(Atomic(link)),
                    _ => Box::new(FileProvider(link)),
                };
                let repository = Uuid::now_v7();
                db.execute(
                    "INSERT INTO repository (id, name, provider, config, purpose)
                     VALUES (?1, 'test', 'test', '{}', 'sync')",
                    [repository.to_string()],
                )
                .unwrap();
                Arc::new(Client { id: Uuid::new_v4(), db: Mutex::new(db), repository, provider })
            })
            .collect();
        let copier = Copier { seen: vec![BTreeMap::new(); count], ..Default::default() };
        let mut world = Self { clients, remote, folders, copier, random, edits: 0, log: Vec::new(), seed };
        world.note(|| format!("{service:?}"));
        world
    }

    fn note(&mut self, text: impl FnOnce() -> String) {
        self.log.push(text());
    }

    fn mark(&mut self, old: &str) -> String {
        self.edits += 1;
        format!("{old}.{}.", self.edits)
    }

    /// Something a user does.
    fn edit(&mut self) {
        let index = self.random.below(self.clients.len());
        let nodes = library::tree(&self.clients[index].db.lock().unwrap()).unwrap();
        let ids = |kind: ObjectKind| -> Vec<Uuid> {
            let mut ids: Vec<Uuid> = nodes.iter().filter(|n| n.kind == kind).map(|n| n.id).collect();
            ids.sort();
            ids
        };
        let (projects, collections, requests) =
            (ids(ObjectKind::Project), ids(ObjectKind::Collection), ids(ObjectKind::Request));
        let any: Vec<Uuid> = [&projects[..], &collections, &requests].concat();
        let action = self.random.below(100);
        let (project, collection, request) =
            (self.random.pick(&projects), self.random.pick(&collections), self.random.pick(&requests));
        let target = self.random.pick(&any);
        let name = |id: Uuid| nodes.iter().find(|node| node.id == id).map(|node| node.name.clone()).unwrap();
        match (action, project, collection, request, target) {
            (0..3, ..) | (_, None, ..) => {
                let name = self.mark("");
                let action = Action::Create { kind: ObjectKind::Project, parent: None, name };
                if let Some(id) = self.act(index, action) {
                    let client = &self.clients[index];
                    let db = client.db.lock().unwrap();
                    db.execute(
                        "UPDATE project SET repository_id = ?1 WHERE id = ?2",
                        [client.repository.to_string(), id.to_string()],
                    )
                    .unwrap();
                }
            }
            (3..12, parent, ..) | (_, parent, None, ..) => {
                let name = self.mark("");
                self.act(index, Action::Create { kind: ObjectKind::Collection, parent, name });
            }
            (12..30, _, parent, ..) | (_, _, parent, None, _) => {
                let name = self.mark("");
                let id = self.act(index, Action::Create { kind: ObjectKind::Request, parent, name });
                if self.random.chance(85) {
                    self.save(index, id.unwrap(), true);
                }
            }
            (30..60, _, _, Some(id), _) => {
                let commit = self.random.chance(85);
                self.save(index, id, commit);
            }
            (60..68, _, _, _, Some(id)) => {
                let name = self.mark(&name(id));
                self.act(index, Action::Rename { id, name });
            }
            (68..76, _, Some(parent), Some(id), _) => {
                let position = if self.random.chance(50) { Position::Last } else { Position::Sorted };
                self.act(index, Action::Move { id, parent, position });
            }
            (76..80, Some(parent), Some(id), ..) => {
                self.act(index, Action::Move { id, parent, position: Position::Sorted });
            }
            (80..90, _, _, _, Some(id)) => {
                self.act(index, Action::Delete { id });
            }
            _ => {
                let trash = library::trash(&self.clients[index].db.lock().unwrap()).unwrap();
                let items: Vec<Uuid> = trash.iter().map(|item| item.id).collect();
                if let Some(id) = self.random.pick(&items) {
                    self.act(index, Action::Restore { id });
                }
            }
        }
    }

    fn act(&mut self, index: usize, action: Action) -> Option<Uuid> {
        self.note(|| format!("client {index}: {action:?}"));
        let client = &self.clients[index];
        let mut db = client.db.lock().unwrap();
        let transaction = db.transaction().unwrap();
        match library::apply(&transaction, client.id, action) {
            Ok(applied) => {
                transaction.commit().unwrap();
                Some(applied.id)
            }
            Err(Error::ParentDeleted(_)) => None,
            Err(error) => panic!("{error}"),
        }
    }

    /// Changes the address of a request, which carries the numbers.
    fn save(&mut self, index: usize, id: Uuid, commit: bool) {
        let old = match library::content(&self.clients[index].db.lock().unwrap(), id).unwrap() {
            Content::Request(content) => content,
            _ => unreachable!(),
        };
        let content = RequestContent { url: self.mark(&old.url), ..old };
        self.note(|| format!("client {index}: edit {id} commit={commit} {}", content.url));
        let client = &self.clients[index];
        let mut db = client.db.lock().unwrap();
        library::save_draft(&db, id, &content).unwrap();
        if commit {
            match library::commit(&db, client.id, id) {
                Ok(_) => {}
                Err(Error::DraftOutdated) => {
                    let choice = match self.random.below(4) {
                        0 => Resolution::Mine,
                        1 => Resolution::Theirs,
                        2 => Resolution::Both,
                        _ => Resolution::Merge { theirs: Vec::new() },
                    };
                    let transaction = db.transaction().unwrap();
                    match resolve(&transaction, client.id, id, &choice) {
                        Ok(()) => transaction.commit().unwrap(),
                        // Something else has to be decided first. The draft stays.
                        Err(
                            Error::ParentDeleted(_)
                            | Error::NotFound
                            | Error::InvalidPlace
                            | Error::PlaceDeleted,
                        ) => {}
                        Err(error) => panic!("{choice:?}: {error}"),
                    }
                }
                Err(error) => panic!("{error}"),
            }
        }
    }

    fn settle_conflicts(&mut self, index: usize) -> usize {
        let open = conflicts(&self.clients[index].db.lock().unwrap()).unwrap();
        let mut resolved = 0;
        for conflict in &open {
            let choices = match conflict.reason {
                ConflictReason::BothModified => {
                    vec![
                        Resolution::Mine,
                        Resolution::Theirs,
                        Resolution::Both,
                        Resolution::Merge { theirs: vec!["name".into()] },
                    ]
                }
                _ => vec![Resolution::Delete, Resolution::Keep],
            };
            let choice = self.random.pick(&choices).unwrap();
            self.note(|| format!("client {index}: resolve {conflict:?} {choice:?}"));
            let client = &self.clients[index];
            let mut db = client.db.lock().unwrap();
            let transaction = db.transaction().unwrap();
            match resolve(&transaction, client.id, conflict.id, &choice) {
                Ok(()) => {
                    transaction.commit().unwrap();
                    resolved += 1;
                }
                // Something else has to be decided first.
                Err(
                    Error::ParentDeleted(_) | Error::NotFound | Error::InvalidPlace | Error::PlaceDeleted,
                ) => {}
                Err(error) => panic!("{conflict:?} {choice:?}: {error}"),
            }
        }
        resolved
    }

    /// Copies a few files between the computers, in any order.
    fn copy_some(&mut self) {
        for _ in 0..if self.folders.is_empty() { 0 } else { self.random.below(6) } {
            let index = self.random.below(self.folders.len());
            let mut folder = self.folders[index].lock().unwrap();
            let paths = self.copier.paths(index, &folder);
            if let Some(path) = self.random.pick(&paths) {
                self.copier.step(index, &mut folder, &path);
            }
        }
    }

    fn copy_all(&mut self) {
        let mut again = !self.folders.is_empty();
        while again {
            again = false;
            for (index, folder) in self.folders.iter().enumerate() {
                let mut folder = folder.lock().unwrap();
                for path in self.copier.paths(index, &folder) {
                    again |= self.copier.step(index, &mut folder, &path);
                }
            }
        }
        if let Some(folder) = self.folders.first() {
            // For the checks at the end.
            self.remote.lock().unwrap().files = folder.lock().unwrap().files.clone();
        }
    }

    /// Clients synchronize at the same time, while users go on working.
    async fn busy_phase(&mut self) {
        for _ in 0..2 + self.random.below(4) {
            for _ in 0..self.random.below(8) {
                self.edit();
            }
            let mut order: Vec<usize> = (0..self.clients.len()).collect();
            for _ in 0..self.random.below(3) {
                let index = self.random.below(order.len());
                if order.len() > 1 {
                    order.remove(index);
                }
            }
            type Running = Pin<Box<dyn Future<Output = Result<SyncReport>> + Send>>;
            let mut running: Vec<(usize, Running)> = Vec::new();
            for index in order {
                let client = Arc::clone(&self.clients[index]);
                let thorough = self.random.chance(50);
                let future =
                    async move { run(&*client, &*client.provider, client.repository, thorough).await };
                running.push((index, Box::pin(future)));
            }
            poll_fn(|context| {
                let mut idle = 0;
                while !running.is_empty() {
                    if self.random.chance(3) {
                        self.edit();
                    }
                    self.copy_some();
                    let at = self.random.below(running.len());
                    match running[at].1.as_mut().poll(context) {
                        Poll::Ready(result) => {
                            let (index, _) = running.remove(at);
                            self.note(|| format!("client {index}: sync {result:?}"));
                            match result {
                                Ok(_) | Err(Error::Sync(_)) => {}
                                Err(error) => panic!("client {index}: {error}"),
                            }
                            idle = 0;
                        }
                        Poll::Pending => idle += 1,
                    }
                    if idle > 8 * running.len() {
                        return Poll::Pending;
                    }
                }
                Poll::Ready(())
            })
            .await;
            if self.random.chance(50) {
                self.copy_all();
            }
            if self.random.chance(40) {
                let index = self.random.below(self.clients.len());
                self.settle_conflicts(index);
            }
        }
    }

    /// Without trouble, everything has to come to rest.
    async fn calm_phase(&mut self) {
        for remote in self.folders.iter().chain([&self.remote]) {
            remote.lock().unwrap().faults = false;
        }
        self.copy_all();
        for round in 0..40 {
            let mut quiet = true;
            for index in 0..self.clients.len() {
                let client = &self.clients[index];
                let result = run(&**client, &*client.provider, client.repository, true).await;
                self.note(|| format!("round {round}, client {index}: {result:?}"));
                match result {
                    Ok(report) => {
                        quiet &= report == SyncReport { notes: report.notes.clone(), ..Default::default() };
                    }
                    // A lock that somebody left behind.
                    Err(Error::Sync(ProviderError::Busy)) => {
                        quiet = false;
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                    Err(error) => panic!("{error}"),
                }
                quiet &= self.settle_conflicts(index) == 0;
                self.copy_all();
            }
            if quiet {
                return;
            }
        }
        panic!("the clients do not come to rest");
    }

    fn check(&self) {
        // 1. All clients have the same.
        let trees: Vec<BTreeMap<Uuid, (String, u64)>> = self
            .clients
            .iter()
            .map(|client| {
                let db = client.db.lock().unwrap();
                let mut statement = db
                    .prepare(
                        "SELECT id, content_hash FROM project WHERE deleted = 0
                         UNION ALL SELECT id, content_hash FROM collection WHERE deleted = 0
                         UNION ALL SELECT id, content_hash FROM request WHERE deleted = 0 AND revision > 0",
                    )
                    .unwrap();
                let rows = statement
                    .query_map([], |row| Ok((super::state::parse_id(row, 0)?, (row.get(1)?, 0))))
                    .unwrap();
                rows.collect::<rusqlite::Result<_>>().unwrap()
            })
            .collect();
        for tree in &trees[1..] {
            assert_eq!(tree, &trees[0], "clients differ");
        }

        // 2. Every saved edit still exists somewhere.
        let mut texts = String::new();
        for client in &self.clients {
            let db = client.db.lock().unwrap();
            for sql in [
                "SELECT name || coalesce(definition, '') FROM project",
                "SELECT name || coalesce(definition, '') FROM collection",
                "SELECT name || coalesce(definition, '') FROM request",
                "SELECT definition FROM draft",
                "SELECT coalesce(base, '') || coalesce(local, '') || coalesce(remote, '') FROM conflict WHERE resolved_at IS NULL",
            ] {
                let mut statement = db.prepare(sql).unwrap();
                let mut rows = statement.query([]).unwrap();
                while let Some(row) = rows.next().unwrap() {
                    texts.push_str(row.get_ref(0).unwrap().as_str().unwrap());
                    texts.push('\n');
                }
            }
        }
        for edit in 1..=self.edits {
            assert!(texts.contains(&format!(".{edit}.")), "edit {edit} was lost");
        }

        // 3. Nothing that was deleted there is alive anywhere.
        let remote = self.remote.lock().unwrap();
        let dead: BTreeSet<Uuid> = remote
            .files
            .keys()
            .filter_map(|path| path.as_str().strip_prefix("tombstones/")?.strip_suffix(".json"))
            .map(|id| Uuid::parse_str(id).unwrap())
            .collect();
        for tree in &trees {
            assert!(tree.keys().all(|id| !dead.contains(id)), "a deleted UUID returned");
        }
        for path in remote.files.keys() {
            let name = path.as_str().rsplit('/').next().unwrap().trim_end_matches(".json");
            let is_dead = Uuid::parse_str(name).is_ok_and(|id| dead.contains(&id));
            assert!(!path.as_str().contains(' '), "{path} was left behind");
            assert!(!is_dead || path.as_str().starts_with("tombstones/"), "{path} was left behind");
        }
    }
}

/// Shows what led to a failure.
impl Drop for World {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("{}\nSYNC_SEED={}", self.log.join("\n"), self.seed);
            for (index, client) in self.clients.iter().enumerate() {
                let Ok(db) = client.db.lock() else { continue };
                let sql = "SELECT printf('base %s %s %s dead=%s', b.object_id, b.kind, substr(b.content_hash, 8, 6),
                                  t.global_revision) FROM sync_base b LEFT JOIN tombstone t USING (object_id)";
                let mut statement = db.prepare(sql).unwrap();
                let rows = statement.query_map([], |row| row.get::<_, String>(0)).unwrap();
                rows.for_each(|row| eprintln!("client {index} {}", row.unwrap()));
            }
            if let Ok(remote) = self.remote.lock() {
                remote.files.keys().for_each(|path| eprintln!("file {path}"));
            }
        }
    }
}

async fn simulate(seed: u64, template: &Connection) {
    let mut world = World::new(seed, template);
    world.busy_phase().await;
    world.calm_phase().await;
    world.check();
    // 4. Synchronizing again changes nothing.
    world.copy_all();
    let before = world.remote.lock().unwrap().files.clone();
    for client in &world.clients {
        let report = run(&**client, &*client.provider, client.repository, true).await.unwrap();
        assert_eq!((report.received, report.sent, report.deleted, report.conflicts), (0, 0, 0, 0));
    }
    world.copy_all();
    let after = world.remote.lock().unwrap().files.clone();
    assert!(without_locks(before) == without_locks(after), "a repeated run changed files");
}

type Files = BTreeMap<RepoPath, (Version, Vec<u8>)>;

fn without_locks(mut files: Files) -> Files {
    files.retain(|path, _| !path.as_str().starts_with("locks/"));
    files
}

#[test]
fn simulated_clients_agree_and_lose_nothing() {
    let number = |name: &str| std::env::var(name).ok().and_then(|text| text.parse::<u64>().ok());
    let single = number("SYNC_SEED");
    let first = number("SYNC_FROM").unwrap_or(0);
    let runs = number("SYNC_RUNS").unwrap_or(300);
    let next = std::sync::atomic::AtomicU64::new(first);
    let threads =
        if single.is_some() { 1 } else { std::thread::available_parallelism().map_or(4, |n| n.get() / 2) };
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| {
                let template = db::in_memory();
                let run = |seed| {
                    let mut runtime = tokio::runtime::Builder::new_current_thread();
                    let runtime = runtime.enable_time().start_paused(true).build().unwrap();
                    runtime.block_on(simulate(seed, &template));
                };
                if let Some(seed) = single {
                    return run(seed);
                }
                loop {
                    let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if seed >= first + runs {
                        return;
                    }
                    run(seed);
                }
            });
        }
    });
}
