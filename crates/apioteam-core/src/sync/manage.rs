//! The repositories that the user connected, and which projects are in them.

use super::engine;
use super::files::FileProvider;
use super::folder::FolderStore;
use super::git::{Access, GitHub, GitLab};
use super::provider::{ProviderError, StorageProvider};
use super::{SyncReport, merge, state};
use crate::app::App;
use crate::domain::SecretOrText;
use crate::{Error, Result, library};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

const GITHUB: &str = "https://api.github.com";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "sync.ts")]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Place {
    /// On this computer or on a network drive.
    Folder {
        path: String,
    },
    /// `repository` is `owner/name`.
    Github {
        repository: String,
        branch: String,
    },
    Gitlab {
        address: String,
        project: String,
        branch: String,
    },
}

impl Place {
    fn provider_name(&self) -> &'static str {
        match self {
            Self::Folder { .. } => "folder",
            Self::Github { .. } => "github",
            Self::Gitlab { .. } => "gitlab",
        }
    }

    fn trimmed(self) -> Self {
        let trim = |text: String| text.trim().to_owned();
        match self {
            Self::Folder { path } => Self::Folder { path: trim(path) },
            Self::Github { repository, branch } => {
                // People copy the address from the browser.
                let repository = trim(repository);
                let repository = repository.strip_prefix("https://github.com/").unwrap_or(&repository);
                let repository = repository.trim_end_matches('/').trim_end_matches(".git").to_owned();
                Self::Github { repository, branch: trim(branch) }
            }
            Self::Gitlab { address, project, branch } => {
                Self::Gitlab { address: trim(address), project: trim(project), branch: trim(branch) }
            }
        }
    }

    async fn check(&self, token: String) -> Result<Access> {
        Ok(match self {
            Self::Folder { path } => {
                if !std::path::Path::new(path).is_absolute() {
                    return Err(ProviderError::NotFound("choose a folder".into()).into());
                }
                Access::default()
            }
            Self::Github { repository, branch } => {
                GitHub::new(GITHUB, repository, branch, token)?.check().await?
            }
            Self::Gitlab { address, project, branch } => {
                GitLab::new(address, project, branch, token)?.check().await?
            }
        })
    }

    fn provider(&self, token: String) -> Result<Box<dyn StorageProvider>> {
        Ok(match self {
            Self::Folder { path } => Box::new(FileProvider(FolderStore::new(path.into()))),
            Self::Github { repository, branch } => Box::new(GitHub::new(GITHUB, repository, branch, token)?),
            Self::Gitlab { address, project, branch } => {
                Box::new(GitLab::new(address, project, branch, token)?)
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "sync.ts")]
pub struct Repository {
    pub id: Uuid,
    pub name: String,
    pub place: Place,
    /// How this computer is named for others.
    pub client_name: String,
    pub automatic: bool,
    #[ts(type = "number | null")]
    pub last_synced_at: Option<i64>,
    /// Saved changes that the repository does not have yet.
    pub waiting: usize,
    pub projects: Vec<SharedProject>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "sync.ts")]
pub struct SharedProject {
    pub id: Uuid,
    pub share_responses: bool,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export, export_to = "sync.ts")]
pub struct ConnectRepository {
    pub name: String,
    pub place: Place,
    /// Stored encrypted. Folders need none.
    pub token: Option<String>,
    pub client_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "sync.ts")]
pub struct Connected {
    pub id: Uuid,
    /// Everybody can read this repository.
    pub public: bool,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export, export_to = "sync.ts")]
pub struct RepositorySettings {
    pub name: String,
    pub client_name: String,
    pub automatic: bool,
    /// Only to replace it.
    pub token: Option<String>,
}

pub fn repositories(connection: &Connection) -> Result<Vec<Repository>> {
    let mut statement = connection.prepare_cached(
        "SELECT id, name, config, client_name, automatic, last_synced_at FROM repository
         WHERE purpose = 'sync' ORDER BY name COLLATE NOCASE, id",
    )?;
    let mut rows = statement.query([])?;
    let mut repositories = Vec::new();
    while let Some(row) = rows.next()? {
        let id = state::parse_id(row, 0)?;
        let mut projects = connection.prepare_cached(
            "SELECT id, sync_responses FROM project WHERE repository_id = ?1 AND deleted = 0 ORDER BY id",
        )?;
        let projects = projects.query_map([id.to_string()], |row| {
            Ok(SharedProject { id: state::parse_id(row, 0)?, share_responses: row.get(1)? })
        })?;
        repositories.push(Repository {
            id,
            name: row.get(1)?,
            place: serde_json::from_str(&row.get::<_, String>(2)?)?,
            client_name: row.get(3)?,
            automatic: row.get(4)?,
            last_synced_at: row.get(5)?,
            waiting: merge::waiting(connection, id)?,
            projects: projects.collect::<rusqlite::Result<_>>()?,
        });
    }
    Ok(repositories)
}

fn protect(app: &App, connection: &Connection, token: Option<String>) -> Result<Option<String>> {
    let Some(token) = token.map(|token| token.trim().to_owned()).filter(|token| !token.is_empty()) else {
        return Ok(None);
    };
    match app.vault().protect(connection, &token)?.value {
        SecretOrText::Secret { secret_ref } => Ok(Some(secret_ref.to_string())),
        SecretOrText::Text(_) => Err(ProviderError::Unauthorized.into()),
    }
}

/// Checks that the place can be reached. Nothing is written there yet.
pub async fn connect(app: &std::sync::Arc<App>, new: ConnectRepository) -> Result<Connected> {
    let name = new.name.trim().to_owned();
    if name.is_empty() {
        return Err(Error::NameMissing);
    }
    let place = new.place.trimmed();
    let token = new.token.clone().unwrap_or_default().trim().to_owned();
    if token.is_empty() && !matches!(place, Place::Folder { .. }) {
        return Err(ProviderError::Unauthorized.into());
    }
    let access = place.check(token.clone()).await?;
    place.provider(token)?.list().await?;
    let vault = std::sync::Arc::clone(app);
    app.write(move |connection, _| {
        let config = serde_json::to_string(&place)?;
        if connection.prepare("SELECT 1 FROM repository WHERE config = ?1")?.exists([&config])? {
            return Err(ProviderError::Forbidden("this place is already connected".into()).into());
        }
        let id = Uuid::now_v7();
        connection.execute(
            "INSERT INTO repository (id, name, provider, config, credential_id, purpose, client_name)
             VALUES (?1, ?2, ?3, ?4, ?5, 'sync', ?6)",
            params![
                id.to_string(),
                name,
                place.provider_name(),
                config,
                protect(&vault, connection, new.token)?,
                new.client_name.trim(),
            ],
        )?;
        Ok(Connected { id, public: access.public })
    })
    .await
}

pub async fn update(app: &std::sync::Arc<App>, id: Uuid, settings: RepositorySettings) -> Result<()> {
    let vault = std::sync::Arc::clone(app);
    app.write(move |connection, _| {
        if settings.name.trim().is_empty() {
            return Err(Error::NameMissing);
        }
        let token = protect(&vault, connection, settings.token)?;
        if token.is_some() {
            forget_token(connection, id)?;
        }
        let changed = connection.execute(
            "UPDATE repository SET name = ?2, client_name = ?3, automatic = ?4,
                                   credential_id = coalesce(?5, credential_id) WHERE id = ?1",
            params![
                id.to_string(),
                settings.name.trim(),
                settings.client_name.trim(),
                settings.automatic,
                token
            ],
        )?;
        if changed == 0 { Err(Error::NotFound) } else { Ok(()) }
    })
    .await
}

/// The items stay here and there; only the connection ends.
pub async fn disconnect(app: &App, id: Uuid) -> Result<()> {
    let _alone = app.synchronizing.lock().await;
    app.write(move |connection, _| {
        forget_token(connection, id)?;
        connection.execute("DELETE FROM repository WHERE id = ?1", [id.to_string()])?;
        Ok(())
    })
    .await
}

/// Deletes the token. Nothing else uses it.
fn forget_token(connection: &Connection, id: Uuid) -> Result<()> {
    connection.execute(
        "DELETE FROM secret WHERE id = (SELECT credential_id FROM repository WHERE id = ?1)",
        [id.to_string()],
    )?;
    Ok(())
}

/// Puts a project into a repository, or takes it out of the one it is in.
pub async fn assign_project(app: &App, project: Uuid, repository: Option<Uuid>) -> Result<()> {
    let _alone = app.synchronizing.lock().await;
    app.write(move |connection, _| {
        let id = project.to_string();
        let current: Option<String> = connection
            .query_row("SELECT repository_id FROM project WHERE id = ?1 AND deleted = 0", [&id], |row| {
                row.get(0)
            })
            .optional()?
            .ok_or(Error::NotFound)?;
        let target = repository.map(|repository| repository.to_string());
        if current == target {
            return Ok(());
        }
        if let Some(current) = current {
            // It stays in the repository, but does not come back from there.
            connection.execute(
                "INSERT OR IGNORE INTO excluded_project (repository_id, project_id) VALUES (?1, ?2)",
                [&current, &id],
            )?;
            for table in ["sync_base", "conflict"] {
                connection.execute(
                    &format!(
                        "DELETE FROM {table} WHERE repository_id = ?1 AND object_id IN (
                             SELECT ?2 UNION ALL SELECT id FROM collection WHERE project_id = ?2
                             UNION ALL SELECT r.id FROM request r JOIN collection c ON c.id = r.collection_id
                                       WHERE c.project_id = ?2
                             UNION ALL SELECT s.id FROM response s JOIN request r ON r.id = s.request_id
                                       JOIN collection c ON c.id = r.collection_id WHERE c.project_id = ?2
                             UNION ALL SELECT object_id FROM tombstone WHERE project_id = ?2)"
                    ),
                    [&current, &id],
                )?;
            }
        }
        if let Some(target) = &target {
            connection.execute(
                "DELETE FROM excluded_project WHERE repository_id = ?1 AND project_id = ?2",
                [target, &id],
            )?;
        }
        connection.execute("UPDATE project SET repository_id = ?2 WHERE id = ?1", params![id, target])?;
        Ok(())
    })
    .await
}

pub fn set_share_responses(connection: &Connection, project: Uuid, share: bool) -> Result<()> {
    library::node(connection, project)?;
    connection.execute(
        "UPDATE project SET sync_responses = ?2 WHERE id = ?1",
        params![project.to_string(), share],
    )?;
    Ok(())
}

/// After [`Error::RepositoryChanged`]: starts again with what is there now.
/// Whatever is different on both sides becomes a conflict.
pub async fn accept(app: &App, id: Uuid) -> Result<()> {
    let _alone = app.synchronizing.lock().await;
    app.write(move |connection, _| {
        let id = id.to_string();
        for table in ["sync_base", "remote_file"] {
            connection.execute(&format!("DELETE FROM {table} WHERE repository_id = ?1"), [&id])?;
        }
        connection.execute(
            "UPDATE repository SET remote_id = NULL, last_global_revision = 0, last_commit_id = NULL,
                                   last_version = NULL, pending = NULL WHERE id = ?1",
            [&id],
        )?;
        Ok(())
    })
    .await
}

/// `thorough` also looks for changes that were made without this application.
pub async fn synchronize(app: &std::sync::Arc<App>, id: Uuid, thorough: bool) -> Result<SyncReport> {
    let _alone = app.synchronizing.lock().await;
    let vault = app.vault();
    let (place, token) = app
        .read(move |connection| {
            let row: Option<(String, Option<String>)> = connection
                .query_row(
                    "SELECT config, credential_id FROM repository WHERE id = ?1",
                    [id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let (config, secret) = row.ok_or(Error::NotFound)?;
            let place: Place = serde_json::from_str(&config)?;
            let token = match secret.and_then(|secret| Uuid::parse_str(&secret).ok()) {
                Some(secret) => vault.reveal(connection, secret)?,
                None => None,
            };
            Ok((place, token))
        })
        .await?;
    if token.is_none() && !matches!(place, Place::Folder { .. }) {
        return Err(ProviderError::Unauthorized.into());
    }
    let provider = place.provider(token.unwrap_or_default())?;
    engine::run(&**app, &*provider, id, thorough).await
}
