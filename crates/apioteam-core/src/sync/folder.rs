//! A folder on this computer or on a network drive.

use super::files::{Condition, FileStore, MANIFEST};
use super::provider::*;
use super::remote::is_manifest_copy;
use async_trait::async_trait;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

pub struct FolderStore {
    root: PathBuf,
    /// By a program like OneDrive or Dropbox.
    copied: bool,
}

impl FolderStore {
    pub fn new(root: PathBuf, copied: bool) -> Self {
        Self { root, copied }
    }
}

/// Small files that change often are compared by content: some file systems
/// only record times in steps of two seconds.
fn by_content(path: &str) -> bool {
    path == MANIFEST || path.starts_with("locks/")
}

fn version(full: &Path, path: &str) -> Result<Option<(Version, u64)>> {
    let metadata = match fs::symlink_metadata(full) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let text = if by_content(path) {
        match fs::read(full) {
            Ok(bytes) => blake3::hash(&bytes).to_hex().to_string(),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    } else {
        let time = metadata.modified()?.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        format!("{}-{}", time.as_nanos(), metadata.len())
    };
    Ok(Some((Version(text), metadata.len())))
}

fn list(root: &Path) -> Result<Vec<RemoteEntry>> {
    // A drive that is not connected must not look like an empty repository.
    if !root.is_dir() {
        return Err(ProviderError::NotFound(format!("the folder {} is not available", root.display())));
    }
    let mut entries = Vec::new();
    let mut add = |path: String| -> Result<()> {
        if let Some(repo_path) = RepoPath::new(path)
            && let Some((version, size)) = version(&root.join(repo_path.as_str()), repo_path.as_str())?
        {
            entries.push(RemoteEntry { path: repo_path, version, size });
        }
        Ok(())
    };
    add(MANIFEST.into())?;
    for item in fs::read_dir(root)? {
        if let Ok(name) = item?.file_name().into_string()
            && is_manifest_copy(&name)
        {
            add(name)?;
        }
    }
    let mut folders = vec!["projects".to_owned(), "tombstones".to_owned()];
    while let Some(folder) = folders.pop() {
        let items = match fs::read_dir(root.join(&folder)) {
            Ok(items) => items,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for item in items {
            let item = item?;
            let Ok(name) = item.file_name().into_string() else { continue };
            if name.starts_with('.') && name.ends_with(".icloud") {
                let text = "some files are not downloaded from iCloud yet";
                return Err(ProviderError::NotFound(text.into()));
            }
            let path = format!("{folder}/{name}");
            // Links are ignored; they could point anywhere.
            let kind = item.file_type()?;
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                add(path)?;
            }
        }
    }
    Ok(entries)
}

fn write(root: &Path, path: &str, contents: &Contents, condition: &Condition) -> Result<Option<Version>> {
    if !root.is_dir() {
        return Err(ProviderError::NotFound(format!("the folder {} is not available", root.display())));
    }
    let full = root.join(path);
    let folder = full.parent().unwrap_or(root);
    fs::create_dir_all(folder)?;
    let is_lock = path.starts_with("locks/");
    let fill = |file: &mut File| -> Result<()> {
        match contents {
            Contents::Bytes(bytes) => file.write_all(bytes)?,
            Contents::File(source) => {
                std::io::copy(&mut File::open(&**source)?, file)?;
            }
        }
        Ok(file.sync_all()?)
    };
    let current = version(&full, path)?.map(|(version, _)| version);
    let met = match condition {
        Condition::Missing => current.is_none(),
        Condition::Is(expected) => current.as_ref() == Some(expected),
    };
    if !met {
        return Ok(None);
    }
    if is_lock && *condition == Condition::Missing {
        // The operating system lets only one client create the file.
        match File::create_new(&full) {
            Ok(mut file) => fill(&mut file)?,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    } else {
        // The leading dot keeps it out of listings if something fails.
        let mut temporary = tempfile::Builder::new().prefix(".apioteam-").tempfile_in(folder)?;
        fill(temporary.as_file_mut())?;
        temporary.persist(&full).map_err(|error| error.error)?;
    }
    if is_lock {
        // Two clients could have taken over the same expired lock.
        let bytes = fs::read(&full)?;
        if let Contents::Bytes(ours) = contents
            && bytes != **ours
        {
            return Ok(None);
        }
    }
    Ok(version(&full, path)?.map(|(version, _)| version))
}

#[async_trait]
impl FileStore for FolderStore {
    fn exclusive(&self) -> bool {
        // The lock only reaches other computers later.
        !self.copied
    }

    fn copied(&self) -> bool {
        self.copied
    }

    async fn list(&self) -> Result<Vec<RemoteEntry>> {
        let root = self.root.clone();
        blocking(move || list(&root)).await
    }

    async fn read(&self, path: &RepoPath, target: Target<'_>) -> Result<Option<Version>> {
        const PART: u64 = 1024 * 1024;
        let (root, path) = (self.root.clone(), path.as_str().to_owned());
        let opened = blocking(move || {
            if !root.is_dir() {
                let text = format!("the folder {} is not available", root.display());
                return Err(ProviderError::NotFound(text));
            }
            let full = root.join(&path);
            let Some((found, _)) = version(&full, &path)? else { return Ok(None) };
            let mut file = File::open(&full)?;
            if by_content(&path) {
                // Version and content must belong together.
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)?;
                let found = Version(blake3::hash(&bytes).to_hex().to_string());
                return Ok(Some((found, None, bytes)));
            }
            Ok(Some((found, Some(file), Vec::new())))
        })
        .await?;
        let Some((version, mut rest, mut part)) = opened else { return Ok(None) };
        loop {
            target.write_all(&part).await?;
            let Some(mut file) = rest.take() else { return Ok(Some(version)) };
            (rest, part) = blocking(move || {
                let mut part = Vec::new();
                Read::by_ref(&mut file).take(PART).read_to_end(&mut part)?;
                Ok(((!part.is_empty()).then_some(file), part))
            })
            .await?;
        }
    }

    async fn write(
        &self,
        path: &RepoPath,
        contents: &Contents,
        condition: Condition,
    ) -> Result<Option<Version>> {
        let (root, path, contents) = (self.root.clone(), path.as_str().to_owned(), contents.clone());
        blocking(move || write(&root, &path, &contents, &condition)).await
    }

    async fn delete(&self, path: &RepoPath, expected: &Version) -> Result<bool> {
        let (full, path, expected) =
            (self.root.join(path.as_str()), path.as_str().to_owned(), expected.clone());
        blocking(move || {
            if version(&full, &path)?.is_some_and(|(found, _)| found != expected) {
                return Ok(false);
            }
            match fs::remove_file(&full) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
                _ => Ok(true),
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_deletes_the_version_it_knows() {
        let folder = tempfile::tempdir().unwrap();
        let store = FolderStore::new(folder.path().into(), true);
        let path = RepoPath::new("projects/a.json").unwrap();
        let write = |text: &str, condition| {
            let contents = Contents::Bytes(std::sync::Arc::new(text.into()));
            let (store, path) = (&store, &path);
            async move { store.write(path, &contents, condition).await.unwrap().unwrap() }
        };
        let old = write("old", Condition::Missing).await;
        let new = write("new", Condition::Is(old.clone())).await;
        assert!(!store.delete(&path, &old).await.unwrap());
        assert!(folder.path().join("projects/a.json").exists());
        assert!(store.delete(&path, &new).await.unwrap());
        assert!(!folder.path().join("projects/a.json").exists());
    }
}
