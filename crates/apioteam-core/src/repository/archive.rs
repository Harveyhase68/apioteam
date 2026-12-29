//! Folders and ZIP files that contain a repository.

use crate::{Error, Result};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// No JSON file is larger, so that a small archive cannot fill the memory.
const MAX_JSON: u64 = 64 * 1024 * 1024;

pub enum Writer {
    Folder(PathBuf),
    /// Written under a temporary name and moved into place at the end.
    Zip {
        zip: Box<ZipWriter<BufWriter<tempfile::NamedTempFile>>>,
        target: PathBuf,
    },
}

impl Writer {
    /// `target` must not exist yet.
    pub fn folder(target: &Path) -> Result<Self> {
        fs::create_dir(target)?;
        Ok(Self::Folder(target.into()))
    }

    /// Replaces `target`, which the user confirmed in the dialog.
    pub fn zip(target: &Path) -> Result<Self> {
        let folder = target.parent().ok_or(Error::NotFound)?;
        let file = BufWriter::new(tempfile::NamedTempFile::new_in(folder)?);
        Ok(Self::Zip { zip: Box::new(ZipWriter::new(file)), target: target.into() })
    }

    pub fn put(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
        self.put_with(path, |target| Ok(target.write_all(bytes)?))
    }

    pub fn put_with(&mut self, path: &str, write: impl FnOnce(&mut dyn Write) -> Result<()>) -> Result<()> {
        match self {
            Self::Folder(root) => {
                let path = root.join(path);
                fs::create_dir_all(path.parent().ok_or(Error::NotFound)?)?;
                let mut file = BufWriter::new(File::create_new(path)?);
                write(&mut file)?;
                file.into_inner().map_err(io::IntoInnerError::into_error)?.sync_all()?;
            }
            Self::Zip { zip, .. } => {
                // The same time for all files: equal contents give equal archives.
                let options = SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated)
                    .last_modified_time(zip::DateTime::default())
                    .large_file(true);
                zip.start_file(path, options).map_err(io::Error::from)?;
                write(&mut **zip)?;
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Result<()> {
        if let Self::Zip { zip, target } = self {
            let file = zip.finish().map_err(io::Error::from)?;
            let file = file.into_inner().map_err(io::IntoInnerError::into_error)?;
            file.as_file().sync_all()?;
            file.persist(target).map_err(|error| error.error)?;
        }
        Ok(())
    }
}

pub enum Reader {
    Folder(PathBuf),
    Zip(Box<ZipArchive<BufReader<File>>>),
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self> {
        if path.is_dir() {
            return Ok(Self::Folder(path.into()));
        }
        let zip = ZipArchive::new(BufReader::new(File::open(path)?)).map_err(|error| Error::InvalidFile {
            path: path.display().to_string(),
            reason: error.to_string(),
        })?;
        // Nothing is ever unpacked, but such a file is not one of ours.
        let names = zip.file_names().map(|name| name.map_or_else(|_| "..".into(), |name| name.into_owned()));
        if let Some(path) = names.into_iter().find(|name| !is_safe(name)) {
            return Err(Error::InvalidFile { path, reason: "the path leaves the archive".into() });
        }
        Ok(Self::Zip(Box::new(zip)))
    }

    pub fn json(&mut self, path: &str) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.with(path, |size, source| {
            if size > MAX_JSON {
                return Err(Error::InvalidFile { path: path.into(), reason: "it is too large".into() });
            }
            // An archive can claim a wrong size.
            source.take(MAX_JSON).read_to_end(&mut bytes)?;
            Ok(())
        })?;
        Ok(bytes)
    }

    /// Opens a file. `read` also receives its size.
    pub fn with<T>(&mut self, path: &str, read: impl FnOnce(u64, &mut dyn Read) -> Result<T>) -> Result<T> {
        let missing = || Error::InvalidFile { path: path.into(), reason: "it is missing".into() };
        match self {
            Self::Folder(root) => {
                let full = root.join(path);
                // A link could point to any file of this computer.
                let mut at = root.clone();
                for part in Path::new(path) {
                    at.push(part);
                    let metadata = fs::symlink_metadata(&at).map_err(|_| missing())?;
                    if metadata.is_symlink() {
                        return Err(Error::InvalidFile { path: path.into(), reason: "it is a link".into() });
                    }
                }
                let mut file = File::open(full)?;
                read(file.metadata()?.len(), &mut file)
            }
            Self::Zip(zip) => {
                let mut file = zip.by_name(path).map_err(|error| match error {
                    zip::result::ZipError::FileNotFound => missing(),
                    error => Error::InvalidFile { path: path.into(), reason: error.to_string() },
                })?;
                read(file.size(), &mut file)
            }
        }
    }
}

fn is_safe(name: &str) -> bool {
    let name = name.trim_end_matches('/');
    !name.contains(['\\', ':', '\0']) && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_names_are_recognized() {
        for name in ["../a", "a/../b", "/a", "C:/a", "a\\b", "a//b", "./a"] {
            assert!(!is_safe(name), "{name}");
        }
        assert!(is_safe("projects/a/project.json") && is_safe("projects/"));
    }
}
