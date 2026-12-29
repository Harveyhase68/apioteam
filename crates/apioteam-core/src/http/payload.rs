//! What is sent as the body of a request. Files are read while they are sent,
//! so that their size does not matter.

use crate::bodies::{self, CHUNK_SIZE};
use crate::domain::{Body, Field, FileRef, Part, PartContent, TextSyntax};
use crate::files::{Place, Source};
use crate::{Error, Result, db};
use aws_lc_rs::rand;
use reqwest::Url;
use std::collections::HashMap;
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::mpsc;
use uuid::Uuid;

/// The files of a request that this computer has.
pub type Files = HashMap<Uuid, Source>;

#[derive(Clone)]
pub struct Payload {
    pieces: Arc<[Piece]>,
}

enum Piece {
    Bytes(Vec<u8>),
    File(Source),
}

impl Payload {
    /// The body and its default media type.
    pub fn new(body: &Body, files: &Files) -> Result<Option<(Self, Option<String>)>> {
        let (pieces, media_type) = match body {
            Body::None => return Ok(None),
            Body::Text { syntax, media_type, text } => {
                let default = match syntax {
                    TextSyntax::Raw => None,
                    TextSyntax::Json => Some("application/json"),
                    TextSyntax::Xml => Some("application/xml"),
                    TextSyntax::Text => Some("text/plain; charset=utf-8"),
                };
                let media_type = media_type.clone().or(default.map(Into::into));
                (vec![Piece::Bytes(text.0.join("\n").into_bytes())], media_type)
            }
            Body::FormUrlEncoded { fields } => {
                (vec![Piece::Bytes(form(fields)?)], Some("application/x-www-form-urlencoded".into()))
            }
            Body::Binary { file } => {
                let media_type = file.media_type.clone();
                let media_type = media_type.unwrap_or_else(|| "application/octet-stream".into());
                (vec![Piece::File(find(files, file)?)], Some(media_type))
            }
            Body::Multipart { parts } => {
                let mut random = [0; 16];
                rand::fill(&mut random).map_err(|_| Error::Panicked)?;
                let boundary: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
                let boundary = format!("ApiOTeam-{boundary}");
                (
                    multipart(parts, files, &boundary)?,
                    Some(format!("multipart/form-data; boundary={boundary}")),
                )
            }
        };
        Ok(Some((Self { pieces: pieces.into() }, media_type)))
    }

    pub fn size(&self) -> u64 {
        let sizes = self.pieces.iter().map(|piece| match piece {
            Piece::Bytes(bytes) => bytes.len() as u64,
            Piece::File(source) => source.size,
        });
        sizes.sum()
    }

    /// The content, if it is in memory.
    pub fn bytes(&self) -> Option<&[u8]> {
        match &*self.pieces {
            [Piece::Bytes(bytes)] => Some(bytes),
            _ => None,
        }
    }

    /// Can be called again for every redirect. `sent` counts what was read.
    /// Anything but text is read from `database` or from disk by a thread
    /// that ends when the connection does.
    pub fn stream(&self, database: PathBuf, sent: &Arc<AtomicU64>) -> reqwest::Body {
        if let Some(bytes) = self.bytes() {
            return bytes.to_vec().into();
        }
        sent.store(0, Ordering::Relaxed);
        let (payload, sent) = (self.clone(), Arc::clone(sent));
        let (sender, receiver) = mpsc::channel::<io::Result<Vec<u8>>>(4);
        tokio::task::spawn_blocking(move || {
            let mut send = |data: Vec<u8>| {
                sent.fetch_add(data.len() as u64, Ordering::Relaxed);
                sender.blocking_send(Ok(data)).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))
            };
            if let Err(error) = payload.read(&database, &mut send) {
                let _ = sender.blocking_send(Err(error));
            }
        });
        let next =
            |mut receiver: mpsc::Receiver<_>| async { receiver.recv().await.map(|data| (data, receiver)) };
        reqwest::Body::wrap_stream(futures_util::stream::unfold(receiver, next))
    }

    fn read(
        &self,
        database: &std::path::Path,
        send: &mut dyn FnMut(Vec<u8>) -> io::Result<()>,
    ) -> io::Result<()> {
        for piece in self.pieces.iter() {
            match piece {
                Piece::Bytes(bytes) => send(bytes.clone())?,
                Piece::File(Source { size, place: Place::Database(body) }) => {
                    let connection = db::open_reader(database).map_err(io::Error::other)?;
                    let mut offset = 0;
                    while offset < *size {
                        // Not one long read, which would keep SQLite from tidying up.
                        let data =
                            bodies::read(&connection, *body, offset, CHUNK_SIZE).map_err(io::Error::other)?;
                        if data.is_empty() {
                            return Err(changed());
                        }
                        offset += data.len() as u64;
                        send(data)?;
                    }
                }
                Piece::File(Source { size, place: Place::Disk(path) }) => {
                    // The announced size counts, even if the file has grown.
                    let mut file = std::fs::File::open(path)?.take(*size);
                    let mut missing = *size;
                    while missing > 0 {
                        let mut data = Vec::with_capacity(CHUNK_SIZE);
                        file.by_ref().take(CHUNK_SIZE as u64).read_to_end(&mut data)?;
                        if data.is_empty() {
                            return Err(changed());
                        }
                        missing -= data.len() as u64;
                        send(data)?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn changed() -> io::Error {
    io::Error::other("The file changed while it was being sent.")
}

fn find(files: &Files, file: &FileRef) -> Result<Source> {
    if file.file_name.is_empty() {
        return Err(Error::InvalidRequest("Choose the file to send.".into()));
    }
    files.get(&file.asset_id).cloned().ok_or_else(|| {
        let name = &file.file_name;
        Error::InvalidRequest(format!("The file “{name}” is not on this computer. Choose it again."))
    })
}

fn form(fields: &[Field]) -> Result<Vec<u8>> {
    let mut form = Url::parse("form:").map_err(|_| Error::Panicked)?;
    let enabled = fields.iter().filter(|field| field.enabled);
    form.query_pairs_mut()
        .extend_pairs(enabled.map(|field| (&field.name, field.value.as_deref().unwrap_or_default())));
    Ok(form.query().unwrap_or_default().as_bytes().to_vec())
}

/// RFC 7578, with names escaped as browsers do it.
fn multipart(parts: &[Part], files: &Files, boundary: &str) -> Result<Vec<Piece>> {
    let escape = |text: &str| text.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A");
    let mut pieces = Vec::new();
    let mut text = String::new();
    for part in parts.iter().filter(|part| part.enabled) {
        text += &format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"", escape(&part.name));
        match &part.content {
            PartContent::Text { value } => text += &format!("\r\n\r\n{value}"),
            PartContent::File { file } => {
                let kind = file.media_type.as_deref().unwrap_or("application/octet-stream");
                let kind = kind.replace(['\r', '\n'], " ");
                text +=
                    &format!("; filename=\"{}\"\r\nContent-Type: {kind}\r\n\r\n", escape(&file.file_name));
                pieces.push(Piece::Bytes(std::mem::take(&mut text).into_bytes()));
                pieces.push(Piece::File(find(files, file)?));
            }
        }
        text += "\r\n";
    }
    text += &format!("--{boundary}--\r\n");
    pieces.push(Piece::Bytes(text.into_bytes()));
    Ok(pieces)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::TextLines;

    #[test]
    fn forms_are_encoded() {
        let field = |name: &str, value: Option<&str>, enabled| Field {
            name: name.into(),
            value: value.map(Into::into),
            enabled,
            description: String::new(),
        };
        let fields = vec![field("a b", Some("ä&="), true), field("off", None, false)];
        let (payload, _) = Payload::new(&Body::FormUrlEncoded { fields }, &Files::new()).unwrap().unwrap();
        assert_eq!(payload.bytes().unwrap(), b"a+b=%C3%A4%26%3D");
    }

    #[test]
    fn parts_are_separated_and_escaped() {
        let part = |name: &str, enabled| Part {
            name: name.into(),
            enabled,
            content: PartContent::Text { value: "1\n2".into() },
        };
        let parts = vec![part("a\"\r\nb", true), part("off", false)];
        let pieces = multipart(&parts, &Files::new(), "B").unwrap();
        let [Piece::Bytes(bytes)] = &pieces[..] else { panic!() };
        assert_eq!(
            std::str::from_utf8(bytes).unwrap(),
            "--B\r\nContent-Disposition: form-data; name=\"a%22%0D%0Ab\"\r\n\r\n1\n2\r\n--B--\r\n"
        );
    }

    #[test]
    fn own_media_types_win() {
        let text = TextLines(vec!["{}".into()]);
        let body = Body::Text { syntax: TextSyntax::Json, media_type: Some("a/b".into()), text };
        assert_eq!(Payload::new(&body, &Files::new()).unwrap().unwrap().1.as_deref(), Some("a/b"));
    }
}
