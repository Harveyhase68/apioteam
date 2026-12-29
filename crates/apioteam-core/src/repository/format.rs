use super::kind_name;
use crate::domain::{FORMAT_VERSION, FileEnvelope, ObjectKind};
use crate::{Error, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

/// The bytes of a JSON file: two spaces, LF, final newline.
pub fn encode<T: Serialize>(file_type: &str, content: &T) -> Result<Vec<u8>> {
    let file = FileEnvelope { format_version: FORMAT_VERSION, file_type: file_type.into(), content };
    let mut bytes = serde_json::to_vec_pretty(&file)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Reads a file and checks its version and type. `path` is only for messages.
pub fn decode<T: DeserializeOwned>(path: &str, file_type: &str, bytes: &[u8]) -> Result<T> {
    #[derive(serde::Deserialize)]
    struct Head {
        format_version: u32,
        #[serde(rename = "type")]
        file_type: String,
    }
    let damaged =
        |error: serde_json::Error| Error::InvalidFile { path: path.into(), reason: error.to_string() };
    // Before the content, because a newer version may look different.
    let head: Head = serde_json::from_slice(bytes).map_err(damaged)?;
    if head.format_version > FORMAT_VERSION {
        return Err(Error::FormatTooNew);
    }
    if head.file_type != file_type {
        let reason = format!("it is a {:?}, not a {file_type}", head.file_type);
        return Err(Error::InvalidFile { path: path.into(), reason });
    }
    let file: FileEnvelope<T> = serde_json::from_slice(bytes).map_err(damaged)?;
    Ok(file.content)
}

pub fn object_path(project: Uuid, kind: ObjectKind, id: Uuid) -> String {
    match kind {
        ObjectKind::Project => format!("projects/{project}/project.json"),
        _ => format!("projects/{project}/{}s/{id}.json", kind_name(kind)),
    }
}

pub fn index_path(project: Uuid) -> String {
    format!("projects/{project}/index.json")
}

/// `None` if the text is no hash and therefore no safe file name.
pub fn asset_path(project: Uuid, hash: &str) -> Option<String> {
    let hex = hash.strip_prefix("blake3:")?;
    let valid = hex.len() == 64 && hex.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    valid.then(|| format!("projects/{project}/assets/{hex}.bin"))
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes))
}
