//! Measures large bodies against a server on this computer:
//! `cargo run --release --example measure -- 5000` (megabytes; needs three
//! times as much space in the temporary folder).

#![allow(clippy::unwrap_used)]

use apioteam_core::app::App;
use apioteam_core::db::location::Paths;
use apioteam_core::domain::*;
use apioteam_core::library::{self, Action};
use apioteam_core::secrets::KeyStore;
use apioteam_core::{files, http, responses};
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use uuid::Uuid;

struct NoKeys;

impl KeyStore for NoKeys {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
    fn save(&self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// Text that does not compress to nothing.
fn block(seed: &mut u64) -> Vec<u8> {
    let mut data = Vec::with_capacity(1 << 20);
    while data.len() < 1 << 20 {
        *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        data.extend_from_slice(format!("{seed:016x}{:016x}\n", seed.rotate_left(13)).as_bytes());
    }
    data.truncate(1 << 20);
    data
}

async fn create(app: &App, kind: ObjectKind, parent: Option<Uuid>) -> Uuid {
    let action = Action::Create { kind, parent, name: "x".into() };
    app.write(move |db, client| library::apply(db, client, action)).await.unwrap().id
}

#[tokio::main]
async fn main() {
    let megabytes: usize = std::env::args().nth(1).and_then(|text| text.parse().ok()).unwrap_or(500);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = vec![0; 1 << 16];
                let count = socket.read(&mut buffer).await.unwrap();
                let head = String::from_utf8_lossy(&buffer[..count]).into_owned();
                if head.starts_with("GET") {
                    let length = megabytes << 20;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {length}\r\n\r\n"
                    );
                    socket.write_all(head.as_bytes()).await.unwrap();
                    let mut seed = 1;
                    for _ in 0..megabytes {
                        socket.write_all(&block(&mut seed)).await.unwrap();
                    }
                } else {
                    let (start, body) = head.split_once("\r\n\r\n").unwrap();
                    let length = start.lines().find_map(|line| {
                        line.to_lowercase().strip_prefix("content-length: ")?.parse::<usize>().ok()
                    });
                    let mut left = length.unwrap() - body.len();
                    while left > 0 {
                        left -= socket.read(&mut buffer).await.unwrap();
                    }
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                }
            });
        }
    });

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_path_buf();
    let app = App::with_keys(Paths { config_dir: path.clone(), data_dir: path.clone() }, Box::new(NoKeys));
    app.open().await.unwrap();
    let project = create(&app, ObjectKind::Project, None).await;
    let collection = create(&app, ObjectKind::Collection, Some(project)).await;
    let id = create(&app, ObjectKind::Request, Some(collection)).await;
    let content = RequestContent { url, ..Default::default() };
    let first = content.clone();
    app.write(move |db, _| library::save_draft(db, id, &first)).await.unwrap();

    let time = Instant::now();
    let response = http::send(&app, id, |_| {}).await.unwrap();
    assert!(response.error.is_none(), "{:?}", response.error);
    println!("{megabytes} MB received and stored in {:.1?}", time.elapsed());

    let size = (megabytes as u64) << 20;
    let mut slowest = std::time::Duration::ZERO;
    for step in 0..100 {
        let time = Instant::now();
        app.read(move |db| http::view(db, response.id, size / 100 * step, false)).await.unwrap();
        slowest = slowest.max(time.elapsed());
    }
    println!("slowest of 100 views across the body: {slowest:.1?}");

    let time = Instant::now();
    let saved = path.join("saved.txt");
    let target = saved.clone();
    app.read(move |db| responses::save_body(db, response.id, &target)).await.unwrap();
    assert_eq!(std::fs::metadata(&saved).unwrap().len(), size);
    println!("saved to a file in {:.1?}", time.elapsed());

    let time = Instant::now();
    app.close().await;
    app.open().await.unwrap();
    println!(
        "database of {} MB opened in {:.1?}",
        std::fs::metadata(path.join("apioteam.db")).unwrap().len() >> 20,
        time.elapsed()
    );

    let file = files::add(&app, id, saved, Some(false)).await.unwrap();
    let post = RequestContent { method: "POST".into(), body: Body::Binary { file }, ..content };
    app.write(move |db, _| library::save_draft(db, id, &post)).await.unwrap();
    let time = Instant::now();
    let response = http::send(&app, id, |_| {}).await.unwrap();
    assert_eq!(response.status, Some(200), "{:?}", response.error);
    println!("sent from disk in {:.1?}", time.elapsed());
    app.close().await;
}
