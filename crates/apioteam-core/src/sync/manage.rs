//! The repositories that the user connected, and which projects are in them.

use super::dropbox::{self, Dropbox};
use super::engine;
use super::files::FileProvider;
use super::folder::FolderStore;
use super::git::{Access, GitHub, GitLab};
use super::provider::{ProviderError, StorageProvider};
use super::{SyncReport, merge, state};
use crate::app::App;
use crate::domain::SecretOrText;
use crate::http::{Running, SignInStep};
use crate::{Error, Result, library};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

const GITHUB: &str = "https://api.github.com";
/// Only one sign-in at a time, because the browser returns to a fixed address.
const SIGN_IN: Uuid = Uuid::nil();

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "sync.ts")]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Place {
    /// On this computer or on a network drive.
    Folder {
        path: String,
        /// A program like OneDrive or Dropbox copies it to other computers.
        #[serde(default)]
        copied: bool,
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
    /// The folder that Dropbox made for this application.
    Dropbox {
        /// Known after signing in.
        #[serde(default)]
        account: String,
    },
}

impl Place {
    fn provider_name(&self) -> &'static str {
        match self {
            Self::Folder { .. } => "folder",
            Self::Github { .. } => "github",
            Self::Gitlab { .. } => "gitlab",
            Self::Dropbox { .. } => "dropbox",
        }
    }

    fn trimmed(self) -> Self {
        let trim = |text: String| text.trim().to_owned();
        match self {
            Self::Folder { path, copied } => Self::Folder { path: trim(path), copied },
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
            Self::Dropbox { account } => Self::Dropbox { account },
        }
    }

    async fn check(&self, token: String) -> Result<Access> {
        Ok(match self {
            Self::Folder { path, .. } => {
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
            Self::Dropbox { .. } => Access::default(),
        })
    }

    fn provider(&self, token: String) -> Result<Box<dyn StorageProvider>> {
        Ok(match self {
            Self::Folder { path, copied } => Box::new(FileProvider(FolderStore::new(path.into(), *copied))),
            Self::Github { repository, branch } => Box::new(GitHub::new(GITHUB, repository, branch, token)?),
            Self::Gitlab { address, project, branch } => {
                Box::new(GitLab::new(address, project, branch, token)?)
            }
            Self::Dropbox { .. } => Box::new(FileProvider(Dropbox::new(token)?)),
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
    /// Stored encrypted. Folders need none, and Dropbox is signed in to in the browser.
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

/// Waits for the browser until [`cancel_sign_in`].
async fn sign_in(app: &App, show: impl Fn(SignInStep) + Send) -> Result<dropbox::Account> {
    let running = Running::start(&app.http, SIGN_IN)?;
    tokio::select! {
        account = dropbox::sign_in(&app.http, show) => account,
        () = running.stopped() => Err(Error::InvalidRequest("The sign-in was cancelled.".into())),
    }
}

pub fn cancel_sign_in(app: &App) {
    app.http.cancel(SIGN_IN);
}

/// Checks that the place can be reached. Nothing is written there yet.
/// `show` receives the page to open in the browser, if one is needed.
pub async fn connect(
    app: &std::sync::Arc<App>,
    mut new: ConnectRepository,
    show: impl Fn(SignInStep) + Send,
) -> Result<Connected> {
    let name = new.name.trim().to_owned();
    if name.is_empty() {
        return Err(Error::NameMissing);
    }
    let mut place = new.place.trimmed();
    if let Place::Dropbox { account } = &mut place {
        let signed_in = sign_in(app, show).await?;
        *account = signed_in.id;
        new.token = Some(signed_in.refresh_token);
    }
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

fn place_and_token(
    connection: &Connection,
    vault: &crate::secrets::Vault,
    id: Uuid,
) -> Result<(Place, Option<String>)> {
    let row: Option<(String, Option<String>)> = connection
        .query_row("SELECT config, credential_id FROM repository WHERE id = ?1", [id.to_string()], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let (config, secret) = row.ok_or(Error::NotFound)?;
    let token = match secret.and_then(|secret| Uuid::parse_str(&secret).ok()) {
        Some(secret) => vault.reveal(connection, secret)?,
        None => None,
    };
    Ok((serde_json::from_str(&config)?, token))
}

/// After [`ProviderError::SignedOut`].
pub async fn sign_in_again(
    app: &std::sync::Arc<App>,
    id: Uuid,
    show: impl Fn(SignInStep) + Send,
) -> Result<()> {
    let signed_in = sign_in(app, show).await?;
    let vault = app.vault();
    let (place, _) = app.read(move |db| place_and_token(db, &vault, id)).await?;
    if place != (Place::Dropbox { account: signed_in.id }) {
        let text = "this is another account than before. Disconnect the repository to use it";
        return Err(ProviderError::Forbidden(text.into()).into());
    }
    let vault = std::sync::Arc::clone(app);
    app.write(move |connection, _| {
        let token = protect(&vault, connection, Some(signed_in.refresh_token))?;
        forget_token(connection, id)?;
        connection.execute(
            "UPDATE repository SET credential_id = ?2 WHERE id = ?1",
            params![id.to_string(), token],
        )?;
        Ok(())
    })
    .await
}

/// The items stay here and there; only the connection ends.
pub async fn disconnect(app: &App, id: Uuid) -> Result<()> {
    let _alone = app.synchronizing.lock().await;
    let vault = app.vault();
    // It must be possible to disconnect whatever is wrong with the token.
    let known = app.read(move |db| place_and_token(db, &vault, id)).await.ok();
    app.write(move |connection, _| {
        forget_token(connection, id)?;
        connection.execute("DELETE FROM repository WHERE id = ?1", [id.to_string()])?;
        Ok(())
    })
    .await?;
    if let Some((Place::Dropbox { .. }, Some(token))) = known {
        // Without a connection it stays valid there, but nobody has it anymore.
        let sign_out = async { Dropbox::new(token)?.sign_out().await };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), sign_out).await;
    }
    Ok(())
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
    app.write(move |connection, _| state::forget(connection, id)).await
}

/// `thorough` also looks for changes that were made without this application.
pub async fn synchronize(app: &std::sync::Arc<App>, id: Uuid, thorough: bool) -> Result<SyncReport> {
    let _alone = app.synchronizing.lock().await;
    let vault = app.vault();
    let (place, token) = app.read(move |db| place_and_token(db, &vault, id)).await?;
    if token.is_none() && !matches!(place, Place::Folder { .. }) {
        return Err(ProviderError::Unauthorized.into());
    }
    let provider = place.provider(token.unwrap_or_default())?;
    engine::run(&**app, &*provider, id, thorough).await
}
