//! Cache backends + user profiles — mirrors `cache/` in Python, minus
//! encryption: the Phase 5 decision removed Fernet/crypto entirely, so
//! persistence is a plain `redb` store (`store::RedbCache`) behind the
//! same trait, plus the in-memory backend for tests/sessions.

pub mod profile;
pub mod store;
pub mod watchlist;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

pub use profile::{load_user_profile, store_user_profile, UserProfile};
pub use store::{CacheStats, RedbCache};
pub use watchlist::{
    delete_watchlist, list_watchlists, load_watchlist, run_watchlist, save_watchlist, Watchlist,
};

/// Default on-disk cache location: `$RSNEWS_CACHE_DIR/cache.redb`, else
/// `$XDG_CACHE_HOME/rsnews/cache.redb`, else `~/.cache/rsnews/cache.redb`
/// (Windows uses `%LOCALAPPDATA%\rsnews\cache.redb`).
pub fn default_cache_path() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("RSNEWS_CACHE_DIR") {
        return std::path::PathBuf::from(dir).join("cache.redb");
    }
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        return std::path::PathBuf::from(dir).join("rsnews").join("cache.redb");
    }
    if cfg!(windows) {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            return std::path::PathBuf::from(dir).join("rsnews").join("cache.redb");
        }
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        return std::path::PathBuf::from(home)
            .join(".cache")
            .join("rsnews")
            .join("cache.redb");
    }
    std::env::temp_dir().join("rsnews-cache.redb")
}

/// Minimal JSON-valued cache interface (profiles now; encrypted
/// backend in this module below).
pub trait FeedCache: Send + Sync {
    fn get(&self, namespace: &str, key: &str) -> Option<Value>;
    fn set(&self, namespace: &str, key: &str, value: Value, ttl: Option<u64>);
    /// Delete an entry. Default: backend cannot delete (returns false).
    fn delete(&self, _namespace: &str, _key: &str) -> bool {
        false
    }
    /// List keys in a namespace. Default: backend cannot enumerate.
    fn keys(&self, _namespace: &str) -> Vec<String> {
        Vec::new()
    }
}

/// In-memory cache with per-entry TTL expiry. Used by tests and as a
/// session-local backend; not persistent.
#[derive(Default)]
pub struct InMemoryCache {
    inner: Mutex<HashMap<(String, String), (Value, Option<Instant>)>>,
}

impl InMemoryCache {
    pub fn new() -> Self {
        Self::default()
    }
}

impl FeedCache for InMemoryCache {
    fn get(&self, namespace: &str, key: &str) -> Option<Value> {
        let mut map = self.inner.lock().unwrap();
        let map_key = (namespace.to_string(), key.to_string());
        match map.get(&map_key) {
            Some((_, Some(expires_at))) if *expires_at <= Instant::now() => {
                map.remove(&map_key);
                None
            }
            Some((value, _)) => Some(value.clone()),
            None => None,
        }
    }

    fn set(&self, namespace: &str, key: &str, value: Value, ttl: Option<u64>) {
        let expires_at = ttl.map(|secs| Instant::now() + Duration::from_secs(secs));
        self.inner
            .lock()
            .unwrap()
            .insert((namespace.to_string(), key.to_string()), (value, expires_at));
    }

    fn delete(&self, namespace: &str, key: &str) -> bool {
        self.inner
            .lock()
            .unwrap()
            .remove(&(namespace.to_string(), key.to_string()))
            .is_some()
    }

    fn keys(&self, namespace: &str) -> Vec<String> {
        let mut map = self.inner.lock().unwrap();
        let now = Instant::now();
        let expired: Vec<(String, String)> = map
            .iter()
            .filter(|(_, (_, expires_at))| expires_at.is_some_and(|t| t <= now))
            .map(|(key, _)| key.clone())
            .collect();
        for key in expired {
            map.remove(&key);
        }
        let mut keys: Vec<String> = map
            .keys()
            .filter(|(ns, _)| ns == namespace)
            .map(|(_, key)| key.clone())
            .collect();
        keys.sort();
        keys
    }
}
