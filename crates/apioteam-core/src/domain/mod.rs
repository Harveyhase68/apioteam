//! Data and validation only: no SQL, HTTP or user interface types.

mod hash;
mod model;

pub use hash::content_hash;
pub use model::*;

use time::OffsetDateTime;
use uuid::Uuid;

/// Current version of the JSON repository format.
pub const FORMAT_VERSION: u32 = 1;

/// Current time in the precision that is stored everywhere: milliseconds.
pub fn now() -> OffsetDateTime {
    let now = OffsetDateTime::now_utc();
    now.replace_millisecond(now.millisecond()).unwrap_or(now)
}

/// Milliseconds since the Unix epoch, as stored in the database.
pub fn to_millis(time: OffsetDateTime) -> i64 {
    (time.unix_timestamp_nanos() / 1_000_000) as i64
}

pub fn from_millis(millis: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

impl ObjectMeta {
    /// Metadata of a new object. Revision 0 means "never committed".
    pub fn new(client_id: Uuid) -> Self {
        let now = now();
        Self {
            id: Uuid::now_v7(),
            revision: 0,
            created_at: now,
            updated_at: now,
            updated_by: client_id,
            deleted: false,
        }
    }
}

impl Project {
    pub fn new(name: impl Into<String>, client_id: Uuid) -> Self {
        Self {
            meta: ObjectMeta::new(client_id),
            name: name.into(),
            sort_key: String::new(),
            content: ProjectContent::default(),
        }
    }
}

impl Collection {
    pub fn new(project_id: Uuid, name: impl Into<String>, client_id: Uuid) -> Self {
        Self {
            meta: ObjectMeta::new(client_id),
            project_id,
            name: name.into(),
            sort_key: String::new(),
            content: CollectionContent::default(),
        }
    }
}

impl Request {
    pub fn new(collection_id: Uuid, name: impl Into<String>, client_id: Uuid) -> Self {
        Self {
            meta: ObjectMeta::new(client_id),
            collection_id,
            name: name.into(),
            sort_key: String::new(),
            content: RequestContent::default(),
        }
    }
}

impl Body {
    pub fn files(&self) -> Vec<&FileRef> {
        match self {
            Self::Binary { file } => vec![file],
            Self::Multipart { parts } => parts
                .iter()
                .filter_map(|part| match &part.content {
                    PartContent::File { file } => Some(file),
                    PartContent::Text { .. } => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn files_mut(&mut self) -> Vec<&mut FileRef> {
        match self {
            Self::Binary { file } => vec![file],
            Self::Multipart { parts } => parts
                .iter_mut()
                .filter_map(|part| match &mut part.content {
                    PartContent::File { file } => Some(file),
                    PartContent::Text { .. } => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

impl From<&str> for TextLines {
    fn from(text: &str) -> Self {
        Self(text.split('\n').map(str::to_owned).collect())
    }
}

impl std::fmt::Display for TextLines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.join("\n"))
    }
}

/// SQL that finds the IDs stored under `key` in all JSON of the database.
pub(crate) fn references(key: &str) -> String {
    let places = [
        ("project", "definition"),
        ("collection", "definition"),
        ("request", "definition"),
        ("draft", "definition"),
        ("setting", "value"),
        ("sync_base", "definition"),
        ("sync_base", "previous_definition"),
        ("conflict", "base"),
        ("conflict", "local"),
        ("conflict", "remote"),
    ];
    let select = |(table, column)| {
        // Looking for the text first avoids parsing everything.
        format!(
            "SELECT j.value FROM {table} t, json_tree(t.{column}) j
             WHERE instr(t.{column}, '\"{key}\"') > 0 AND j.key = '{key}' AND j.value IS NOT NULL"
        )
    };
    places.map(select).join(" UNION ALL ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Serialize, de::DeserializeOwned};
    use serde_json::{Value, json};

    /// The examples in the format documentation are the reference for these types.
    fn documented_examples() -> Vec<Value> {
        let doc = include_str!("../../../../docs/architecture/04-repository-format.md");
        doc.replace("\r\n", "\n")
            .split("```json\n")
            .skip(1)
            .map(|part| serde_json::from_str(part.split("```").next().unwrap()).unwrap())
            .collect()
    }

    fn assert_round_trip<T: Serialize + DeserializeOwned>(value: &Value) {
        let parsed: FileEnvelope<T> = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(&serde_json::to_value(&parsed).unwrap(), value);
    }

    #[test]
    fn documented_examples_survive_a_round_trip_with_unknown_fields() {
        let mut seen = Vec::new();
        for mut example in documented_examples() {
            let kind = example["type"].as_str().unwrap().to_owned();
            let extensible = !matches!(kind.as_str(), "index" | "tombstone");
            if extensible {
                example["from_the_future"] = json!({ "nested": [1, 2.5, null] });
            }
            if example.get("settings").is_some() {
                example["settings"]["from_the_future"] = json!("kept");
            }
            match kind.as_str() {
                "repository" => assert_round_trip::<Manifest>(&example),
                "index" => assert_round_trip::<ProjectIndex>(&example),
                "project" => assert_round_trip::<Project>(&example),
                "request" => assert_round_trip::<Request>(&example),
                "response" => assert_round_trip::<Response>(&example),
                "tombstone" => assert_round_trip::<Tombstone>(&example),
                other => panic!("undocumented type {other}"),
            }
            seen.push(kind);
        }
        assert_eq!(seen.len(), 6);
    }

    #[test]
    fn collection_and_every_body_and_auth_type_survive_a_round_trip() {
        let client = Uuid::new_v4();
        let collection = Collection::new(Uuid::now_v7(), "Orders", client);
        let json = serde_json::to_string(&collection).unwrap();
        assert_eq!(serde_json::from_str::<Collection>(&json).unwrap(), collection);

        let file = FileRef {
            asset_id: Uuid::now_v7(),
            file_name: "a.bin".into(),
            media_type: None,
            content: Some(BlobRef { hash: "blake3:00".into(), size: u64::MAX }),
        };
        let field = Field { name: "a".into(), value: None, enabled: true, description: "x".into() };
        let secret = SecretOrText::Secret { secret_ref: Uuid::now_v7() };
        let text = SecretOrText::Text("{{token}}".into());
        let bodies = [
            Body::None,
            Body::Text { syntax: TextSyntax::Json, media_type: None, text: "{\n}".into() },
            Body::Binary { file: file.clone() },
            Body::FormUrlEncoded { fields: vec![field.clone(), field] },
            Body::Multipart {
                parts: vec![
                    Part {
                        name: "t".into(),
                        enabled: true,
                        content: PartContent::Text { value: "v".into() },
                    },
                    Part { name: "f".into(), enabled: false, content: PartContent::File { file } },
                ],
            },
        ];
        let auths = [
            Auth::None,
            Auth::ApiKey { name: "k".into(), value: secret.clone(), placement: ApiKeyPlacement::Query },
            Auth::Basic { username: "u".into(), password: text.clone() },
            Auth::Bearer { token: text.clone() },
            Auth::JwtBearer { algorithm: "HS256".into(), claims: "{}".into(), key: secret.clone() },
            Auth::OAuth1 {
                signature_method: "HMAC-SHA1".into(),
                consumer_key: "c".into(),
                consumer_secret: secret.clone(),
                token: "t".into(),
                token_secret: secret.clone(),
            },
            Auth::OAuth2 {
                grant: OAuth2Grant::AuthorizationCode {
                    authorization_url: "https://a.example".into(),
                    redirect_port: None,
                },
                token_url: "https://t.example".into(),
                client_id: "id".into(),
                client_secret: Some(secret),
                scopes: vec!["read".into()],
            },
        ];
        for body in bodies {
            for auth in &auths {
                let mut request = Request::new(collection.meta.id, "R", client);
                request.content.body = body.clone();
                request.content.auth = auth.clone();
                let json = serde_json::to_string(&request).unwrap();
                assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), request);
            }
        }
    }

    #[test]
    fn new_objects_get_unique_ordered_v7_ids() {
        let ids: Vec<_> = (0..10_000).map(|_| ObjectMeta::new(Uuid::nil()).id).collect();
        assert!(ids.iter().all(|id| id.get_version_num() == 7));
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn text_lines_restore_the_exact_text() {
        for text in ["", "\n", "a", "a\n", "a\r\nb\n\nc", "\u{feff}ä\n"] {
            assert_eq!(TextLines::from(text).to_string(), text);
        }
    }
}
