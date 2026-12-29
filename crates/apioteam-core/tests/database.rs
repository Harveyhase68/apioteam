//! Guarantees that must hold for the whole application: crashes and relocation.

#![allow(clippy::unwrap_used)]

use apioteam_core::Error;
use apioteam_core::app::App;
use apioteam_core::db::{Database, IfMissing, location::Paths};
use apioteam_core::preferences::{Preferences, Theme};
use rusqlite::params;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::tempdir;
use uuid::Uuid;

fn paths(folder: &Path) -> Paths {
    Paths { config_dir: folder.join("config"), data_dir: folder.join("data") }
}

async fn add_project(db: &Database, name: String) -> apioteam_core::Result<()> {
    db.write(move |t| {
        t.execute(
            "INSERT INTO project (id, created_at, updated_at, updated_by, name) VALUES (?1, 0, 0, '', ?2)",
            params![Uuid::now_v7().to_string(), name],
        )?;
        Ok(())
    })
    .await
}

async fn project_names(db: &Database) -> Vec<String> {
    db.read(|c| {
        let mut statement = c.prepare("SELECT name FROM project ORDER BY id")?;
        Ok(statement.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?)
    })
    .await
    .unwrap()
}

/// Not a test of its own: the process that `a_killed_process_loses_no_confirmed_write` kills.
#[tokio::test]
async fn crash_helper() {
    let Ok(path) = std::env::var("APIOTEAM_CRASH_DB") else { return };
    let db = Database::open(Path::new(&path), IfMissing::Create).unwrap();
    // Ends by being killed; the limit only stops a forgotten process.
    for n in 0..1_000_000 {
        let name = format!("{n}-{}", "x".repeat(20_000));
        add_project(&db, name).await.unwrap();
        println!("confirmed {n}");
    }
}

#[tokio::test]
async fn a_killed_process_loses_no_confirmed_write() {
    let folder = tempdir().unwrap();
    let path = folder.path().join("crash.db");
    let mut expected = 0;
    for round in 0..5 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash_helper", "--nocapture"])
            .env("APIOTEAM_CRASH_DB", &path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut confirmed = 0;
        for line in BufReader::new(child.stdout.take().unwrap()).lines() {
            if line.unwrap().contains("confirmed ") {
                confirmed += 1;
                if confirmed == 20 + round * 7 {
                    child.kill().unwrap();
                }
            }
        }
        child.wait().unwrap();
        expected += confirmed;

        let db = Database::open(&path, IfMissing::Fail).unwrap();
        assert!(db.recovered());
        assert_eq!(db.check().await.unwrap(), None);
        let found = project_names(&db).await.len();
        // At most one more: saved, but killed before it could be reported.
        assert!((expected..=expected + 1).contains(&found), "{found} rows, {expected} confirmed");
        expected = found;
    }
}

#[tokio::test]
async fn relocation_keeps_every_row_while_writes_continue() {
    let folder = tempdir().unwrap();
    let app = App::new(paths(folder.path()));
    app.open().await.unwrap();
    app.set_preferences(Preferences { theme: Theme::Dark, ..Default::default() }).await.unwrap();
    let client = app.database().await.unwrap().client_id();

    let writer = tokio::spawn({
        let app = app.clone();
        async move {
            for n in 0..200 {
                add_project(&app.database().await.unwrap(), n.to_string()).await.unwrap();
            }
        }
    });
    let target = folder.path().join("Neuer Ordner ä.db");
    let moved = app.relocate(target.clone()).await.unwrap();
    writer.await.unwrap();

    assert_eq!(moved.database.path, target.display().to_string());
    assert!(Path::new(&moved.old_path).exists());
    let names = project_names(&app.database().await.unwrap()).await;
    assert_eq!(names, (0..200).map(|n| n.to_string()).collect::<Vec<_>>());

    app.close().await;
    let restarted = App::new(paths(folder.path()));
    assert_eq!(restarted.open().await.unwrap().path, target.display().to_string());
    assert_eq!(restarted.preferences().await.unwrap().theme, Theme::Dark);
    assert_eq!(restarted.database().await.unwrap().client_id(), client);
}

#[tokio::test]
async fn a_failed_relocation_keeps_the_current_database() {
    let folder = tempdir().unwrap();
    let app = App::new(paths(folder.path()));
    let before = app.open().await.unwrap();
    let occupied = folder.path().join("occupied.db");
    std::fs::write(&occupied, "important").unwrap();
    assert!(matches!(app.relocate(occupied.clone()).await, Err(Error::TargetExists(_))));
    assert!(app.relocate(folder.path().join("no/such/folder.db")).await.is_err());
    assert_eq!(std::fs::read_to_string(occupied).unwrap(), "important");
    assert_eq!(app.open().await.unwrap(), before);
    add_project(&app.database().await.unwrap(), "still works".into()).await.unwrap();
}

#[tokio::test]
async fn a_missing_database_can_be_replaced_deliberately() {
    let folder = tempdir().unwrap();
    let app = App::new(paths(folder.path()));
    let path = app.open().await.unwrap().path;
    app.close().await;
    std::fs::remove_file(&path).unwrap();

    let app = App::new(paths(folder.path()));
    assert!(matches!(app.open().await, Err(Error::DatabaseMissing(_))));
    assert!(matches!(app.preferences().await, Err(Error::DatabaseClosed)));
    app.create_new().await.unwrap();
    assert_eq!(app.preferences().await.unwrap(), Preferences::default());
    let second = app.create_new().await.unwrap();
    assert!(second.path.ends_with("apioteam-2.db"));
    app.open_other(path.into()).await.unwrap();
}
