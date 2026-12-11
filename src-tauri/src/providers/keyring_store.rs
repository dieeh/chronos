use std::collections::HashMap;
use std::fmt;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::models::{AppError, AppResult};

const KEYRING_SERVICE_NAME: &str = "com.chronos.calendar";
// Windows Credential Manager enforces CRED_MAX_CREDENTIAL_BLOB_SIZE = 2560 bytes.
// Keep chunks at 2048 raw UTF-8 bytes via `set_secret` so large Microsoft tokens fit safely.
const MAX_KEYRING_CHUNK_BYTES: usize = 2048;

/// OAuth2 credentials persisted securely outside SQLite.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_utc: Option<String>,
}

impl fmt::Debug for StoredTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredTokens")
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_at_utc", &self.expires_at_utc)
            .finish()
    }
}

/// Persistence abstraction for OAuth2 access and refresh tokens.
pub trait TokenStore: Send + Sync {
    /// Persists tokens for `account_id`.
    fn save_tokens(&self, account_id: &str, tokens: &StoredTokens) -> AppResult<()>;

    /// Loads tokens for `account_id`, returning `None` if absent.
    fn load_tokens(&self, account_id: &str) -> AppResult<Option<StoredTokens>>;

    /// Deletes stored tokens for `account_id` (no-op if absent).
    fn delete_tokens(&self, account_id: &str) -> AppResult<()>;
}

/// Windows Credential Manager backed token store using the `keyring` crate.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringTokenStore;

impl KeyringTokenStore {
    /// Creates a new `KeyringTokenStore`.
    pub fn new() -> Self {
        Self
    }

    fn entry_key(account_id: &str) -> String {
        format!("oauth-tokens:{account_id}")
    }

    fn chunks_meta_key(account_id: &str) -> String {
        format!("oauth-tokens:{account_id}:chunks")
    }

    fn chunk_part_key(account_id: &str, index: usize) -> String {
        format!("oauth-tokens:{account_id}:part:{index}")
    }
}

fn split_payload_chunks(payload: &[u8], max_chunk_bytes: usize) -> Vec<&[u8]> {
    if payload.is_empty() {
        return vec![&[]];
    }
    payload.chunks(max_chunk_bytes).collect()
}

#[cfg(windows)]
fn delete_entry_if_present(key: &str) -> AppResult<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE_NAME, key)
        .map_err(|e| AppError::Keyring(format!("Failed to open keyring entry: {e}")))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(AppError::Keyring(format!(
            "Failed to delete credentials: {e}"
        ))),
    }
}

#[cfg(windows)]
fn read_chunk_count(account_id: &str) -> AppResult<Option<usize>> {
    let meta_key = KeyringTokenStore::chunks_meta_key(account_id);
    let meta_entry = keyring::Entry::new(KEYRING_SERVICE_NAME, &meta_key)
        .map_err(|e| AppError::Keyring(format!("Failed to open keyring entry: {e}")))?;
    match meta_entry.get_secret() {
        Ok(bytes) => {
            let text = String::from_utf8(bytes).map_err(|e| {
                AppError::Keyring(format!("Invalid UTF-8 in keyring chunk manifest: {e}"))
            })?;
            let count = text.trim().parse::<usize>().map_err(|e| {
                AppError::Keyring(format!("Invalid keyring chunk count '{text}': {e}"))
            })?;
            Ok(Some(count))
        }
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(AppError::Keyring(format!(
            "Failed to read credential manifest: {e}"
        ))),
    }
}

#[cfg(windows)]
fn cleanup_chunk_entries(account_id: &str, start_index: usize) -> AppResult<()> {
    let previous_count = read_chunk_count(account_id)?.unwrap_or(0);
    for idx in start_index..previous_count {
        delete_entry_if_present(&KeyringTokenStore::chunk_part_key(account_id, idx))?;
    }
    if start_index == 0 {
        delete_entry_if_present(&KeyringTokenStore::chunks_meta_key(account_id))?;
    }
    Ok(())
}

#[cfg(windows)]
impl TokenStore for KeyringTokenStore {
    fn save_tokens(&self, account_id: &str, tokens: &StoredTokens) -> AppResult<()> {
        let mut payload = serde_json::to_vec(tokens)
            .map_err(|e| AppError::Keyring(format!("Failed to serialize tokens: {e}")))?;

        if payload.len() <= MAX_KEYRING_CHUNK_BYTES {
            let key = Self::entry_key(account_id);
            let entry = keyring::Entry::new(KEYRING_SERVICE_NAME, &key)
                .map_err(|e| AppError::Keyring(format!("Failed to open keyring entry: {e}")))?;
            let save_res = entry
                .set_secret(&payload)
                .map_err(|e| AppError::Keyring(format!("Failed to save credentials: {e}")));
            payload.fill(0);
            save_res?;
            cleanup_chunk_entries(account_id, 0)?;
            return Ok(());
        }

        let chunks = split_payload_chunks(&payload, MAX_KEYRING_CHUNK_BYTES);
        let previous_count = read_chunk_count(account_id)?.unwrap_or(0);

        for (idx, chunk) in chunks.iter().enumerate() {
            let part_key = Self::chunk_part_key(account_id, idx);
            let entry = keyring::Entry::new(KEYRING_SERVICE_NAME, &part_key)
                .map_err(|e| AppError::Keyring(format!("Failed to open keyring chunk: {e}")))?;
            if let Err(e) = entry.set_secret(chunk) {
                payload.fill(0);
                return Err(AppError::Keyring(format!(
                    "Failed to save credential chunk: {e}"
                )));
            }
        }

        let chunk_count = chunks.len();
        let chunk_count_str = chunk_count.to_string();
        payload.fill(0);

        let meta_key = Self::chunks_meta_key(account_id);
        let meta_entry = keyring::Entry::new(KEYRING_SERVICE_NAME, &meta_key)
            .map_err(|e| AppError::Keyring(format!("Failed to open keyring manifest: {e}")))?;
        meta_entry
            .set_secret(chunk_count_str.as_bytes())
            .map_err(|e| AppError::Keyring(format!("Failed to save credential manifest: {e}")))?;

        for stale_idx in chunk_count..previous_count {
            delete_entry_if_present(&Self::chunk_part_key(account_id, stale_idx))?;
        }
        delete_entry_if_present(&Self::entry_key(account_id))?;

        Ok(())
    }

    fn load_tokens(&self, account_id: &str) -> AppResult<Option<StoredTokens>> {
        if let Some(chunk_count) = read_chunk_count(account_id)? {
            let mut combined = Vec::new();
            for idx in 0..chunk_count {
                let part_key = Self::chunk_part_key(account_id, idx);
                let entry = keyring::Entry::new(KEYRING_SERVICE_NAME, &part_key).map_err(|e| {
                    AppError::Keyring(format!("Failed to open keyring chunk: {e}"))
                })?;
                let bytes = match entry.get_secret() {
                    Ok(bytes) => bytes,
                    Err(keyring::Error::NoEntry) => {
                        combined.fill(0);
                        return Err(AppError::Keyring(format!(
                            "Missing credential chunk {idx} for account {account_id}"
                        )));
                    }
                    Err(e) => {
                        combined.fill(0);
                        return Err(AppError::Keyring(format!(
                            "Failed to read credential chunk: {e}"
                        )));
                    }
                };
                combined.extend_from_slice(&bytes);
            }
            let parsed = serde_json::from_slice::<StoredTokens>(&combined).map_err(|e| {
                AppError::Keyring(format!("Failed to parse chunked credentials: {e}"))
            });
            combined.fill(0);
            return Ok(Some(parsed?));
        }

        let key = Self::entry_key(account_id);
        let entry = keyring::Entry::new(KEYRING_SERVICE_NAME, &key)
            .map_err(|e| AppError::Keyring(format!("Failed to open keyring entry: {e}")))?;
        match entry.get_secret() {
            Ok(mut bytes) => {
                let first_try = serde_json::from_slice::<StoredTokens>(&bytes);
                bytes.fill(0);
                if let Ok(parsed) = first_try {
                    return Ok(Some(parsed));
                }
                // Fallback for legacy UTF-16 entries written via `set_password`.
                let raw = entry.get_password().map_err(|e| {
                    AppError::Keyring(format!("Failed to parse stored credentials: {e}"))
                })?;
                let parsed: StoredTokens = serde_json::from_str(&raw).map_err(|e| {
                    AppError::Keyring(format!("Failed to parse stored credentials: {e}"))
                })?;
                Ok(Some(parsed))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(AppError::Keyring(format!(
                "Failed to read credentials: {e}"
            ))),
        }
    }

    fn delete_tokens(&self, account_id: &str) -> AppResult<()> {
        cleanup_chunk_entries(account_id, 0)?;
        delete_entry_if_present(&Self::entry_key(account_id))?;
        Ok(())
    }
}

#[cfg(not(windows))]
impl TokenStore for KeyringTokenStore {
    fn save_tokens(&self, _account_id: &str, _tokens: &StoredTokens) -> AppResult<()> {
        let _ = KEYRING_SERVICE_NAME;
        let _ = MAX_KEYRING_CHUNK_BYTES;
        let _ = Self::entry_key("unused");
        let _ = Self::chunks_meta_key("unused");
        let _ = Self::chunk_part_key("unused", 0);
        let _ = split_payload_chunks(&[], 1);
        Err(AppError::Keyring(
            "Windows Credential Manager is only available on Windows".into(),
        ))
    }

    fn load_tokens(&self, _account_id: &str) -> AppResult<Option<StoredTokens>> {
        Err(AppError::Keyring(
            "Windows Credential Manager is only available on Windows".into(),
        ))
    }

    fn delete_tokens(&self, _account_id: &str) -> AppResult<()> {
        Err(AppError::Keyring(
            "Windows Credential Manager is only available on Windows".into(),
        ))
    }
}

/// Thread-safe in-memory token store for unit tests and non-persistent sessions.
#[derive(Debug, Default)]
pub struct InMemoryTokenStore {
    tokens: RwLock<HashMap<String, StoredTokens>>,
}

impl InMemoryTokenStore {
    /// Creates an empty in-memory token store.
    pub fn new() -> Self {
        Self {
            tokens: RwLock::new(HashMap::new()),
        }
    }
}

impl TokenStore for InMemoryTokenStore {
    fn save_tokens(&self, account_id: &str, tokens: &StoredTokens) -> AppResult<()> {
        let mut guard = self
            .tokens
            .write()
            .map_err(|_| AppError::Keyring("Token store lock poisoned".into()))?;
        guard.insert(account_id.to_string(), tokens.clone());
        Ok(())
    }

    fn load_tokens(&self, account_id: &str) -> AppResult<Option<StoredTokens>> {
        let guard = self
            .tokens
            .read()
            .map_err(|_| AppError::Keyring("Token store lock poisoned".into()))?;
        Ok(guard.get(account_id).cloned())
    }

    fn delete_tokens(&self, account_id: &str) -> AppResult<()> {
        let mut guard = self
            .tokens
            .write()
            .map_err(|_| AppError::Keyring("Token store lock poisoned".into()))?;
        guard.remove(account_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_tokens_debug_redacts_secrets() {
        let tokens = StoredTokens {
            access_token: "ya29.super-secret-access-token".into(),
            refresh_token: Some("1//super-secret-refresh-token".into()),
            expires_at_utc: Some("2026-12-12T00:00:00Z".into()),
        };

        let formatted = format!("{tokens:?}");
        assert!(!formatted.contains("ya29.super-secret-access-token"));
        assert!(!formatted.contains("1//super-secret-refresh-token"));
        assert!(formatted.contains("[REDACTED]"));
        assert!(formatted.contains("2026-12-12T00:00:00Z"));
    }

    #[test]
    fn in_memory_token_store_roundtrip() {
        let store = InMemoryTokenStore::new();
        let tokens = StoredTokens {
            access_token: "access-1".into(),
            refresh_token: Some("refresh-1".into()),
            expires_at_utc: Some("2026-12-12T00:00:00Z".into()),
        };

        assert_eq!(store.load_tokens("acc-1").expect("load empty"), None);
        store.save_tokens("acc-1", &tokens).expect("save");
        assert_eq!(
            store.load_tokens("acc-1").expect("load saved"),
            Some(tokens)
        );
        store.delete_tokens("acc-1").expect("delete");
        assert_eq!(store.load_tokens("acc-1").expect("load deleted"), None);
    }

    #[test]
    fn large_microsoft_tokens_split_within_windows_blob_limit() {
        let tokens = StoredTokens {
            access_token: "eyJ0eXAiOiJKV1QiLCJhbGciOiJSUzI1NiJ9.".repeat(60),
            refresh_token: Some("M.C507_BAY.2.U.MsaArtifacts.".repeat(70)),
            expires_at_utc: Some("2026-12-12T00:00:00Z".into()),
        };
        let bytes = serde_json::to_vec(&tokens).expect("serialize large tokens");
        assert!(bytes.len() > MAX_KEYRING_CHUNK_BYTES);

        let chunks = split_payload_chunks(&bytes, MAX_KEYRING_CHUNK_BYTES);
        assert!(chunks.len() >= 2);
        for chunk in &chunks {
            assert!(chunk.len() <= MAX_KEYRING_CHUNK_BYTES);
        }

        let reassembled: Vec<u8> = chunks.into_iter().flatten().copied().collect();
        let decoded: StoredTokens =
            serde_json::from_slice(&reassembled).expect("deserialize reassembled");
        assert_eq!(decoded, tokens);
    }
}
