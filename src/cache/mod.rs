//! Cache backends + user profiles — mirrors `cache/` in Python, minus
//! encryption: the Phase 5 decision removed Fernet/crypto entirely, so
//! persistence is a plain `redb` store (`store::RedbCache`) behind the
//! same trait, plus the in-memory backend for tests/sessions.

pub mod profile;
pub mod store;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

pub use profile::{load_user_profile, store_user_profile, UserProfile};
pub use store::{CacheStats, RedbCache};

/// Minimal JSON-valued cache interface (profiles now; encrypted
/// backend in this module below).
pub trait FeedCache: Send + Sync {
    fn get(&self, namespace: &str, key: &str) -> Option<Value>;
    fn set(&self, namespace: &str, key: &str, value: Value, ttl: Option<u64>);
    /// Delete an entry. Default: backend cannot delete (returns false).
    fn delete(&self, _namespace: &str, _key: &str) -> bool {
        false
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
            .remove(&(namespace.to_string(), key.to_string()));
        true
    }
}
