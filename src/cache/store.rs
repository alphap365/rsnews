//! Persistent plain cache backed by `redb` — the Phase 5 cache.
//!
//! Encryption was removed by decision (no Fernet/RustCrypto): values are
//! stored as plain JSON with an optional expiry timestamp. This keeps
//! cache data inspectable/local and the dependency tree pure-Rust.
//! Semantics mirror Python's `EncryptedCache` minus the cipher:
//! namespace-scoped keys, TTL expiry on read, expired entries deleted
//! on access, malformed entries treated as missing.

use std::path::Path;

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde_json::Value;

use crate::error::{Error, Result};

use super::FeedCache;

const TABLE: TableDefinition<&str, &str> = TableDefinition::new("cache_entries");

#[derive(Clone, Debug, PartialEq)]
pub struct CacheStats {
    pub rows: usize,
    pub expired: usize,
    pub namespaces: Vec<String>,
}

pub struct RedbCache {
    db: Database,
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn db_err<E: std::fmt::Display>(context: &str) -> impl Fn(E) -> Error {
    let context = context.to_string();
    move |e| Error::Config(format!("{context}: {e}"))
}

impl RedbCache {
    pub fn new(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let db = Database::create(path).map_err(|e| {
            Error::Config(format!("could not open cache database {}: {e}", path.display()))
        })?;
        Ok(RedbCache { db })
    }

    fn compound_key(namespace: &str, key: &str) -> String {
        format!("{namespace}\u{0}{key}")
    }

    fn encode(value: &Value, expires_at: Option<u64>) -> String {
        serde_json::json!({"value": value, "expires_at": expires_at}).to_string()
    }

    fn decode(raw: &str) -> Option<(Value, Option<u64>)> {
        let parsed: Value = serde_json::from_str(raw).ok()?;
        let expires_at = parsed.get("expires_at").and_then(Value::as_u64);
        let value = parsed.get("value")?.clone();
        Some((value, expires_at))
    }

    fn is_expired(expires_at: Option<u64>) -> bool {
        expires_at.is_some_and(|expires| expires <= now_unix())
    }

    pub fn exists(&self, namespace: &str, key: &str) -> bool {
        self.get(namespace, key).is_some()
    }

    pub fn clear_namespace(&self, namespace: &str) -> Result<usize> {
        let prefix = format!("{namespace}\u{0}");
        let keys = self.keys_with_prefix(&prefix)?;
        let count = keys.len();
        if count > 0 {
            let txn = self.db.begin_write().map_err(db_err("cache clear begin"))?;
            {
                let mut table = txn.open_table(TABLE).map_err(db_err("cache clear table"))?;
                for key in &keys {
                    let _ = table.remove(key.as_str());
                }
            }
            txn.commit().map_err(db_err("cache clear commit"))?;
        }
        Ok(count)
    }

    pub fn purge_expired(&self) -> Result<usize> {
        let mut expired_keys = Vec::new();
        {
            let txn = self.db.begin_read().map_err(db_err("cache purge read"))?;
            let table = txn.open_table(TABLE).map_err(db_err("cache purge table"))?;
            for entry in table.iter().map_err(db_err("cache purge iter"))? {
                let Ok((key, value)) = entry else { continue };
                if let Some((_, expires_at)) = Self::decode(value.value()) {
                    if Self::is_expired(expires_at) {
                        expired_keys.push(key.value().to_string());
                    }
                }
            }
        }
        let count = expired_keys.len();
        if count > 0 {
            let txn = self.db.begin_write().map_err(db_err("cache purge write"))?;
            {
                let mut table = txn.open_table(TABLE).map_err(db_err("cache purge table"))?;
                for key in &expired_keys {
                    let _ = table.remove(key.as_str());
                }
            }
            txn.commit().map_err(db_err("cache purge commit"))?;
        }
        Ok(count)
    }

    pub fn stats(&self) -> Result<CacheStats> {
        let txn = self.db.begin_read().map_err(db_err("cache stats read"))?;
        let table = txn.open_table(TABLE).map_err(db_err("cache stats table"))?;
        let mut rows = 0usize;
        let mut expired = 0usize;
        let mut namespaces: Vec<String> = Vec::new();
        for entry in table.iter().map_err(db_err("cache stats iter"))? {
            let Ok((key, value)) = entry else { continue };
            rows += 1;
            if let Some((_, expires_at)) = Self::decode(value.value()) {
                if Self::is_expired(expires_at) {
                    expired += 1;
                }
            }
            let namespace = key.value().split('\u{0}').next().unwrap_or("").to_string();
            if !namespaces.contains(&namespace) {
                namespaces.push(namespace);
            }
        }
        namespaces.sort();
        Ok(CacheStats { rows, expired, namespaces })
    }

    fn keys_with_prefix(&self, prefix: &str) -> Result<Vec<String>> {
        let txn = self.db.begin_read().map_err(db_err("cache keys read"))?;
        let table = txn.open_table(TABLE).map_err(db_err("cache keys table"))?;
        let mut keys = Vec::new();
        for entry in table.range(prefix..).map_err(db_err("cache keys range"))? {
            let Ok((key, _)) = entry else { continue };
            let key_str = key.value();
            if !key_str.starts_with(prefix) {
                break;
            }
            keys.push(key_str.to_string());
        }
        Ok(keys)
    }
}

impl FeedCache for RedbCache {
    fn get(&self, namespace: &str, key: &str) -> Option<Value> {
        let compound = Self::compound_key(namespace, key);
        let txn = self.db.begin_read().ok()?;
        let table = txn.open_table(TABLE).ok()?;
        let guard = table.get(compound.as_str()).ok()??;
        let raw = guard.value().to_string();
        let (value, expires_at) = Self::decode(&raw)?;
        if Self::is_expired(expires_at) {
            self.delete(namespace, key);
            return None;
        }
        Some(value)
    }

    fn set(&self, namespace: &str, key: &str, value: Value, ttl: Option<u64>) {
        let expires_at = ttl.map(|secs| now_unix() + secs);
        let compound = Self::compound_key(namespace, key);
        let encoded = Self::encode(&value, expires_at);
        let Ok(txn) = self.db.begin_write() else { return };
        if let Ok(mut table) = txn.open_table(TABLE) {
            let _ = table.insert(compound.as_str(), encoded.as_str());
        }
        let _ = txn.commit();
    }

    fn delete(&self, namespace: &str, key: &str) -> bool {
        let compound = Self::compound_key(namespace, key);
        let Ok(txn) = self.db.begin_write() else { return false };
        let removed = {
            let Ok(mut table) = txn.open_table(TABLE) else { return false };
            table.remove(compound.as_str()).ok().flatten().is_some()
        };
        let _ = txn.commit();
        removed
    }

    fn keys(&self, namespace: &str) -> Vec<String> {
        let prefix = format!("{namespace}\u{0}");
        let keys = self.keys_with_prefix(&prefix).unwrap_or_default();
        keys.into_iter()
            .filter_map(|key| key.strip_prefix(&prefix).map(str::to_string))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::profile::{load_user_profile, store_user_profile, UserProfile};

    fn temp_cache() -> (RedbCache, std::path::PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("rsnews-cache-test-{}-{nanos}.redb", std::process::id()));
        let cache = RedbCache::new(&path).unwrap();
        (cache, path)
    }

    #[test]
    fn set_get_delete_and_expiry() {
        let (cache, path) = temp_cache();
        cache.set("ns", "k", serde_json::json!({"a": 1}), None);
        assert_eq!(cache.get("ns", "k"), Some(serde_json::json!({"a": 1})));
        assert!(cache.exists("ns", "k"));
        cache.set("ns", "ttl", serde_json::json!("x"), Some(0));
        assert_eq!(cache.get("ns", "ttl"), None); // expired (expires_at == now)
        assert!(cache.delete("ns", "k"));
        assert!(!cache.delete("ns", "k"));
        assert_eq!(cache.get("ns", "k"), None);
        drop(cache);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn stats_purge_and_clear_namespace() {
        let (cache, path) = temp_cache();
        cache.set("a", "1", serde_json::json!(1), None);
        cache.set("a", "2", serde_json::json!(2), Some(0));
        cache.set("b", "3", serde_json::json!(3), None);
        let stats = cache.stats().unwrap();
        assert_eq!(stats.rows, 3);
        assert_eq!(stats.expired, 1);
        assert_eq!(stats.namespaces, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(cache.purge_expired().unwrap(), 1);
        assert_eq!(cache.clear_namespace("a").unwrap(), 1);
        assert_eq!(cache.stats().unwrap().rows, 1);
        drop(cache);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn persists_across_reopen_and_profiles_roundtrip() {
        let (_, path) = temp_cache();
        {
            let cache = RedbCache::new(&path).unwrap();
            let mut profile = UserProfile::new("u1");
            profile.interests = vec!["climate".into()];
            store_user_profile(&cache, &profile).unwrap();
        }
        let cache = RedbCache::new(&path).unwrap();
        let loaded = load_user_profile(&cache, "u1").unwrap();
        assert_eq!(loaded.interests, vec!["climate".to_string()]);
        drop(cache);
        let _ = std::fs::remove_file(&path);
    }
}
