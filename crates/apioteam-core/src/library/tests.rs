use super::*;
use crate::db::{Database, IfMissing};
use crate::domain::{Field, RequestContent, SortMode};
use tempfile::{TempDir, tempdir};

struct Library {
    db: Connection,
    client: Uuid,
    _folder: TempDir,
}

impl Library {
    fn new() -> Self {
        let folder = tempdir().unwrap();
        let path = folder.path().join("a.db");
        let client = Database::open(&path, IfMissing::Create).unwrap().client_id();
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        Self { db, client, _folder: folder }
    }
    fn apply(&self, action: Action) -> Applied {
        self.try_apply(action).unwrap()
    }
    fn try_apply(&self, action: Action) -> Result<Applied> {
        apply(&self.db, self.client, action)
    }
    fn create(&self, kind: ObjectKind, parent: Option<Uuid>, name: &str) -> Uuid {
        self.apply(Action::Create { kind, parent, name: name.into() }).id
    }
    /// A project with one collection.
    fn collection(&self) -> (Uuid, Uuid) {
        let project = self.create(ObjectKind::Project, None, "P");
        (project, self.create(ObjectKind::Collection, Some(project), "C"))
    }
    fn requests(&self, parent: Uuid, names: &[&str]) -> Vec<Uuid> {
        names.iter().map(|name| self.create(ObjectKind::Request, Some(parent), name)).collect()
    }
    fn node(&self, id: Uuid) -> TreeNode {
        tree::node(&self.db, id).unwrap()
    }
    fn snapshot(&self) -> Vec<TreeNode> {
        let mut nodes = tree(&self.db).unwrap();
        nodes.sort_by_key(|node| node.id);
        nodes
    }
    fn revision(&self, id: Uuid) -> i64 {
        let kind = locate(&self.db, id).unwrap().kind;
        self.db
            .query_row(
                &format!("SELECT revision FROM {} WHERE id = ?1", table(kind)),
                [id.to_string()],
                |r| r.get(0),
            )
            .unwrap()
    }
    fn manual_order(&self, parent: Uuid) -> String {
        let mut nodes = tree(&self.db).unwrap();
        nodes.retain(|n| n.parent == Some(parent));
        nodes.sort_by(|a, b| a.sort_key.cmp(&b.sort_key));
        assert!(order::is_valid(nodes.iter().map(|n| n.sort_key.as_str())));
        nodes.into_iter().map(|n| n.name).collect()
    }
}

fn with_url(url: &str) -> RequestContent {
    RequestContent { url: url.into(), ..Default::default() }
}

#[test]
fn every_state_is_reported() {
    let lib = Library::new();
    let (project, collection) = lib.collection();
    let id = lib.requests(collection, &["R"])[0];
    assert_eq!(lib.node(collection).states, []);
    assert_eq!(lib.node(id).states, [ItemState::New]);
    assert_eq!(
        save_draft(&lib.db, id, &with_url("a")).unwrap().states,
        [ItemState::New, ItemState::Modified]
    );
    assert_eq!(commit(&lib.db, lib.client, id).unwrap().states, []);
    assert_eq!(save_draft(&lib.db, id, &with_url("b")).unwrap().states, [ItemState::Modified]);
    assert_eq!(discard_draft(&lib.db, id).unwrap().states, []);

    let repository = Uuid::now_v7().to_string();
    lib.db
        .execute(
            "INSERT INTO repository (id, name, provider, config, purpose) VALUES (?1, '', '', '{}', 'sync')",
            [&repository],
        )
        .unwrap();
    lib.db
        .execute("UPDATE project SET repository_id = ?1 WHERE id = ?2", [&repository, &project.to_string()])
        .unwrap();
    assert_eq!(lib.node(id).states, [ItemState::Waiting]);
    lib.db
        .execute(
            "INSERT INTO sync_base (repository_id, object_id, kind, revision, content_hash)
             SELECT ?1, id, 'request', revision, content_hash FROM request",
            [&repository],
        )
        .unwrap();
    assert_eq!(lib.node(id).states, []);
    lib.db
        .execute(
            "INSERT INTO conflict (id, repository_id, object_id, kind, reason, detected_at)
             VALUES (?1, ?2, ?3, 'request', 'both_modified', 0)",
            [&Uuid::now_v7().to_string(), &repository, &id.to_string()],
        )
        .unwrap();
    save_draft(&lib.db, id, &with_url("c")).unwrap();
    assert_eq!(lib.node(id).states, [ItemState::Conflict, ItemState::Modified]);
}

#[test]
fn only_commits_create_revisions() {
    let lib = Library::new();
    let (_, collection) = lib.collection();
    let id = lib.requests(collection, &["R"])[0];
    assert_eq!((lib.revision(collection), lib.revision(id)), (1, 0));
    commit(&lib.db, lib.client, id).unwrap();
    commit(&lib.db, lib.client, id).unwrap();
    assert_eq!(lib.revision(id), 1, "saving without changes");

    let mut edited = with_url("https://a.example");
    edited.method = "PURGE".into();
    edited.query = vec![Field { name: "q".into(), value: None, enabled: false, description: String::new() }];
    let node = save_draft(&lib.db, id, &edited).unwrap();
    assert_eq!(node.method.as_deref(), Some("PURGE"));
    assert_eq!(request(&lib.db, id).unwrap().content, edited);
    assert_eq!(lib.revision(id), 1, "drafts are not revisions");
    commit(&lib.db, lib.client, id).unwrap();
    assert_eq!(request(&lib.db, id).unwrap().content, edited);
    assert_eq!(lib.revision(id), 2);

    save_draft(&lib.db, id, &with_url("x")).unwrap();
    assert_eq!(save_draft(&lib.db, id, &edited).unwrap().states, [], "typing back removes the draft");
}

#[test]
fn a_draft_survives_renaming_and_moving() {
    let lib = Library::new();
    let (project, collection) = lib.collection();
    let other = lib.create(ObjectKind::Collection, Some(project), "D");
    let id = lib.requests(collection, &["R"])[0];
    commit(&lib.db, lib.client, id).unwrap();
    save_draft(&lib.db, id, &with_url("draft")).unwrap();
    lib.apply(Action::Rename { id, name: " New name ".into() });
    lib.apply(Action::Move { id, parent: other, position: Position::Sorted });
    assert_eq!(request(&lib.db, id).unwrap().content.url, "draft");
    commit(&lib.db, lib.client, id).unwrap();
    let saved = request(&lib.db, id).unwrap();
    assert_eq!((saved.name.as_str(), saved.collection_id, saved.meta.revision), ("New name", other, 4));
}

#[test]
fn an_outdated_draft_is_kept_and_not_committed() {
    let lib = Library::new();
    let (_, collection) = lib.collection();
    let id = lib.requests(collection, &["R"])[0];
    commit(&lib.db, lib.client, id).unwrap();
    save_draft(&lib.db, id, &with_url("mine")).unwrap();
    // As a synchronization would do it.
    let mut other = committed(&lib.db, id).unwrap();
    other.set_content((&with_url("theirs")).into()).unwrap();
    overwrite(&lib.db, &other).unwrap();
    assert!(matches!(commit(&lib.db, lib.client, id), Err(Error::DraftOutdated)));
    assert_eq!(request(&lib.db, id).unwrap().content.url, "mine");
}

#[test]
fn ordering_by_hand() {
    let lib = Library::new();
    let (_, collection) = lib.collection();
    let ids = lib.requests(collection, &["a", "b", "c", "d"]);
    // Newest first is "dcba"; the visible order must be kept.
    lib.apply(Action::Move { id: ids[0], parent: collection, position: Position::Before { id: ids[2] } });
    assert_eq!(lib.node(collection).sort, Some(SortMode::Manual));
    assert_eq!(lib.manual_order(collection), "dacb");
    let one = lib.apply(Action::Move { id: ids[3], parent: collection, position: Position::Last });
    assert_eq!(lib.manual_order(collection), "acbd");
    assert_eq!(one.updated.len(), 1, "later moves change only the moved item");
    lib.requests(collection, &["new"]);
    assert_eq!(lib.manual_order(collection), "newacbd");
    lib.apply(Action::SetSort { id: collection, sort: SortMode::Name });
    lib.apply(Action::SetSort { id: collection, sort: SortMode::Manual });
    assert_eq!(lib.manual_order(collection), "abcdnew");
}

#[test]
fn names_sort_without_case_and_accents() {
    let mut names = ["zebra", "Äpfel", "apfel 2", "Birne"];
    names.sort_by_key(|name| tree::sort_name(name));
    assert_eq!(names, ["Äpfel", "apfel 2", "Birne", "zebra"]);
}

#[test]
fn every_action_can_be_undone_and_redone() {
    let lib = Library::new();
    let (project, collection) = lib.collection();
    let other = lib.create(ObjectKind::Collection, Some(project), "D");
    let ids = lib.requests(collection, &["a", "b", "c"]);
    commit(&lib.db, lib.client, ids[1]).unwrap();
    save_draft(&lib.db, ids[2], &with_url("draft")).unwrap();
    let visible = |nodes: &[TreeNode]| {
        // Keys only matter while the order is manual.
        let mut nodes = nodes.to_vec();
        let newest: Vec<_> =
            nodes.iter().filter(|n| n.sort == Some(SortMode::Newest)).map(|n| n.id).collect();
        nodes
            .iter_mut()
            .filter(|n| n.parent.is_some_and(|p| newest.contains(&p)))
            .for_each(|n| n.sort_key.clear());
        nodes
    };
    for action in [
        Action::Create { kind: ObjectKind::Request, parent: Some(other), name: "x".into() },
        Action::Rename { id: ids[1], name: "renamed".into() },
        Action::Move { id: ids[0], parent: other, position: Position::Sorted },
        Action::Move { id: ids[0], parent: other, position: Position::Last },
        Action::Move { id: ids[0], parent: collection, position: Position::Before { id: ids[2] } },
        Action::SetSort { id: collection, sort: SortMode::Name },
        Action::Delete { id: ids[2] },
        Action::Delete { id: collection },
        Action::Delete { id: project },
    ] {
        let before = lib.snapshot();
        let done = lib.apply(action.clone());
        let after = lib.snapshot();
        assert_ne!(before, after, "{action:?}");
        let undone = lib.apply(done.undo);
        assert_eq!(visible(&lib.snapshot()), visible(&before), "undo {action:?}");
        let redone = lib.apply(undone.undo);
        assert_eq!(visible(&lib.snapshot()), visible(&after), "redo {action:?}");
        lib.apply(redone.undo);
        assert_eq!(visible(&lib.snapshot()), visible(&before), "undo again {action:?}");
    }
    assert_eq!(request(&lib.db, ids[2]).unwrap().content.url, "draft");
}

#[test]
fn the_trash_keeps_separate_deletions_apart() {
    let lib = Library::new();
    let (project, collection) = lib.collection();
    let ids = lib.requests(collection, &["first", "second"]);
    lib.apply(Action::Delete { id: ids[0] });
    lib.apply(Action::Delete { id: project });
    let items = trash(&lib.db).unwrap();
    let summary: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.contains, i.path.join("/"))).collect();
    assert_eq!(summary, [("P", 2, String::new()), ("first", 0, "P/C".into())]);

    assert!(
        matches!(lib.try_apply(Action::Restore { id: ids[0] }), Err(Error::ParentDeleted(name)) if name == "C")
    );
    lib.apply(Action::Restore { id: project });
    assert_eq!(lib.snapshot().len(), 3, "the request deleted earlier stays in the trash");
    lib.apply(Action::Restore { id: ids[0] });
    assert!(trash(&lib.db).unwrap().is_empty());
}

#[test]
fn emptying_the_trash_removes_content_but_reserves_the_ids() {
    let lib = Library::new();
    let (project, collection) = lib.collection();
    let ids = lib.requests(collection, &["a", "b"]);
    save_draft(&lib.db, ids[0], &with_url("draft")).unwrap();
    save_draft(&lib.db, ids[1], &with_url("draft")).unwrap();
    lib.apply(Action::Delete { id: ids[0] });
    remove_expired(&lib.db).unwrap();
    assert_eq!(trash(&lib.db).unwrap().len(), 1, "not yet 30 days old");
    empty_trash(&lib.db).unwrap();
    let count = |table: &str| -> i64 {
        lib.db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    };
    assert_eq!((count("request"), count("draft"), count("tombstone")), (1, 1, 1));

    lib.apply(Action::Delete { id: project });
    lib.db.execute("UPDATE tombstone SET deleted_at = 1", []).unwrap();
    remove_expired(&lib.db).unwrap();
    assert_eq!((count("project"), count("request"), count("draft"), count("tombstone")), (0, 0, 0, 4));
}

#[test]
fn invalid_actions_change_nothing() {
    let lib = Library::new();
    let (project, collection) = lib.collection();
    let id = lib.requests(collection, &["R"])[0];
    let before = lib.snapshot();
    let create = |kind, parent, name: &str| Action::Create { kind, parent, name: name.into() };
    for action in [
        create(ObjectKind::Request, Some(project), "x"),
        create(ObjectKind::Collection, None, "x"),
        create(ObjectKind::Project, Some(project), "x"),
        create(ObjectKind::Request, Some(collection), "  "),
        Action::Rename { id, name: "\t".into() },
        Action::Rename { id: Uuid::now_v7(), name: "x".into() },
        Action::Move { id, parent: project, position: Position::Last },
        Action::Move { id: project, parent: project, position: Position::Last },
        Action::SetSort { id, sort: SortMode::Name },
        Action::Restore { id },
    ] {
        assert!(lib.try_apply(action.clone()).is_err(), "{action:?}");
    }
    assert_eq!(lib.snapshot(), before);
}

#[test]
fn open_tabs_are_remembered_without_deleted_requests() {
    let lib = Library::new();
    let (_, collection) = lib.collection();
    let ids = lib.requests(collection, &["a", "b", "c"]);
    let tabs = OpenTabs { items: vec![ids[2], ids[0], ids[1]], active: Some(ids[0]) };
    set_open_tabs(&lib.db, &tabs).unwrap();
    assert_eq!(open_tabs(&lib.db).unwrap(), tabs);
    lib.apply(Action::Delete { id: ids[0] });
    assert_eq!(open_tabs(&lib.db).unwrap(), OpenTabs { items: vec![ids[2], ids[1]], active: None });
}

#[test]
fn ten_thousand_requests_stay_fast() {
    let lib = Library::new();
    let (_, collection) = lib.collection();
    lib.db
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10000)
             INSERT INTO request (id, collection_id, created_at, updated_at, updated_by, name)
             SELECT printf('019b6a13-3c00-7d41-8e55-%012d', i), ?1, i, i, ?2, 'Request ' || i FROM n",
            [collection.to_string(), lib.client.to_string()],
        )
        .unwrap();
    let start = std::time::Instant::now();
    assert_eq!(tree(&lib.db).unwrap().len(), 10_002);
    let whole_tree = start.elapsed();
    let start = std::time::Instant::now();
    let id = Uuid::parse_str("019b6a13-3c00-7d41-8e55-000000005000").unwrap();
    save_draft(&lib.db, id, &with_url("x")).unwrap();
    let one_draft = start.elapsed();
    println!("tree {whole_tree:?}, draft {one_draft:?}");
    // Generous, because tests run unoptimized; a full scan per row would take minutes.
    assert!(whole_tree.as_millis() < 3000 && one_draft.as_millis() < 500);
}

#[test]
fn a_copy_has_the_same_content_drafts_and_order() {
    let lib = Library::new();
    let (project, collection) = lib.collection();
    let ids = lib.requests(collection, &["new", "saved", "edited"]);
    save_draft(&lib.db, ids[1], &with_url("saved")).unwrap();
    commit(&lib.db, lib.client, ids[1]).unwrap();
    commit(&lib.db, lib.client, ids[2]).unwrap();
    let edited = RequestContent { method: "POST".into(), ..with_url("draft") };
    save_draft(&lib.db, ids[2], &edited).unwrap();
    let before = lib.snapshot();

    let copied = lib.apply(Action::Copy { id: project });
    assert_eq!(copied.updated.len(), 5);
    assert_eq!(copied.updated[0].name, "P - copy");
    let names = |parent| {
        let context = lib
            .db
            .prepare("SELECT name FROM request WHERE collection_id = ?1 ORDER BY created_at DESC, id DESC");
        context
            .unwrap()
            .query_map([parent], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    let copy = copied.updated.iter().find(|n| n.kind == ObjectKind::Collection).unwrap().id;
    assert_eq!(names(copy.to_string()), names(collection.to_string()));
    let find = |name: &str| copied.updated.iter().find(|n| n.name == name).unwrap();
    assert_eq!(find("new").states, [ItemState::New]);
    assert_eq!(find("saved").states, []);
    assert_eq!(find("edited").states, [ItemState::Modified]);
    assert_eq!(find("edited").method.as_deref(), Some("POST"));
    assert_eq!(request(&lib.db, find("edited").id).unwrap().content, edited);

    // Independent of the original, and undone as a whole.
    save_draft(&lib.db, find("saved").id, &with_url("other")).unwrap();
    assert_eq!(request(&lib.db, ids[1]).unwrap().content, with_url("saved"));
    let undone = lib.apply(copied.undo);
    assert_eq!(undone.removed.len(), 5);
    assert_eq!(lib.snapshot(), before);
}

#[test]
fn copies_are_numbered_and_stay_next_to_the_original() {
    let lib = Library::new();
    let (_, collection) = lib.collection();
    let ids = lib.requests(collection, &["b", "a"]);
    lib.apply(Action::SetSort { id: collection, sort: SortMode::Manual });
    let copy = |id| lib.apply(Action::Copy { id });
    let first = copy(ids[1]);
    assert_eq!(first.updated.last().unwrap().name, "a - copy");
    assert_eq!(copy(ids[1]).updated.last().unwrap().name, "a - copy 2");
    assert_eq!(copy(first.id).updated.last().unwrap().name, "a - copy 3");
    assert_eq!(lib.manual_order(collection), "aa - copy 2a - copya - copy 3b");
}

#[test]
fn containers_have_drafts_too() {
    let lib = Library::new();
    let (project, collection) = lib.collection();
    let variable = crate::domain::Variable {
        name: "base".into(),
        value: crate::domain::SecretOrText::Text("https://x.test".into()),
    };
    let edited = crate::domain::Content::Collection(crate::domain::CollectionContent {
        variables: vec![variable],
        ..Default::default()
    });
    assert_eq!(save_draft(&lib.db, collection, edited.clone()).unwrap().states, [ItemState::Modified]);
    // Changes made in the tree meanwhile are not reverted by the draft.
    lib.apply(Action::SetSort { id: collection, sort: SortMode::Name });
    lib.apply(Action::Rename { id: collection, name: "Renamed".into() });
    let copy = lib.apply(Action::Copy { id: project });
    commit(&lib.db, lib.client, collection).unwrap();
    let node = lib.node(collection);
    assert_eq!((node.sort, node.name.as_str(), node.states.len()), (Some(SortMode::Name), "Renamed", 0));
    let variables = |id| match content(&lib.db, id).unwrap() {
        crate::domain::Content::Collection(content) => content.variables,
        _ => panic!("not a collection"),
    };
    let copied = copy.updated.iter().find(|n| n.kind == ObjectKind::Collection).unwrap();
    assert_eq!(copied.states, [ItemState::Modified]);
    assert_eq!((variables(collection).len(), variables(copied.id).len()), (1, 1));
    assert!(save_draft(&lib.db, project, edited).is_err(), "wrong kind");
}
