use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use time::OffsetDateTime;
use ts_rs::TS;
use uuid::Uuid;

/// Fields of a newer format that this version does not know. Kept so that saving never drops them.
pub type Extra = Map<String, Value>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct ObjectMeta {
    pub id: Uuid,
    #[ts(type = "number")]
    pub revision: u64,
    #[serde(with = "time::serde::rfc3339")]
    #[ts(type = "string")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    #[ts(type = "string")]
    pub updated_at: OffsetDateTime,
    /// Random UUID of the client that made the change.
    pub updated_by: Uuid,
    pub deleted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(rename_all = "snake_case")]
pub enum ObjectKind {
    Project,
    Collection,
    Request,
    Response,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Project {
    #[serde(flatten)]
    pub meta: ObjectMeta,
    pub name: String,
    #[serde(default)]
    pub sort_key: String,
    #[serde(flatten)]
    pub content: ProjectContent,
}

/// The part of a project that is stored as its definition.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(default)]
#[ts(export, export_to = "domain.ts")]
pub struct ProjectContent {
    pub description: String,
    pub variables: Vec<Variable>,
    pub settings: ProjectSettings,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(default)]
pub struct ProjectSettings {
    pub sort: SortMode,
    pub default_headers: Vec<Field>,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Collection {
    #[serde(flatten)]
    pub meta: ObjectMeta,
    pub project_id: Uuid,
    pub name: String,
    #[serde(default)]
    pub sort_key: String,
    #[serde(flatten)]
    pub content: CollectionContent,
}

/// The part of a collection that is stored as its definition.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(default)]
#[ts(export, export_to = "domain.ts")]
pub struct CollectionContent {
    pub description: String,
    pub variables: Vec<Variable>,
    pub settings: CollectionSettings,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(default)]
pub struct CollectionSettings {
    pub sort: SortMode,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(rename_all = "snake_case")]
pub enum SortMode {
    #[default]
    Newest,
    Name,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Request {
    #[serde(flatten)]
    pub meta: ObjectMeta,
    /// The project follows from the collection and is not repeated here.
    pub collection_id: Uuid,
    pub name: String,
    #[serde(default)]
    pub sort_key: String,
    #[serde(flatten)]
    pub content: RequestContent,
}

/// The part of a request that the user edits as a draft and commits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(default)]
#[ts(export, export_to = "domain.ts")]
pub struct RequestContent {
    /// A string, because custom methods are allowed.
    pub method: String,
    /// Without the query string, which is stored in `query`.
    pub url: String,
    pub query: Vec<Field>,
    pub headers: Vec<Field>,
    pub auth: Auth,
    pub body: Body,
    pub settings: RequestSettings,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: Extra,
}

impl Default for RequestContent {
    fn default() -> Self {
        Self {
            method: "GET".into(),
            url: String::new(),
            query: Vec::new(),
            headers: Vec::new(),
            auth: Auth::None,
            body: Body::None,
            settings: RequestSettings::default(),
            extra: Extra::new(),
        }
    }
}

/// What the user edits in a tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // Never kept in large numbers.
pub enum Content {
    Project(ProjectContent),
    Collection(CollectionContent),
    Request(RequestContent),
}

impl From<&RequestContent> for Content {
    fn from(content: &RequestContent) -> Self {
        Self::Request(content.clone())
    }
}

/// Header, query parameter or form field. Order and duplicates are preserved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Field {
    pub name: String,
    /// `None` is `?flag`; an empty string is `?flag=`.
    pub value: Option<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[ts(as = "Option<String>", optional)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Variable {
    pub name: String,
    pub value: SecretOrText,
}

/// Either text (which may contain `{{variables}}`) or a reference to an encrypted secret.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(untagged)]
pub enum SecretOrText {
    Secret { secret_ref: Uuid },
    Text(String),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(default)]
pub struct RequestSettings {
    #[ts(type = "number | null")]
    pub timeout_ms: Option<u64>,
    /// `None` uses the application default.
    pub follow_redirects: Option<bool>,
    pub verify_tls: Option<bool>,
    /// Send `{{...}}` in the body unchanged.
    pub literal_body: bool,
    /// Default headers the user removed for this request.
    pub removed_default_headers: Vec<String>,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Auth {
    #[default]
    None,
    ApiKey {
        name: String,
        value: SecretOrText,
        placement: ApiKeyPlacement,
    },
    Basic {
        username: String,
        password: SecretOrText,
    },
    Bearer {
        token: SecretOrText,
    },
    JwtBearer {
        algorithm: String,
        claims: String,
        key: SecretOrText,
    },
    #[serde(rename = "oauth1")]
    OAuth1 {
        signature_method: String,
        consumer_key: String,
        consumer_secret: SecretOrText,
        token: String,
        token_secret: SecretOrText,
    },
    #[serde(rename = "oauth2")]
    OAuth2 {
        grant: OAuth2Grant,
        token_url: String,
        client_id: String,
        client_secret: Option<SecretOrText>,
        #[serde(default)]
        scopes: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyPlacement {
    Header,
    Query,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(tag = "flow", rename_all = "snake_case")]
pub enum OAuth2Grant {
    /// Always uses PKCE with S256.
    AuthorizationCode {
        authorization_url: String,
        /// For servers that only accept a registered address; otherwise any free port.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        redirect_port: Option<u16>,
    },
    ClientCredentials,
    DeviceCode {
        device_authorization_url: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Body {
    #[default]
    None,
    Text {
        syntax: TextSyntax,
        media_type: Option<String>,
        text: TextLines,
    },
    Binary {
        file: FileRef,
    },
    FormUrlEncoded {
        fields: Vec<Field>,
    },
    Multipart {
        parts: Vec<Part>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(rename_all = "snake_case")]
pub enum TextSyntax {
    Raw,
    Json,
    Xml,
    Text,
}

/// Text split at "\n". Joining with "\n" restores it exactly, and Git shows useful diffs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(transparent)]
pub struct TextLines(pub Vec<String>);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Part {
    pub name: String,
    pub enabled: bool,
    #[serde(flatten)]
    pub content: PartContent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PartContent {
    Text { value: String },
    File { file: FileRef },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct FileRef {
    /// Matches `request_asset.id` in the local database.
    pub asset_id: Uuid,
    pub file_name: String,
    pub media_type: Option<String>,
    /// `None` for a file linked from the user's disk: other clients must choose it themselves.
    pub content: Option<BlobRef>,
}

/// Content stored under `assets/`, named by its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct BlobRef {
    pub hash: String,
    #[ts(type = "number")]
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Response {
    pub id: Uuid,
    pub request_id: Uuid,
    pub name: Option<String>,
    pub outcome: Outcome,
    pub error: Option<String>,
    pub status: Option<u16>,
    pub http_version: Option<String>,
    pub sent: SentRequest,
    pub headers: Vec<HeaderEntry>,
    pub content_type: Option<String>,
    #[ts(type = "number")]
    pub wire_size: u64,
    pub timing: Timing,
    #[serde(with = "time::serde::rfc3339")]
    #[ts(type = "string")]
    pub received_at: OffsetDateTime,
    pub body: Option<BlobRef>,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Partial,
    Cancelled,
    Failed,
}

/// What was actually sent, with secrets redacted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct SentRequest {
    pub method: String,
    /// The address that answered, after redirects.
    pub url: String,
    pub headers: Vec<HeaderEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<Redirect>>", optional)]
    pub redirects: Vec<Redirect>,
}

/// An answer that pointed to another address, which was then requested.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Redirect {
    pub status: u16,
    pub from: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct HeaderEntry {
    pub name: String,
    pub value: String,
    /// Exact bytes, present only if the value is not valid UTF-8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_hex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Timing {
    /// From sending the request to the last body byte. Not server processing time.
    #[ts(type = "number")]
    pub total_us: u64,
    /// From sending the request to the response headers.
    #[ts(type = "number | null")]
    pub first_byte_us: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Tombstone {
    pub id: Uuid,
    pub kind: ObjectKind,
    pub project_id: Uuid,
    #[ts(type = "number")]
    pub revision: u64,
    pub deleted: bool,
    #[serde(with = "time::serde::rfc3339")]
    #[ts(type = "string")]
    pub deleted_at: OffsetDateTime,
    pub deleted_by: Uuid,
}

/// `repository.json`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct Manifest {
    pub repository_id: Uuid,
    #[ts(type = "number")]
    pub global_revision: u64,
    /// New for every commit. Tells apart two states with the same global revision.
    pub commit_id: Uuid,
    /// Up to 100 earlier commit IDs, newest first.
    pub recent_commits: Vec<Uuid>,
    #[serde(with = "time::serde::rfc3339")]
    #[ts(type = "string")]
    pub updated_at: OffsetDateTime,
    /// Project UUID → hash of its `index.json`.
    pub projects: BTreeMap<Uuid, String>,
    pub clients: BTreeMap<Uuid, ClientEntry>,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct ClientEntry {
    pub name: Option<String>,
    #[ts(type = "number")]
    pub last_synced_revision: u64,
    #[serde(with = "time::serde::rfc3339")]
    #[ts(type = "string")]
    pub last_seen_at: OffsetDateTime,
}

/// `projects/<id>/index.json`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct ProjectIndex {
    pub project_id: Uuid,
    pub objects: BTreeMap<Uuid, IndexEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct IndexEntry {
    pub kind: ObjectKind,
    #[ts(type = "number")]
    pub revision: u64,
    /// Content hash; `None` for a tombstone.
    pub hash: Option<String>,
}

/// Every JSON file starts with these two fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "domain.ts")]
pub struct FileEnvelope<T> {
    pub format_version: u32,
    /// "project", "collection", "request", "response", "tombstone", "repository" or "index".
    #[serde(rename = "type")]
    pub file_type: String,
    #[serde(flatten)]
    pub content: T,
}
