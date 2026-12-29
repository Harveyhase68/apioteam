//! Passwords and tokens. They are encrypted in the database with a key that
//! only the credential store of the operating system knows.
//!
//! A secret never changes: new text becomes a new secret. Drafts, undo and
//! copies therefore work as for any other content. Unused ones are removed
//! when the database is opened.

use crate::domain::{SecretOrText, now, to_millis};
use crate::{Error, Result};
use aws_lc_rs::aead::{AES_256_GCM_SIV, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::rand;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::sync::{Mutex, PoisonError};
use ts_rs::TS;
use uuid::Uuid;

const KEY_LEN: usize = 32;

/// Where the encryption key is kept.
pub trait KeyStore: Send + Sync {
    /// `Ok(None)` only if there is certainly no key yet.
    fn load(&self) -> std::result::Result<Option<Vec<u8>>, String>;
    fn save(&self, key: &[u8]) -> std::result::Result<(), String>;
}

/// Windows Credential Manager, macOS Keychain or the Secret Service on Linux.
pub struct SystemKeys;

impl SystemKeys {
    fn entry() -> std::result::Result<keyring::Entry, String> {
        keyring::Entry::new("io.github.harveyhase68.apioteam", "database key").map_err(|e| e.to_string())
    }
}

impl KeyStore for SystemKeys {
    fn load(&self) -> std::result::Result<Option<Vec<u8>>, String> {
        match Self::entry()?.get_secret() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }
    fn save(&self, key: &[u8]) -> std::result::Result<(), String> {
        Self::entry()?.set_secret(key).map_err(|error| error.to_string())
    }
}

/// Encrypts and decrypts. The key is loaded when it is first needed.
pub struct Vault {
    store: Box<dyn KeyStore>,
    key: Mutex<Option<Key>>,
}

#[derive(Clone, Copy)]
struct Key {
    bytes: [u8; KEY_LEN],
    /// Without a credential store, secrets last until the application closes.
    permanent: bool,
}

/// The result of entering text into a field for credentials.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "http.ts")]
pub struct Protected {
    pub value: SecretOrText,
    pub permanent: bool,
}

impl Vault {
    pub fn new(store: Box<dyn KeyStore>) -> Self {
        Self { store, key: Mutex::new(None) }
    }

    fn key(&self) -> Result<Key> {
        let mut slot = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(key) = *slot {
            return Ok(key);
        }
        let mut new = [0; KEY_LEN];
        rand::fill(&mut new).map_err(|_| Error::Panicked)?;
        let key = match self.store.load().map(|key| key.map(<[u8; KEY_LEN]>::try_from)) {
            Ok(Some(Ok(bytes))) => Key { bytes, permanent: true },
            Ok(None) => Key { bytes: new, permanent: self.store.save(&new).is_ok() },
            // An existing key is never replaced: it may be readable again later.
            Ok(Some(Err(_))) | Err(_) => Key { bytes: new, permanent: false },
        };
        *slot = Some(key);
        Ok(key)
    }

    fn cipher(key: Key) -> Result<LessSafeKey> {
        let key = UnboundKey::new(&AES_256_GCM_SIV, &key.bytes).map_err(|_| Error::Panicked)?;
        Ok(LessSafeKey::new(key))
    }

    /// Stores text as a secret. Nothing, or just a variable, needs no protection.
    pub fn protect(&self, connection: &Connection, text: &str) -> Result<Protected> {
        if text.is_empty() || crate::http::is_variable(text) {
            return Ok(Protected { value: SecretOrText::Text(text.into()), permanent: true });
        }
        let id = Uuid::now_v7();
        let key = self.key()?;
        self.store_secret(connection, id, key, text)?;
        Ok(Protected { value: SecretOrText::Secret { secret_ref: id }, permanent: key.permanent })
    }

    fn store_secret(&self, connection: &Connection, id: Uuid, key: Key, text: &str) -> Result<()> {
        let mut nonce = [0; NONCE_LEN];
        rand::fill(&mut nonce).map_err(|_| Error::Panicked)?;
        let mut data = text.as_bytes().to_vec();
        // The ID is authenticated, so that ciphertexts cannot be exchanged.
        Self::cipher(key)?
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(id.as_bytes()),
                &mut data,
            )
            .map_err(|_| Error::Panicked)?;
        connection.execute(
            "INSERT INTO secret (id, nonce, ciphertext, updated_at) VALUES (?1, ?2, ?3, ?4)",
            params![id.to_string(), nonce, data, to_millis(now())],
        )?;
        Ok(())
    }

    /// `None` if this computer does not have the value or cannot decrypt it.
    pub fn reveal(&self, connection: &Connection, id: Uuid) -> Result<Option<String>> {
        let row: Option<([u8; NONCE_LEN], Vec<u8>)> = connection
            .prepare_cached("SELECT nonce, ciphertext FROM secret WHERE id = ?1")?
            .query_row([id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((nonce, mut data)) = row else { return Ok(None) };
        let nonce = Nonce::assume_unique_for_key(nonce);
        let opened = Self::cipher(self.key()?)?.open_in_place(nonce, Aad::from(id.as_bytes()), &mut data);
        Ok(opened.ok().and_then(|text| String::from_utf8(text.to_vec()).ok()))
    }
}

/// Called when a database is opened, when no undo step can bring one back.
pub fn remove_unused(connection: &Connection) -> Result<()> {
    let references = |table: &str, column: &str| {
        format!("SELECT j.value FROM {table} t, json_tree(t.{column}) j WHERE j.key = 'secret_ref'")
    };
    let used = [
        references("project", "definition"),
        references("collection", "definition"),
        references("request", "definition"),
        references("draft", "definition"),
        references("setting", "value"),
        references("sync_base", "definition"),
        references("sync_base", "previous_definition"),
        references("conflict", "base"),
        references("conflict", "local"),
        references("conflict", "remote"),
        "SELECT credential_id FROM repository WHERE credential_id IS NOT NULL".into(),
    ]
    .join(" UNION ALL ");
    connection.execute(&format!("DELETE FROM secret WHERE id NOT IN ({used})"), [])?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::db::{Database, IfMissing};
    use std::sync::Arc;

    /// A credential store for tests.
    #[derive(Clone, Default)]
    pub struct Memory(Arc<Mutex<Option<Vec<u8>>>>);

    impl KeyStore for Memory {
        fn load(&self) -> std::result::Result<Option<Vec<u8>>, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, key: &[u8]) -> std::result::Result<(), String> {
            *self.0.lock().unwrap() = Some(key.into());
            Ok(())
        }
    }

    struct Broken;
    impl KeyStore for Broken {
        fn load(&self) -> std::result::Result<Option<Vec<u8>>, String> {
            Err("locked".into())
        }
        fn save(&self, _: &[u8]) -> std::result::Result<(), String> {
            panic!("must not replace a key it could not read")
        }
    }

    fn database(folder: &tempfile::TempDir) -> Connection {
        let path = folder.path().join("a.db");
        drop(Database::open(&path, IfMissing::Create).unwrap());
        Connection::open(path).unwrap()
    }

    fn id(value: &SecretOrText) -> Uuid {
        match value {
            SecretOrText::Secret { secret_ref } => *secret_ref,
            SecretOrText::Text(text) => panic!("{text} is not protected"),
        }
    }

    #[test]
    fn secrets_are_encrypted_and_survive_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let db = database(&folder);
        let keys = Memory::default();
        let vault = Vault::new(Box::new(keys.clone()));
        let long = "canary ü".repeat(2000);
        let secret = vault.protect(&db, &long).unwrap();
        assert!(secret.permanent);
        let restarted = Vault::new(Box::new(keys));
        assert_eq!(restarted.reveal(&db, id(&secret.value)).unwrap().unwrap(), long);
        let elsewhere = Vault::new(Box::new(Memory::default()));
        assert_eq!(elsewhere.reveal(&db, id(&secret.value)).unwrap(), None);
        for entry in std::fs::read_dir(folder.path()).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap_or_default();
            assert!(!bytes.windows(6).any(|part| part == b"canary"));
        }
        for text in ["", "{{token}}", " {{ token }} "] {
            assert_eq!(vault.protect(&db, text).unwrap().value, SecretOrText::Text(text.into()));
        }
    }

    #[test]
    fn exchanged_ciphertexts_are_rejected() {
        let folder = tempfile::tempdir().unwrap();
        let db = database(&folder);
        let vault = Vault::new(Box::new(Memory::default()));
        let [a, b] = ["a", "b"].map(|text| id(&vault.protect(&db, text).unwrap().value));
        db.execute(
            "UPDATE secret SET (nonce, ciphertext) = (SELECT nonce, ciphertext FROM secret WHERE id = ?1) WHERE id = ?2",
            [a.to_string(), b.to_string()],
        )
        .unwrap();
        assert_eq!(vault.reveal(&db, b).unwrap(), None);
    }

    #[test]
    fn without_a_credential_store_secrets_last_for_the_session() {
        let folder = tempfile::tempdir().unwrap();
        let db = database(&folder);
        let vault = Vault::new(Box::new(Broken));
        let secret = vault.protect(&db, "canary").unwrap();
        assert!(!secret.permanent);
        assert_eq!(vault.reveal(&db, id(&secret.value)).unwrap().as_deref(), Some("canary"));
    }

    #[test]
    fn only_unused_secrets_are_removed() {
        let folder = tempfile::tempdir().unwrap();
        let db = database(&folder);
        let vault = Vault::new(Box::new(Memory::default()));
        let [used, unused] = ["a", "b"].map(|text| id(&vault.protect(&db, text).unwrap().value));
        db.execute(
            "INSERT INTO draft VALUES ('x', 'request', 0, ?1, 0)",
            [format!(r#"{{"auth":{{"token":{{"secret_ref":"{used}"}}}}}}"#)],
        )
        .unwrap();
        remove_unused(&db).unwrap();
        assert!(vault.reveal(&db, used).unwrap().is_some());
        assert!(vault.reveal(&db, unused).unwrap().is_none());
    }
}
