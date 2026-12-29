//! Imports from other tools.

pub mod curl;
pub mod postman;

use crate::domain::{Collection, FileRef, Project, Request, RequestContent};
use uuid::Uuid;

/// Whose change an import is recorded as is decided when it is stored.
fn project(name: &str) -> Project {
    Project::new(name, Uuid::nil())
}

fn collection(project: Uuid, name: &str) -> Collection {
    Collection::new(project, name, Uuid::nil())
}

fn request(collection: Uuid, name: &str, content: RequestContent) -> Request {
    Request { content, ..Request::new(collection, name, Uuid::nil()) }
}

/// A file whose place is known, but not its content: the user has to choose it.
fn missing_file(path: &str, media_type: Option<String>) -> FileRef {
    let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let file_name = if file_name.is_empty() { "file" } else { file_name };
    FileRef { asset_id: Uuid::now_v7(), file_name: file_name.into(), media_type, content: None }
}
