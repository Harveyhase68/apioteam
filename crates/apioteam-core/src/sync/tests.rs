//! Complete databases on two computers that share a repository.

use super::git_server::{Host, serve};
use super::*;
use crate::app::App;
use crate::db::location::Paths;
use crate::domain::{Body, FileRef, ObjectKind, RequestContent};
use crate::library::{self, Action, Position};
use crate::secrets::tests::Memory;
use crate::{Error, files, http, responses};
use rusqlite::{Connection, Transaction};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use uuid::Uuid;

struct Computer {
    app: Arc<App>,
    repository: Uuid,
    _folder: TempDir,
}

impl Computer {
    async fn new(place: &Place) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_path_buf();
        let paths = Paths { config_dir: path.clone(), data_dir: path };
        let app = App::with_keys(paths, Box::new(Memory::default()));
        app.open().await.unwrap();
        let mut computer = Self { app, repository: Uuid::nil(), _folder: folder };
        computer.repository = computer.connect(place).await;
        computer
    }
    async fn connect(&self, place: &Place) -> Uuid {
        let new = ConnectRepository {
            name: "Shared".into(),
            place: place.clone(),
            token: Some("secret".into()),
            client_name: "Computer".into(),
        };
        connect(&self.app, new, |_| ()).await.unwrap().id
    }
    async fn sync(&self) -> SyncReport {
        synchronize(&self.app, self.repository, true).await.unwrap()
    }
    async fn act(&self, action: Action) -> Uuid {
        self.app.write(move |db, client| library::apply(db, client, action)).await.unwrap().id
    }
    async fn create(&self, kind: ObjectKind, parent: Option<Uuid>, name: &str) -> Uuid {
        self.act(Action::Create { kind, parent, name: name.into() }).await
    }
    /// A shared project with a collection and a saved request.
    async fn project(&self) -> [Uuid; 3] {
        let project = self.create(ObjectKind::Project, None, "Shop").await;
        assign_project(&self.app, project, Some(self.repository)).await.unwrap();
        let collection = self.create(ObjectKind::Collection, Some(project), "Orders").await;
        let request = self.create(ObjectKind::Request, Some(collection), "List").await;
        self.edit(request, "https://example.com/1").await;
        [project, collection, request]
    }
    async fn edit(&self, id: Uuid, url: &str) {
        let content = RequestContent { url: url.into(), ..self.request(id).await };
        self.write(move |db, client| {
            library::save_draft(db, id, &content)?;
            library::commit(db, client, id).map(|_| ())
        })
        .await;
    }
    async fn request(&self, id: Uuid) -> RequestContent {
        self.read(move |db| Ok(library::request(db, id)?.content)).await
    }
    async fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Connection) -> crate::Result<T> + Send + 'static,
    ) -> T {
        self.app.read(work).await.unwrap()
    }
    async fn write<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Transaction<'_>, Uuid) -> crate::Result<T> + Send + 'static,
    ) -> T {
        self.app.write(work).await.unwrap()
    }
    async fn exists(&self, id: Uuid) -> bool {
        self.read(move |db| Ok(library::node(db, id).is_ok())).await
    }
    async fn conflicts(&self) -> Vec<Conflict> {
        self.read(conflicts).await
    }
    async fn resolve(&self, id: Uuid, resolution: Resolution) {
        self.write(move |db, client| resolve(db, client, id, &resolution)).await;
    }
}

struct Shared {
    place: Place,
    host: Arc<Mutex<Host>>,
    address: String,
    _folder: TempDir,
}

async fn places() -> [Shared; 2] {
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let host = Arc::new(Mutex::new(Host::default()));
    let address = serve(Arc::clone(&host)).await;
    let folder = Place::Folder { path: first.path().to_string_lossy().into_owned(), copied: false };
    let gitlab =
        Place::Gitlab { address: address.clone(), project: "group/name".into(), branch: "main".into() };
    [(folder, first), (gitlab, second)].map(|(place, folder)| Shared {
        place,
        host: Arc::clone(&host),
        address: address.clone(),
        _folder: folder,
    })
}

fn binary(content: &RequestContent) -> &FileRef {
    match &content.body {
        Body::Binary { file } => file,
        _ => panic!("no file"),
    }
}

#[tokio::test]
async fn everything_arrives_on_the_other_computer() {
    for shared in places().await {
        let (one, two) = (Computer::new(&shared.place).await, Computer::new(&shared.place).await);
        let [project, collection, request] = one.project().await;
        let path = one._folder.path().join("picture.bin");
        let bytes: Vec<u8> = (0..300_000_u32).map(|n| (n % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = files::add(&one.app, request, path, Some(true)).await.unwrap();
        let url = format!("{}/x", shared.address);
        let content = RequestContent { url, body: Body::Binary { file }, ..one.request(request).await };
        one.write(move |db, client| {
            library::save_draft(db, request, &content)?;
            library::commit(db, client, request).map(|_| ())
        })
        .await;
        let response = http::send(&one.app, request, |_| {}).await.unwrap().id;
        one.write(move |db, _| {
            set_share_responses(db, project, true)?;
            responses::set_name(db, response, Some("Unauthorized")).map(|_| ())
        })
        .await;

        assert_eq!(one.sync().await.sent, 4);
        assert_eq!(two.sync().await.received, 4);
        for computer in [&one, &two] {
            assert_eq!(computer.sync().await, SyncReport::default());
        }
        let received = two.request(request).await;
        let asset = binary(&received).asset_id;
        assert_eq!(two.read(move |db| files::read(db, asset, 0, 1_000_000)).await, bytes);
        let body = |db: &Connection| -> crate::Result<_> {
            let saved = responses::saved(db, responses::get(db, db_response(db)?)?.request_id)?;
            responses::read_body(db, saved[0].id, 0, 1000)
        };
        assert_eq!(two.read(body).await, one.read(body).await);
        assert_eq!(two.read(move |db| Ok(library::node(db, collection)?.name)).await, "Orders");

        // Back again, and a deletion.
        two.edit(request, "https://example.com/2").await;
        two.sync().await;
        one.sync().await;
        assert_eq!(one.request(request).await.url, "https://example.com/2");
        one.act(Action::Delete { id: collection }).await;
        one.sync().await;
        assert_eq!(two.sync().await.deleted, 2);
        assert!(!two.exists(request).await);
        assert!(two.conflicts().await.is_empty());
    }
}

fn db_response(db: &Connection) -> crate::Result<Uuid> {
    let id: String = db.query_row("SELECT id FROM response WHERE kind = 'saved'", [], |row| row.get(0))?;
    Uuid::parse_str(&id).map_err(|_| Error::NotFound)
}

/// Both computers know the same request and then change it differently.
async fn conflicting(shared: &Shared) -> (Computer, Computer, Uuid) {
    let (one, two) = (Computer::new(&shared.place).await, Computer::new(&shared.place).await);
    let [_, _, request] = one.project().await;
    one.sync().await;
    two.sync().await;
    two.act(Action::Rename { id: request, name: "Theirs".into() }).await;
    two.sync().await;
    one.edit(request, "https://example.com/mine").await;
    assert_eq!(one.sync().await.conflicts, 1);
    (one, two, request)
}

#[tokio::test]
async fn conflicts_are_compared_and_resolved() {
    let [shared, _] = places().await;
    let (one, two, request) = conflicting(&shared).await;
    let open = one.conflicts().await;
    assert_eq!((open[0].id, open[0].reason), (request, ConflictReason::BothModified));
    // Nothing is replaced before the user decides.
    assert_eq!(one.request(request).await.url, "https://example.com/mine");
    let comparison = one.read(move |db| compare(db, request)).await;
    let fields: Vec<_> = comparison.fields.iter().map(|f| (f.field.as_str(), f.changed_by)).collect();
    assert_eq!(fields, [("name", ChangedBy::Theirs), ("url", ChangedBy::Mine)]);
    assert_eq!(comparison.fields[0].theirs.as_deref(), Some("Theirs"));

    one.resolve(request, Resolution::Merge { theirs: vec!["name".into()] }).await;
    assert!(one.conflicts().await.is_empty());
    one.sync().await;
    two.sync().await;
    for computer in [&one, &two] {
        let name = computer.read(move |db| Ok(library::node(db, request)?.name)).await;
        assert_eq!(
            (name.as_str(), &*computer.request(request).await.url),
            ("Theirs", "https://example.com/mine")
        );
    }
    // Both versions can still be found.
    assert_eq!(one.read(library::trash).await.len(), 2);
}

#[tokio::test]
async fn both_versions_can_stay() {
    let [shared, _] = places().await;
    let (one, two, request) = conflicting(&shared).await;
    one.resolve(request, Resolution::Both).await;
    one.sync().await;
    two.sync().await;
    let names = |db: &Connection| {
        let mut nodes = library::tree(db)?;
        nodes.retain(|node| node.kind == ObjectKind::Request);
        let mut names: Vec<String> = nodes.into_iter().map(|node| node.name).collect();
        names.sort();
        Ok(names)
    };
    assert_eq!(one.read(names).await, ["List - copy", "Theirs"]);
    assert_eq!(two.read(names).await, ["List - copy", "Theirs"]);
}

#[tokio::test]
async fn drafts_survive_and_are_compared() {
    let [shared, _] = places().await;
    let (one, two) = (Computer::new(&shared.place).await, Computer::new(&shared.place).await);
    let [_, _, request] = one.project().await;
    one.sync().await;
    two.sync().await;
    let draft = RequestContent { url: "https://example.com/draft".into(), ..one.request(request).await };
    one.write(move |db, _| library::save_draft(db, request, &draft).map(|_| ())).await;
    two.edit(request, "https://example.com/saved").await;
    two.sync().await;
    one.sync().await;
    assert_eq!(one.request(request).await.url, "https://example.com/draft");
    let error = one.app.write(move |db, client| library::commit(db, client, request)).await.unwrap_err();
    assert!(matches!(error, Error::DraftOutdated));
    let comparison = one.read(move |db| compare(db, request)).await;
    assert_eq!(comparison.reason, ConflictReason::DraftOutdated);
    assert_eq!(comparison.fields.len(), 1);
    assert_eq!(comparison.fields[0].changed_by, ChangedBy::Both);
    one.resolve(request, Resolution::Mine).await;
    one.sync().await;
    two.sync().await;
    assert_eq!(two.request(request).await.url, "https://example.com/draft");
}

#[tokio::test]
async fn deleted_uuids_do_not_return() {
    let [shared, _] = places().await;
    let (one, two) = (Computer::new(&shared.place).await, Computer::new(&shared.place).await);
    let [project, collection, request] = one.project().await;
    one.sync().await;
    two.sync().await;
    one.act(Action::Delete { id: collection }).await;
    one.sync().await;
    let restored = one.act(Action::Restore { id: collection }).await;
    assert_ne!(restored, collection);
    one.sync().await;
    two.sync().await;
    assert!(two.exists(restored).await && !two.exists(collection).await && !two.exists(request).await);
    let tree = two.read(library::tree).await;
    assert_eq!(tree.iter().map(|node| node.name.as_str()).filter(|name| *name == "List").count(), 1);

    // Leaving the repository is the same as being deleted there.
    let private = one.create(ObjectKind::Project, None, "Private").await;
    let moved = one.act(Action::Move { id: restored, parent: private, position: Position::Last }).await;
    assert_ne!(moved, restored);
    one.sync().await;
    two.sync().await;
    assert!(!two.exists(restored).await && !two.exists(moved).await && two.exists(project).await);
    assert!(one.exists(moved).await);
    // Undo brings it back as something new.
    let back = one.act(Action::Move { id: moved, parent: project, position: Position::Sorted }).await;
    one.sync().await;
    two.sync().await;
    assert!(two.exists(back).await);
}

#[tokio::test]
async fn projects_can_leave_and_return() {
    let [shared, _] = places().await;
    let (one, two) = (Computer::new(&shared.place).await, Computer::new(&shared.place).await);
    let [project, _, request] = one.project().await;
    one.sync().await;
    two.sync().await;
    assign_project(&two.app, project, None).await.unwrap();
    two.edit(request, "https://example.com/private").await;
    assert_eq!(two.sync().await, SyncReport::default());
    one.edit(request, "https://example.com/shared").await;
    one.sync().await;
    two.sync().await;
    assert_eq!(two.request(request).await.url, "https://example.com/private");
    // What happened meanwhile is not guessed.
    assign_project(&two.app, project, Some(two.repository)).await.unwrap();
    assert_eq!(two.sync().await.conflicts, 1);
    two.resolve(request, Resolution::Theirs).await;
    assert_eq!(two.sync().await.conflicts, 0);
    assert_eq!(two.request(request).await.url, "https://example.com/shared");
}

#[tokio::test]
async fn an_older_repository_is_not_trusted() {
    let [shared, _] = places().await;
    let Place::Folder { path, .. } = &shared.place else { panic!() };
    let one = Computer::new(&shared.place).await;
    let [_, _, request] = one.project().await;
    one.sync().await;
    let manifest = std::path::Path::new(path).join("repository.json");
    let old = std::fs::read(&manifest).unwrap();
    one.edit(request, "https://example.com/2").await;
    one.sync().await;
    std::fs::write(&manifest, old).unwrap();
    let error = synchronize(&one.app, one.repository, true).await.unwrap_err();
    assert!(matches!(error, Error::RepositoryChanged(_)), "{error}");
    accept(&one.app, one.repository).await.unwrap();
    one.sync().await;
    assert_eq!(one.sync().await, SyncReport::default());
    assert_eq!(one.request(request).await.url, "https://example.com/2");

    // A folder that is not there is not an empty repository.
    std::fs::rename(path, format!("{path}-away")).unwrap();
    assert!(matches!(
        synchronize(&one.app, one.repository, true).await,
        Err(Error::Sync(ProviderError::NotFound(_)))
    ));
    std::fs::rename(format!("{path}-away"), path).unwrap();
    one.sync().await;
}

#[tokio::test]
async fn tokens_are_encrypted_and_removed() {
    let [_, shared] = places().await;
    let one = Computer::new(&shared.place).await;
    let count =
        |db: &Connection| Ok(db.query_row("SELECT count(*) FROM secret", [], |row| row.get::<_, i64>(0))?);
    let config = |db: &Connection| {
        Ok(db.query_row("SELECT config FROM repository", [], |row| row.get::<_, String>(0))?)
    };
    assert_eq!(one.read(count).await, 1);
    assert!(!one.read(config).await.contains("secret"));
    let settings = |token: &str| RepositorySettings {
        name: "New".into(),
        client_name: "Laptop".into(),
        automatic: false,
        token: Some(token.into()),
    };
    update(&one.app, one.repository, settings("wrong")).await.unwrap();
    let error = synchronize(&one.app, one.repository, true).await.unwrap_err();
    assert_eq!(error.code(), "unauthorized");
    assert!(shared.host.lock().unwrap().log.iter().all(|line| !line.contains("secret")));
    update(&one.app, one.repository, settings("secret")).await.unwrap();
    one.sync().await;
    let repository = one.read(repositories).await.remove(0);
    assert_eq!((&*repository.name, &*repository.client_name, repository.automatic), ("New", "Laptop", false));

    let [project, ..] = one.project().await;
    one.sync().await;
    disconnect(&one.app, one.repository).await.unwrap();
    assert_eq!(one.read(count).await, 0);
    assert!(one.exists(project).await);
    // Connecting again finds everything as it was.
    let again = one.connect(&shared.place).await;
    let report = synchronize(&one.app, again, true).await.unwrap();
    assert_eq!((report.conflicts, report.sent, report.received), (0, 0, 0));
}

#[tokio::test]
async fn a_change_stays_if_the_item_was_moved_elsewhere() {
    let folder = tempfile::tempdir().unwrap();
    let place = Place::Folder { path: folder.path().to_string_lossy().into_owned(), copied: true };
    let (one, two) = (Computer::new(&place).await, Computer::new(&place).await);
    let [project, _, request] = one.project().await;
    let other = one.create(ObjectKind::Project, None, "Second").await;
    assign_project(&one.app, other, Some(one.repository)).await.unwrap();
    let target = one.create(ObjectKind::Collection, Some(other), "Archive").await;
    one.sync().await;
    let file = |project: Uuid| folder.path().join(format!("projects/{project}/requests/{request}.json"));
    let before = std::fs::read_to_string(file(project)).unwrap();
    one.edit(request, "https://example.com/changed").await;
    one.sync().await;
    two.sync().await;

    // A third computer moved the version before, and both files arrive.
    let mut moved: serde_json::Value = serde_json::from_str(&before).unwrap();
    moved["collection_id"] = target.to_string().into();
    moved["revision"] = 50.into();
    std::fs::create_dir_all(file(other).parent().unwrap()).unwrap();
    std::fs::write(file(other), moved.to_string()).unwrap();

    two.sync().await;
    assert_eq!(two.request(request).await.url, "https://example.com/1");
    let kept = "SELECT count(*) FROM request WHERE deleted = 1 AND definition LIKE '%/changed%'";
    assert_eq!(two.read(move |db| Ok(db.query_row(kept, [], |row| row.get::<_, i64>(0))?)).await, 1);
    assert!(file(other).exists() && !file(project).exists());
}

#[tokio::test]
async fn keeping_one_item_does_not_take_back_another_decision() {
    let [shared, _] = places().await;
    let (one, two) = (Computer::new(&shared.place).await, Computer::new(&shared.place).await);
    let [_, collection, first] = one.project().await;
    let second = one.create(ObjectKind::Request, Some(collection), "Second").await;
    one.edit(second, "https://example.com/2").await;
    one.sync().await;
    two.sync().await;

    // Deleted together, and already removed from the trash.
    for id in [first, second] {
        two.act(Action::Delete { id }).await;
    }
    two.write(|db, _| {
        db.execute_batch("UPDATE tombstone SET deleted_at = 1; DELETE FROM request;")?;
        Ok(())
    })
    .await;
    one.edit(first, "https://example.com/new").await;
    one.edit(second, "https://example.com/new").await;
    one.sync().await;
    assert_eq!(two.sync().await.conflicts, 2);
    two.resolve(first, Resolution::Delete).await;
    two.resolve(second, Resolution::Keep).await;
    two.sync().await;
    one.sync().await;
    assert!(!one.exists(first).await && !two.exists(first).await);
    assert!(one.exists(second).await && two.exists(second).await);
}

#[tokio::test]
async fn an_interrupted_move_does_not_bring_back_an_older_version() {
    let folder = tempfile::tempdir().unwrap();
    let place = Place::Folder { path: folder.path().to_string_lossy().into_owned(), copied: false };
    let (one, two) = (Computer::new(&place).await, Computer::new(&place).await);
    let [project, collection, request] = one.project().await;
    let other = one.create(ObjectKind::Project, None, "Second").await;
    assign_project(&one.app, other, Some(one.repository)).await.unwrap();
    one.sync().await;
    two.sync().await;

    // The newer version is only in the place that the item is leaving.
    let file = |project: Uuid| folder.path().join(format!("projects/{project}/requests/{request}.json"));
    let newer = std::fs::read_to_string(file(project)).unwrap().replace("example.com/1", "example.com/newer");
    let mut newer: serde_json::Value = serde_json::from_str(&newer).unwrap();
    newer["revision"] = 50.into();
    std::fs::create_dir_all(file(other).parent().unwrap()).unwrap();
    std::fs::write(file(other), newer.to_string()).unwrap();

    let another = two.create(ObjectKind::Request, Some(collection), "Causes a push").await;
    two.edit(another, "https://example.com/2").await;
    two.sync().await;
    one.sync().await;
    assert!(!file(other).exists());
    for computer in [&one, &two] {
        assert_eq!(computer.request(request).await.url, "https://example.com/newer");
    }
}

#[tokio::test]
async fn two_computers_share_through_dropbox() {
    let service = super::dropbox_server::serve().await;
    let new = || ConnectRepository {
        name: "Dropbox".into(),
        place: Place::Dropbox { account: String::new() },
        token: None,
        client_name: "Computer".into(),
    };
    let browser = || super::dropbox_server::browser(&service);
    let folder = tempfile::tempdir().unwrap();
    let folder = Place::Folder { path: folder.path().to_string_lossy().into_owned(), copied: false };
    // `new` connects something, which is replaced.
    let mut computers = Vec::new();
    for _ in 0..2 {
        let mut computer = Computer::new(&folder).await;
        disconnect(&computer.app, computer.repository).await.unwrap();
        computer.repository = connect(&computer.app, new(), browser()).await.unwrap().id;
        computers.push(computer);
    }
    let [one, two] = &computers[..] else { panic!() };
    let [project, _, request] = one.project().await;
    one.sync().await;
    two.sync().await;
    assert!(two.exists(project).await);
    two.edit(request, "https://example.com/2").await;
    two.sync().await;
    one.sync().await;
    assert_eq!(one.request(request).await.url, "https://example.com/2");

    // The refresh token is a secret, and the interface never gets it.
    let config = |db: &Connection| {
        Ok(db.query_row("SELECT config FROM repository", [], |row| row.get::<_, String>(0))?)
    };
    assert_eq!(one.read(config).await, r#"{"type":"dropbox","account":"dbid:me"}"#);

    // The same account cannot be connected twice.
    assert!(connect(&one.app, new(), browser()).await.is_err());

    // Signing in again only works with the same account.
    service.lock().unwrap().sign_ins.clear();
    let error = synchronize(&one.app, one.repository, true).await.unwrap_err();
    assert_eq!(error.code(), "unauthorized");
    service.lock().unwrap().account = "dbid:other".into();
    assert!(sign_in_again(&one.app, one.repository, browser()).await.is_err());
    assert!(synchronize(&one.app, one.repository, true).await.is_err());
    service.lock().unwrap().account = "dbid:me".into();
    sign_in_again(&one.app, one.repository, browser()).await.unwrap();
    one.sync().await;

    // Disconnecting also ends the sign-in there.
    service.lock().unwrap().sign_ins.retain(|_, account| account == "dbid:me");
    assert_eq!(service.lock().unwrap().sign_ins.len(), 1);
    disconnect(&one.app, one.repository).await.unwrap();
    assert!(service.lock().unwrap().sign_ins.is_empty());
    assert!(one.exists(project).await);
}

#[tokio::test]
async fn a_sign_in_can_be_cancelled() {
    let _service = super::dropbox_server::serve().await;
    let folder = tempfile::tempdir().unwrap();
    let place = Place::Folder { path: folder.path().to_string_lossy().into_owned(), copied: false };
    let one = Computer::new(&place).await;
    let new = ConnectRepository {
        name: "Dropbox".into(),
        place: Place::Dropbox { account: String::new() },
        token: None,
        client_name: "Computer".into(),
    };
    let app = Arc::clone(&one.app);
    assert!(connect(&one.app, new, move |_| cancel_sign_in(&app)).await.is_err());
    assert_eq!(one.read(repositories).await.len(), 1);
}
