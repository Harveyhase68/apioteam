//! Sends requests and stores what comes back.

mod prepare;
mod view;

pub use prepare::{DefaultHeader, DefaultHeaderState, default_headers};
pub use view::{BodyKind, BodyView, view};

use crate::app::App;
use crate::db::{Database, location};
use crate::domain::{Outcome, Redirect, RequestContent, SentRequest, Timing, now, to_millis};
use crate::responses::{self, CHUNK_SIZE, ResponseInfo};
use crate::{Error, Result, library};
use async_compression::tokio::bufread::{BrotliDecoder, GzipDecoder, ZlibDecoder, ZstdDecoder};
use futures_util::StreamExt;
use prepare::{Prepared, entries, host, prepare, redact_url};
use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{Client, Method, StatusCode, Url, Version, redirect::Policy};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncRead, AsyncReadExt, BufReader};
use tokio::sync::watch;
use tokio_util::io::StreamReader;
use uuid::Uuid;

const MAX_REDIRECTS: usize = 10;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Written to the database at once.
const BATCH: usize = 16 * CHUNK_SIZE;
/// Receiving stops before the disk is full.
const DISK_RESERVE: u64 = 256 * 1024 * 1024;

/// Connections and running requests.
#[derive(Default)]
pub struct Http {
    checked: OnceLock<Client>,
    unchecked: OnceLock<Client>,
    running: Mutex<HashMap<Uuid, watch::Sender<bool>>>,
}

impl Http {
    /// Stops a running request. What has arrived is kept.
    pub fn cancel(&self, request: Uuid) {
        if let Some(stop) = self.running().get(&request) {
            stop.send_replace(true);
        }
    }

    pub fn cancel_all(&self) {
        for stop in self.running().values() {
            stop.send_replace(true);
        }
    }

    fn running(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, watch::Sender<bool>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Clients are kept, because they hold open connections.
    fn client(&self, verify_tls: bool) -> Result<Client> {
        let slot = if verify_tls { &self.checked } else { &self.unchecked };
        if let Some(client) = slot.get() {
            return Ok(client.clone());
        }
        let client = Client::builder()
            .redirect(Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .http1_title_case_headers()
            .tls_danger_accept_invalid_certs(!verify_tls)
            .build()
            .map_err(|error| Error::InvalidRequest(describe(&error)))?;
        Ok(slot.get_or_init(|| client).clone())
    }
}

/// Marks a request as running until it is dropped.
struct Running<'a> {
    http: &'a Http,
    request: Uuid,
    stop: watch::Receiver<bool>,
}

impl<'a> Running<'a> {
    fn start(http: &'a Http, request: Uuid) -> Result<Self> {
        let mut running = http.running();
        if running.contains_key(&request) {
            return Err(Error::AlreadySending);
        }
        let (sender, stop) = watch::channel(false);
        running.insert(request, sender);
        Ok(Self { http, request, stop })
    }

    async fn stopped(&self) {
        let _ = self.stop.clone().wait_for(|stop| *stop).await;
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.http.running().remove(&self.request);
    }
}

/// Sends the request as it is shown, including unsaved edits. `progress`
/// receives the number of body bytes so far.
///
/// Failures of the network are results and part of the history. An error means
/// that nothing was sent or that storing failed.
pub async fn send(app: &App, request: Uuid, progress: impl Fn(u64) + Send) -> Result<ResponseInfo> {
    // Also keeps the database from being moved in the meantime.
    let database = app.database().await?;
    let running = Running::start(&app.http, request)?;
    let content = database.read(move |db| library::request(db, request)).await?.content;
    let prepared = prepare(&content)?;
    let client = app.http.client(content.settings.verify_tls.unwrap_or(true))?;

    let started = Instant::now();
    let limit = content.settings.timeout_ms.filter(|ms| *ms > 0).map(Duration::from_millis);
    let interrupted = async {
        let timeout = async {
            match limit {
                Some(limit) => tokio::time::sleep(limit).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = running.stopped() => (Outcome::Cancelled, "Cancelled.".to_string()),
            () = timeout => (Outcome::Failed, format!("No complete response within {} ms.", limit.unwrap_or_default().as_millis())),
        }
    };
    tokio::pin!(interrupted);

    let mut info = ResponseInfo {
        id: Uuid::now_v7(),
        request_id: request,
        outcome: Outcome::Failed,
        error: None,
        status: None,
        http_version: None,
        sent: SentRequest {
            method: prepared.method.to_string(),
            url: redact_url(&prepared.url),
            headers: Vec::new(),
            redirects: Vec::new(),
        },
        headers: Vec::new(),
        content_type: None,
        wire_size: 0,
        body_size: 0,
        timing: Timing { total_us: 0, first_byte_us: None },
        received_at: to_millis(now()),
    };

    let mut sent = info.sent.clone();
    let exchange = exchange(&client, prepared, &content, &mut sent);
    let answer = tokio::select! {
        answer = exchange => answer.map_err(|error| (Outcome::Failed, error)),
        stopped = &mut interrupted => Err(stopped),
    };
    info.sent = sent;
    let elapsed = || started.elapsed().as_micros() as u64;
    let response = match answer {
        Ok(response) => response,
        Err((outcome, error)) => {
            info.outcome = outcome;
            info.error = Some(error);
            info.timing.total_us = elapsed();
            let stored = info.clone();
            database.write(move |db| responses::insert(db, &stored, false)).await?;
            return Ok(info);
        }
    };

    info.timing.first_byte_us = Some(elapsed());
    info.status = Some(response.status().as_u16());
    info.http_version = Some(version_name(response.version()).into());
    info.headers = entries(response.headers(), false);
    let text = |name| response.headers().get(name).and_then(|value: &HeaderValue| value.to_str().ok());
    info.content_type = text(header::CONTENT_TYPE).map(Into::into);
    let encodings = text(header::CONTENT_ENCODING).unwrap_or_default().to_ascii_lowercase();
    // Until everything has arrived. A crash leaves it like this.
    info.outcome = Outcome::Partial;
    let stored = info.clone();
    let body =
        database.write(move |db| responses::insert(db, &stored, true)).await?.ok_or(Error::Panicked)?;

    let wire = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&wire);
    let stream = response.bytes_stream().map(move |part| match part {
        Ok(bytes) => {
            counter.fetch_add(bytes.len() as u64, Ordering::Relaxed);
            Ok(bytes)
        }
        Err(error) => Err(std::io::Error::other(describe(&error))),
    });
    let mut reader = decoder(Box::pin(StreamReader::new(stream)), &encodings);
    let mut writer =
        BodyWriter { database: &database, body, chunks: 0, size: 0, hash: blake3::Hasher::new() };
    let mut buffer = Vec::with_capacity(CHUNK_SIZE);
    let mut reported = Instant::now();
    let end = loop {
        let read = tokio::select! {
            read = reader.read_buf(&mut buffer) => read,
            stopped = &mut interrupted => break Some(stopped),
        };
        match read {
            Ok(0) => break None,
            Ok(_) => {}
            Err(error) => {
                break Some((Outcome::Partial, format!("The response is incomplete: {error}")));
            }
        }
        if buffer.len() >= BATCH {
            let rest = buffer.split_off(BATCH);
            writer.write(std::mem::replace(&mut buffer, rest)).await?;
            if location::available_space(database.path())? < DISK_RESERVE {
                break Some((Outcome::Partial, "Stopped, because the disk is almost full.".into()));
            }
        }
        if reported.elapsed() > Duration::from_millis(100) {
            reported = Instant::now();
            progress(writer.size + buffer.len() as u64);
        }
    };
    writer.write(buffer).await?;

    (info.outcome, info.error) = match end {
        None => (Outcome::Completed, None),
        // The headers did arrive, so this is not a failure without an answer.
        Some((Outcome::Failed, error)) => (Outcome::Partial, Some(error)),
        Some((outcome, error)) => (outcome, Some(error)),
    };
    info.timing.total_us = elapsed();
    info.wire_size = wire.load(Ordering::Relaxed) as i64;
    info.body_size = writer.size as i64;
    let hash = format!("blake3:{}", writer.hash.finalize());
    let stored = info.clone();
    database.write(move |db| responses::finish(db, &stored, body, &hash)).await?;
    Ok(info)
}

struct BodyWriter<'a> {
    database: &'a Database,
    body: i64,
    chunks: i64,
    size: u64,
    hash: blake3::Hasher,
}

impl BodyWriter<'_> {
    async fn write(&mut self, data: Vec<u8>) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        self.hash.update(&data);
        self.size += data.len() as u64;
        let (body, first) = (self.body, self.chunks);
        self.chunks += data.len().div_ceil(CHUNK_SIZE) as i64;
        self.database.write(move |db| responses::append(db, body, first, &data)).await
    }
}

/// Sends the request and follows redirects. `sent` describes the last attempt,
/// also if it fails.
async fn exchange(
    client: &Client,
    mut request: Prepared,
    content: &RequestContent,
    sent: &mut SentRequest,
) -> std::result::Result<reqwest::Response, String> {
    let follow = content.settings.follow_redirects.unwrap_or(true);
    loop {
        let mut builder =
            client.request(request.method.clone(), request.url.clone()).headers(request.headers.clone());
        if let Some(body) = &request.body {
            builder = builder.body(body.clone());
        }
        let built = builder.build().map_err(|error| describe(&error))?;
        sent.method = built.method().to_string();
        sent.url = redact_url(built.url());
        sent.headers = entries(&complete_headers(&request, built.headers()), true);
        let response = client.execute(built).await.map_err(|error| describe(&error))?;
        if response.version() == Version::HTTP_2 {
            sent.headers.retain(|header| header.name != "connection");
        }
        let Some(target) = redirect_target(&response).filter(|_| follow) else {
            return Ok(response);
        };
        if sent.redirects.len() == MAX_REDIRECTS {
            return Err(format!("Stopped after {MAX_REDIRECTS} redirects."));
        }
        sent.redirects.push(Redirect { status: response.status().as_u16(), from: sent.url.clone() });
        redirect(&mut request, response.status(), target);
    }
}

/// Adds what the HTTP library sends by itself.
fn complete_headers(request: &Prepared, headers: &HeaderMap) -> HeaderMap {
    let mut all = HeaderMap::new();
    let mut add = |name, value: Option<String>| {
        if let Some(value) = value.filter(|_| !headers.contains_key(&name)).and_then(|v| v.parse().ok()) {
            all.insert(name, value);
        }
    };
    add(header::HOST, host(&request.url));
    add(header::CONTENT_LENGTH, request.body.as_ref().map(|body| body.len().to_string()));
    for (name, value) in headers {
        all.append(name, value.clone());
    }
    all
}

fn redirect_target(response: &reqwest::Response) -> Option<Url> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = std::str::from_utf8(response.headers().get(header::LOCATION)?.as_bytes()).ok()?;
    response.url().join(location).ok().filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn redirect(request: &mut Prepared, status: StatusCode, target: Url) {
    let becomes_get = match status.as_u16() {
        303 => request.method != Method::HEAD,
        301 | 302 => request.method == Method::POST,
        _ => false,
    };
    if becomes_get {
        request.method = Method::GET;
        request.body = None;
        for name in [header::CONTENT_TYPE, header::CONTENT_LENGTH, header::CONTENT_ENCODING] {
            request.headers.remove(name);
        }
    }
    if target.origin() != request.url.origin() {
        // They were meant for the first server only.
        for name in [header::AUTHORIZATION, header::COOKIE, header::PROXY_AUTHORIZATION, header::HOST] {
            request.headers.remove(name);
        }
    }
    request.url = target;
}

type Reader = Box<dyn AsyncBufRead + Send + Unpin>;

/// Undoes `Content-Encoding`. Unknown encodings are stored as received.
fn decoder(source: impl AsyncBufRead + Send + Unpin + 'static, encodings: &str) -> Reader {
    fn buffered(reader: impl AsyncRead + Send + Unpin + 'static) -> Reader {
        Box::new(BufReader::with_capacity(64 * 1024, reader))
    }
    let mut reader: Reader = Box::new(source);
    // The encoding applied last is listed last.
    for encoding in encodings.split(',').rev() {
        reader = match encoding.trim() {
            "gzip" | "x-gzip" => {
                let mut decoder = GzipDecoder::new(reader);
                decoder.multiple_members(true);
                buffered(decoder)
            }
            "deflate" => buffered(ZlibDecoder::new(reader)),
            "br" => buffered(BrotliDecoder::new(reader)),
            "zstd" => buffered(ZstdDecoder::new(reader)),
            "" | "identity" => reader,
            _ => return reader,
        };
    }
    reader
}

fn version_name(version: Version) -> &'static str {
    match version {
        Version::HTTP_09 => "HTTP/0.9",
        Version::HTTP_10 => "HTTP/1.0",
        Version::HTTP_2 => "HTTP/2",
        Version::HTTP_3 => "HTTP/3",
        _ => "HTTP/1.1",
    }
}

/// The actual reason is the innermost error. The address is left out, because
/// it may contain credentials.
fn describe(error: &reqwest::Error) -> String {
    let mut reason: &dyn std::error::Error = error;
    while let Some(source) = reason.source() {
        reason = source;
    }
    let host = error.url().and_then(host);
    match host {
        Some(host) if error.is_connect() && error.is_timeout() => {
            format!("{host} did not answer within {} seconds.", CONNECT_TIMEOUT.as_secs())
        }
        Some(host) if error.is_connect() => format!("Could not connect to {host}: {reason}"),
        Some(host) if error.is_request() => format!("The connection to {host} failed: {reason}"),
        _ => reason.to_string(),
    }
}
