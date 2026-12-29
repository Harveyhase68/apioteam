//! Export and import between two databases.

#![allow(clippy::unwrap_used)]

use apioteam_core::Error;
use apioteam_core::app::App;
use apioteam_core::db::location::Paths;
use apioteam_core::domain::*;
use apioteam_core::files;
use apioteam_core::library::{self, Action, TreeNode};
use apioteam_core::repository::{
    self as repo, Choice, ExportOptions, ImportSource, ItemStatus, ResponseChoice,
};
use apioteam_core::responses;
use apioteam_core::secrets::KeyStore;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use uuid::Uuid;

/// Keeps the tests away from the credential store of this computer.
#[derive(Default)]
struct Keys(Mutex<Option<Vec<u8>>>);

impl KeyStore for Keys {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, key: &[u8]) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(key.into());
        Ok(())
    }
}

struct Client {
    app: Arc<App>,
    folder: TempDir,
}

const ALL: ExportOptions = ExportOptions { unsaved: true, responses: ResponseChoice::All, zip: false };

impl Client {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths { data_dir: folder.path().join("data"), config_dir: folder.path().join("config") };
        let app = App::with_keys(paths, Box::new(Keys::default()));
        app.open().await.unwrap();
        Self { app, folder }
    }

    async fn apply(&self, action: Action) -> Uuid {
        self.app.write(move |db, client| library::apply(db, client, action)).await.unwrap().id
    }

    async fn create(&self, kind: ObjectKind, parent: Option<Uuid>, name: &str) -> Uuid {
        self.apply(Action::Create { kind, parent, name: name.into() }).await
    }

    async fn save(&self, id: Uuid, content: impl Into<Content>) {
        let content = content.into();
        self.app
            .write(move |db, client| {
                library::save_draft(db, id, content)?;
                library::commit(db, client, id)
            })
            .await
            .unwrap();
    }

    async fn draft(&self, id: Uuid, content: RequestContent) {
        self.app.write(move |db, _| library::save_draft(db, id, &content)).await.unwrap();
    }

    async fn request(&self, id: Uuid) -> RequestContent {
        self.app.read(move |db| library::request(db, id)).await.unwrap().content
    }

    async fn tree(&self) -> Vec<TreeNode> {
        let mut nodes = self.app.read(library::tree).await.unwrap();
        nodes.sort_by_key(|node| node.id);
        nodes
    }

    async fn export(&self, root: Option<Uuid>, options: ExportOptions) -> PathBuf {
        let target = self.folder.path().join(format!("{}", Uuid::now_v7()));
        if !options.zip {
            std::fs::create_dir(&target).unwrap();
        }
        repo::export(&self.app, root, options, target).await.unwrap().path.into()
    }

    async fn import(&self, path: &Path, choices: &[(Uuid, Choice)]) -> Result<repo::ImportReport, Error> {
        let source = ImportSource::File { path: path.into() };
        repo::import(&self.app, source, choices.iter().copied().collect()).await
    }

    async fn status(&self, path: &Path) -> HashMap<Uuid, ItemStatus> {
        let preview =
            repo::inspect_import(&self.app, ImportSource::File { path: path.into() }).await.unwrap();
        preview.items.into_iter().map(|item| (item.id, item.status)).collect()
    }

    /// Two requests, one with a file and a response, one that was never saved.
    async fn sample(&self) -> Sample {
        let project = self.create(ObjectKind::Project, None, "Shop / API").await;
        let collection = self.create(ObjectKind::Collection, Some(project), "Orders").await;
        let request = self.create(ObjectKind::Request, Some(collection), "Upload").await;
        let unsaved = self.create(ObjectKind::Request, Some(collection), "Idea").await;
        let path = self.folder.path().join("a.bin");
        std::fs::write(&path, vec![7; 300_000]).unwrap();
        let file = files::add(&self.app, request, path, None).await.unwrap();
        let mut content = RequestContent { url: "https://x.test".into(), ..Default::default() };
        content.body = Body::Binary { file };
        content.extra.insert("from_the_future".into(), 1.into());
        self.save(request, &content).await;
        self.draft(unsaved, RequestContent { method: "PUT".into(), ..Default::default() }).await;
        let id = Uuid::now_v7();
        self.app
            .write(move |db, _| {
                let header =
                    |name: &str| HeaderEntry { name: name.into(), value: "canary".into(), value_hex: None };
                let sent = SentRequest {
                    method: "GET".into(),
                    url: "https://x.test/".into(),
                    headers: vec![header("Cookie")],
                    redirects: Vec::new(),
                };
                let info = responses::ResponseInfo {
                    id,
                    request_id: request,
                    name: None,
                    outcome: Outcome::Completed,
                    error: None,
                    status: Some(200),
                    http_version: None,
                    sent,
                    headers: vec![header("Set-Cookie")],
                    content_type: None,
                    wire_size: 4,
                    body_size: 4,
                    timing: Timing { total_us: 5, first_byte_us: None },
                    received_at: 1000,
                };
                let body = responses::insert(db, &info, true)?.unwrap();
                apioteam_core::bodies::append(db, body, 0, b"body")?;
                let hash = format!("blake3:{}", blake3::hash(b"body"));
                responses::finish(db, &info, body, &hash)?;
                responses::set_name(db, id, Some("Kept"))
            })
            .await
            .unwrap();
        Sample { project, collection, request, unsaved, response: id }
    }
}

struct Sample {
    project: Uuid,
    collection: Uuid,
    request: Uuid,
    unsaved: Uuid,
    response: Uuid,
}

/// All files except for the manifest, which has a new ID and time.
fn contents(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, folder: &Path, all: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, all);
            } else {
                let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                all.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut all = BTreeMap::new();
    walk(root, root, &mut all);
    all.remove("repository.json").unwrap();
    all
}

#[tokio::test]
async fn exporting_an_import_gives_identical_files() {
    let (a, b) = (Client::new().await, Client::new().await);
    let sample = a.sample().await;
    let first = a.export(None, ALL).await;
    let files = contents(&first);
    assert_eq!(files.len(), 1 + 4 + 1 + 2, "{:?}", files.keys());
    assert!(!files.values().any(|bytes| String::from_utf8_lossy(bytes).contains("canary")));

    let report = b.import(&first, &[]).await.unwrap();
    assert_eq!((report.added, report.responses, report.first), (4, 1, Some(sample.request)));
    assert_eq!(contents(&b.export(None, ALL).await), files);
    let body = b.app.read(move |db| responses::read_body(db, sample.response, 0, 10)).await.unwrap();
    assert_eq!(body, b"body");
    let Body::Binary { file } = b.request(sample.request).await.body else { panic!() };
    let bytes = b.app.read(move |db| files::read(db, file.asset_id, 299_999, 10)).await.unwrap();
    assert_eq!(bytes, [7]);

    // A ZIP file has the same contents, and importing again does nothing.
    let zip = b.export(Some(sample.project), ExportOptions { zip: true, ..ALL }).await;
    assert!(a.status(&zip).await.values().all(|status| *status == ItemStatus::Same));
    let before = a.tree().await;
    assert_eq!(a.import(&zip, &[]).await.unwrap(), repo::ImportReport::default());
    assert_eq!(a.tree().await, before);
}

#[tokio::test]
async fn a_single_request_brings_its_place_along() {
    let (a, b) = (Client::new().await, Client::new().await);
    let sample = a.sample().await;
    let options = ExportOptions { unsaved: false, responses: ResponseChoice::None, zip: false };
    let path = a.export(Some(sample.request), options).await;
    assert_eq!(b.import(&path, &[]).await.unwrap().added, 3);
    let names: Vec<_> = b.tree().await.into_iter().map(|node| node.name).collect();
    assert_eq!(names, ["Shop / API", "Orders", "Upload"]);

    // Where the project exists, it is not touched.
    let status = a.status(&path).await;
    assert!(status.values().all(|status| *status == ItemStatus::Same));
    // Without unsaved changes, a request that was never saved is left out.
    let path = a.export(Some(sample.collection), options).await;
    assert!(!a.status(&path).await.contains_key(&sample.unsaved));
}

#[tokio::test]
async fn different_versions_are_the_users_decision() {
    let (a, b) = (Client::new().await, Client::new().await);
    let sample = a.sample().await;
    b.import(&a.export(None, ALL).await, &[]).await.unwrap();
    let id = sample.request;
    let theirs = RequestContent { url: "https://theirs.test".into(), ..Default::default() };
    a.save(id, &theirs).await;
    let path = a.export(None, ALL).await;
    let mine = RequestContent { url: "https://mine.test".into(), ..Default::default() };
    b.draft(id, mine.clone()).await;
    assert_eq!(b.status(&path).await[&id], ItemStatus::Different);

    // By default, nothing is replaced.
    assert_eq!(b.import(&path, &[]).await.unwrap(), repo::ImportReport::default());
    assert_eq!(b.request(id).await, mine);

    let copy = b.import(&path, &[(id, Choice::Copy)]).await.unwrap().first.unwrap();
    assert_eq!((b.request(id).await, b.request(copy).await), (mine.clone(), theirs.clone()));

    assert_eq!(b.import(&path, &[(id, Choice::Take)]).await.unwrap().replaced, 1);
    assert_eq!(b.request(id).await, theirs);
    let trash = b.app.read(library::trash).await.unwrap();
    assert_eq!(trash.len(), 1);
    let old = b.apply(Action::Restore { id: trash[0].id }).await;
    assert_eq!(b.request(old).await, mine);
}

#[tokio::test]
async fn deleted_uuids_do_not_return() {
    let a = Client::new().await;
    let sample = a.sample().await;
    let path = a.export(None, ALL).await;
    a.apply(Action::Delete { id: sample.project }).await;
    assert!(a.status(&path).await.values().all(|status| *status == ItemStatus::Deleted));
    assert_eq!(a.import(&path, &[]).await.unwrap(), repo::ImportReport::default());

    let report = a.import(&path, &[(sample.project, Choice::Copy)]).await.unwrap();
    assert_eq!((report.copied, report.responses), (4, 1));
    let tree = a.tree().await;
    assert_eq!(tree.len(), 4);
    let old = [sample.project, sample.collection, sample.request, sample.unsaved];
    assert!(tree.iter().all(|node| !old.contains(&node.id)));
    // The copy has files of its own, also when the original is gone for good.
    a.app.write(|db, _| library::empty_trash(db)).await.unwrap();
    let Body::Binary { file } = a.request(report.first.unwrap()).await.body else { panic!() };
    assert!(a.app.read(move |db| files::info(db, file.asset_id)).await.unwrap().is_some());
}

/// Changes a valid export and expects that it is refused without any effect.
async fn refused(change: impl Fn(&Path, &Sample)) {
    let (a, b) = (Client::new().await, Client::new().await);
    let sample = a.sample().await;
    let path = a.export(None, ALL).await;
    change(&path, &sample);
    b.import(&path, &[]).await.unwrap_err();
    assert!(b.tree().await.is_empty());
    let bodies =
        b.app.read(|db| Ok(db.query_row("SELECT count(*) FROM body", [], |row| row.get::<_, i64>(0))?));
    assert_eq!(bodies.await.unwrap(), 0);
}

#[tokio::test]
async fn damaged_and_hostile_files_change_nothing() {
    fn edit(path: PathBuf, from: &str, to: &str) {
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{from} in {text}");
        std::fs::write(path, text.replace(from, to)).unwrap();
    }
    let request =
        |root: &Path, s: &Sample| root.join(format!("projects/{}/requests/{}.json", s.project, s.request));
    let asset = |root: &Path, s: &Sample| {
        let folder = std::fs::read_dir(root.join(format!("projects/{}/assets", s.project))).unwrap();
        folder.map(|file| file.unwrap().path()).find(|path| path.metadata().unwrap().len() > 100).unwrap()
    };
    refused(|root, _| std::fs::remove_file(root.join("repository.json")).unwrap()).await;
    refused(|root, _| edit(root.join("repository.json"), "\"format_version\": 1", "\"format_version\": 2"))
        .await;
    refused(|root, s| std::fs::remove_file(request(root, s)).unwrap()).await;
    refused(|root, s| std::fs::write(request(root, s), "{").unwrap()).await;
    refused(|root, s| edit(request(root, s), "\"type\": \"request\"", "\"type\": \"project\"")).await;
    refused(|root, s| edit(request(root, s), &s.collection.to_string(), &Uuid::now_v7().to_string())).await;
    refused(|root, s| edit(request(root, s), &s.request.to_string(), &s.unsaved.to_string())).await;
    refused(|root, s| edit(request(root, s), "blake3:", "blake3:../../../../../secret")).await;
    refused(|root, s| std::fs::remove_file(asset(root, s)).unwrap()).await;
    refused(|root, s| std::fs::write(asset(root, s), vec![8; 300_000]).unwrap()).await;
    refused(|root, s| std::fs::write(asset(root, s), vec![7; 300_001]).unwrap()).await;
    refused(|root, s| {
        edit(root.join(format!("projects/{}/index.json", s.project)), "\"revision\": 1", "\"revision\": 9");
    })
    .await;

    let a = Client::new().await;
    for (name, bytes) in [("a.zip", &b"PK\x03\x04 broken"[..]), ("a.json", b"[]"), ("b.json", b"")] {
        let path = a.folder.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        assert!(matches!(a.import(&path, &[]).await, Err(Error::InvalidFile { .. })), "{name}");
    }
}

#[tokio::test]
async fn credentials_are_found_and_moved() {
    let a = Client::new().await;
    let sample = a.sample().await;
    let field = |name: &str, value: &str| Field {
        name: name.into(),
        value: Some(value.into()),
        enabled: true,
        description: String::new(),
    };
    let mut content = RequestContent {
        headers: vec![field("Authorization", "Bearer canary1"), field("Accept", "x")],
        query: vec![field("token", "{{token}}")],
        auth: Auth::Bearer { token: SecretOrText::Text("canary2".into()) },
        ..Default::default()
    };
    a.save(sample.request, &content).await;
    content.method = "PATCH".into();
    a.draft(sample.request, content).await;

    let check = a.app.read(|db| repo::check_export(db, None)).await.unwrap();
    assert_eq!((check.unsaved, check.kept_responses, check.history), (2, 1, 0));
    let places: Vec<_> = check.credentials.iter().map(|found| found.place.clone()).collect();
    assert_eq!(places, ["Header “Authorization”", "Authentication, token"]);
    for found in check.credentials {
        repo::protect_credential(&a.app, found.item, found.place).await.unwrap();
    }
    let mut checked = 0;
    for file in std::fs::read_dir(a.folder.path().join("data")).unwrap() {
        let Ok(bytes) = std::fs::read(file.unwrap().path()) else { continue };
        assert!(!bytes.windows(7).any(|part| part == b"canary1" || part == b"canary2"));
        checked += 1;
    }
    assert!(checked > 0);
    assert!(a.app.read(|db| repo::check_export(db, None)).await.unwrap().credentials.is_empty());
    let moved = a.request(sample.request).await;
    assert_eq!(moved.headers[0].value.as_deref(), Some("Bearer {{authorization}}"));
    for unsaved in [true, false] {
        let path = a.export(None, ExportOptions { unsaved, ..ALL }).await;
        assert!(!contents(&path).values().any(|bytes| String::from_utf8_lossy(bytes).contains("canary")));
    }
    // Another computer is told what is missing.
    let b = Client::new().await;
    let source = ImportSource::File { path: a.export(None, ALL).await };
    assert_eq!(repo::inspect_import(&b.app, source).await.unwrap().missing_secrets.len(), 2);
}

#[tokio::test]
async fn commands_and_postman_collections_become_requests() {
    let a = Client::new().await;
    let command = "curl https://x.test/items -H 'Authorization: Bearer canary'".to_owned();
    let source = ImportSource::Curl { command: command.clone(), collection: None };
    let id = repo::import(&a.app, source, HashMap::new()).await.unwrap().first.unwrap();
    assert!(matches!(a.request(id).await.auth, Auth::Bearer { token: SecretOrText::Secret { .. } }));

    let collection = a.tree().await.into_iter().find(|node| node.id == id).unwrap().parent;
    let source = ImportSource::Curl { command, collection };
    let report = repo::import(&a.app, source, HashMap::new()).await.unwrap();
    assert_eq!((report.added, a.tree().await.len()), (1, 4));

    let path = a.folder.path().join("postman.json");
    let text = r#"{ "info": { "name": "P", "schema": "https://x/collection/v2.1.0/collection.json" },
        "variable": [{ "key": "password", "value": "canary" }],
        "item": [{ "name": "R", "request": { "method": "POST", "url": "{{host}}/a" } }] }"#;
    std::fs::write(&path, text).unwrap();
    assert_eq!(a.import(&path, &[]).await.unwrap().added, 3);
    let path = a.export(None, ALL).await;
    assert!(!contents(&path).values().any(|bytes| String::from_utf8_lossy(bytes).contains("canary")));
}

#[tokio::test]
async fn backups_are_written_when_something_changed() {
    use apioteam_core::backup::{BackupSettings, backup, run_backup, set_backup};
    let client = Client::new().await;
    let sample = client.sample().await;
    let folder = tempfile::tempdir().unwrap();
    assert_eq!(run_backup(&client.app, true).await.unwrap(), None);
    let settings = BackupSettings { folder: folder.path().to_string_lossy().into(), keep: 2 };
    client.app.write(move |db, _| set_backup(db, Some(settings))).await.unwrap();

    let path = run_backup(&client.app, false).await.unwrap().unwrap();
    let status = client.app.read(backup).await.unwrap().unwrap();
    assert!(status.last_backup_at.is_some());
    // Made a moment ago.
    client.draft(sample.request, RequestContent { method: "PATCH".into(), ..Default::default() }).await;
    assert_eq!(run_backup(&client.app, false).await.unwrap(), None);
    let old =
        |db: &rusqlite::Transaction<'_>| Ok(db.execute("UPDATE repository SET last_synced_at = 0", [])?);
    client.app.write(move |db, _| old(db)).await.unwrap();
    assert!(run_backup(&client.app, false).await.unwrap().is_some());
    // Old, but nothing changed since.
    client.app.write(move |db, _| old(db)).await.unwrap();
    assert_eq!(run_backup(&client.app, false).await.unwrap(), None);

    // Everything comes back on another computer.
    let other = Client::new().await;
    other.import(&path, &[]).await.unwrap();
    let names = |nodes: Vec<TreeNode>| nodes.into_iter().map(|node| node.name).collect::<Vec<_>>();
    assert_eq!(names(other.tree().await), names(client.tree().await));

    folder.close().unwrap();
    let result = run_backup(&client.app, true).await;
    assert!(matches!(result, Err(Error::FolderMissing(_))));
}
