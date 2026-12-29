# 3. Rust domain model

These types define both the JSON files and the `definition` columns. They contain data and validation only: no SQL, HTTP
or Tauri types.

## 3.1 Types

```rust
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use time::OffsetDateTime;
use uuid::Uuid;

/// Fields of a newer format that this version does not know. Kept so that saving never drops them.
pub type Extra = Map<String, Value>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectMeta {
    pub id: Uuid,
    pub revision: u64,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Random UUID of the client that made the change.
    pub updated_by: Uuid,
    pub deleted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectKind { Project, Collection, Request, Response }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    #[serde(flatten)]
    pub meta: ObjectMeta,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub sort_key: String,
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub settings: ProjectSettings,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectSettings {
    pub sort: SortMode,
    pub default_headers: Vec<Field>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Collection {
    #[serde(flatten)]
    pub meta: ObjectMeta,
    pub project_id: Uuid,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub sort_key: String,
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub settings: CollectionSettings,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CollectionSettings {
    pub sort: SortMode,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortMode { #[default] Newest, Name, Manual }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    #[serde(flatten)]
    pub meta: ObjectMeta,
    /// The project follows from the collection and is not repeated here.
    pub collection_id: Uuid,
    pub name: String,
    #[serde(default)]
    pub sort_key: String,
    /// A string, because custom methods are allowed.
    pub method: String,
    /// Without the query string, which is stored in `query`.
    pub url: String,
    #[serde(default)]
    pub query: Vec<Field>,
    #[serde(default)]
    pub headers: Vec<Field>,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub body: Body,
    #[serde(default)]
    pub settings: RequestSettings,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Header, query parameter or form field. Order and duplicates are preserved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    /// `None` is `?flag`; an empty string is `?flag=`.
    pub value: Option<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    pub value: SecretOrText,
}

/// Either text (which may contain `{{variables}}`) or a reference to an encrypted secret.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SecretOrText {
    Secret { secret_ref: Uuid },
    Text(String),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestSettings {
    pub timeout_ms: Option<u64>,
    /// `None` uses the application default.
    pub follow_redirects: Option<bool>,
    pub verify_tls: Option<bool>,
    /// Send `{{...}}` in the body unchanged.
    pub literal_body: bool,
    /// Default headers the user removed for this request.
    pub removed_default_headers: Vec<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Auth {
    #[default]
    None,
    ApiKey { name: String, value: SecretOrText, placement: ApiKeyPlacement },
    Basic { username: String, password: SecretOrText },
    Bearer { token: SecretOrText },
    JwtBearer { algorithm: String, claims: String, key: SecretOrText },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyPlacement { Header, Query }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "flow", rename_all = "snake_case")]
pub enum OAuth2Grant {
    /// Always uses PKCE with S256.
    AuthorizationCode { authorization_url: String },
    ClientCredentials,
    DeviceCode { device_authorization_url: String },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Body {
    #[default]
    None,
    Text { syntax: TextSyntax, media_type: Option<String>, text: TextLines },
    Binary { file: FileRef },
    FormUrlEncoded { fields: Vec<Field> },
    Multipart { parts: Vec<Part> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSyntax { Raw, Json, Xml, Text }

/// Text split at "\n". Joining with "\n" restores it exactly, and Git shows useful diffs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TextLines(pub Vec<String>);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub enabled: bool,
    #[serde(flatten)]
    pub content: PartContent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PartContent {
    Text { value: String },
    File { file: FileRef },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileRef {
    /// Matches `request_asset.id` in the local database.
    pub asset_id: Uuid,
    pub file_name: String,
    pub media_type: Option<String>,
    /// `None` for a file linked from the user's disk: other clients must choose it themselves.
    pub content: Option<BlobRef>,
}

/// Content stored under `assets/`, named by its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobRef {
    pub hash: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    pub wire_size: u64,
    pub timing: Timing,
    #[serde(with = "time::serde::rfc3339")]
    pub received_at: OffsetDateTime,
    pub body: Option<BlobRef>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome { Completed, Partial, Cancelled, Failed }

/// What was actually sent, with secrets redacted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SentRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<HeaderEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaderEntry {
    pub name: String,
    pub value: String,
    /// Exact bytes, present only if the value is not valid UTF-8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_hex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timing {
    /// From sending the request to the last body byte. Not server processing time.
    pub total_us: u64,
    /// From sending the request to the response headers.
    pub first_byte_us: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tombstone {
    pub id: Uuid,
    pub kind: ObjectKind,
    pub project_id: Uuid,
    pub revision: u64,
    pub deleted: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub deleted_at: OffsetDateTime,
    pub deleted_by: Uuid,
}

/// `repository.json`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub repository_id: Uuid,
    pub global_revision: u64,
    /// New for every commit. Tells apart two states with the same global revision.
    pub commit_id: Uuid,
    /// Up to 100 earlier commit IDs, newest first.
    pub recent_commits: Vec<Uuid>,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Project UUID → hash of its `index.json`.
    pub projects: BTreeMap<Uuid, String>,
    pub clients: BTreeMap<Uuid, ClientEntry>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientEntry {
    pub name: Option<String>,
    pub last_synced_revision: u64,
    #[serde(with = "time::serde::rfc3339")]
    pub last_seen_at: OffsetDateTime,
}

/// `projects/<id>/index.json`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectIndex {
    pub project_id: Uuid,
    pub objects: BTreeMap<Uuid, IndexEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub kind: ObjectKind,
    pub revision: u64,
    /// Content hash; `None` for a tombstone.
    pub hash: Option<String>,
}

/// Every JSON file starts with these two fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileEnvelope<T> {
    pub format_version: u32,
    /// "project", "collection", "request", "response", "tombstone", "repository" or "index".
    #[serde(rename = "type")]
    pub file_type: String,
    #[serde(flatten)]
    pub content: T,
}
```

## 3.2 Content hash

`content_hash` = BLAKE3 over the canonical JSON of an object (sorted keys, no insignificant whitespace), **without**
`revision`, `created_at`, `updated_at` and `updated_by`. Two clients that make the same edit independently therefore get
the same hash, and no conflict is reported.

## 3.3 Variable resolution

1. Look in the collection, then in the project. The first match wins.
2. Values may contain further variables. A cycle is an error that names the variables involved.
3. Resolution happens in memory when sending. The stored request is never changed.
4. Values are inserted **before** URL and form encoding, so special characters are encoded correctly. In text bodies they
   are inserted verbatim.
5. Binary bodies are never searched for variables.
6. The resolver records which outputs contained secrets. This drives redaction of the stored `sent` request and of logs.

## 3.4 Secrets

- A credential field accepts a pure variable reference (`{{token}}`) or a literal. A literal is encrypted at once and the
  definition keeps only its `secret_ref`.
- Variables have a "secret" switch with the same effect.
- Another client sees that a value is required, but not the value. The UI shows "needs a value on this device".
- Secret values use a wrapper type whose `Debug` output is redacted, so they cannot reach a log by accident.
- Secrets typed in ordinary places, such as an `Authorization` header or a password in a URL, trigger a warning on commit
  and on export, with a one-click move into a secret.

## 3.5 HTTP execution

The engine takes a resolved request and emits events: `started`, `headers`, `progress`, `finished`.

- Redirects are followed by our engine, not by reqwest. Each hop can be shown, and credentials are dropped when the origin
  changes.
- Automatic decompression in reqwest is off, so the original headers survive. Our code decodes the stream.
- Cancelling keeps what has already arrived.
- OAuth callbacks use a listener on `127.0.0.1` with a random port, checked `state`, PKCE, a time limit, and the system browser.
- Switching off TLS verification is possible per request and always visibly marked.

**Phase 3 starts with a spike** to check in reqwest: raw header bytes, removal of default headers, connection phase timing,
and CONNECT. If a required feature is impossible, only the `http` module changes.
