//! User profile stored in the cache — mirrors `cache/profile.py`.
//!
//! Persistence is via the `FeedCache` trait (`RedbCache` on disk or
//! `InMemoryCache`); encryption was removed by decision in Phase 5, so
//! profiles are plain JSON values in the store.

use serde_json::Value;

use crate::rsnews::error::{Error, Result};

use super::FeedCache;

pub const PROFILE_SCHEMA: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserProfile {
    pub user_id: String,
    pub interests: Vec<String>,
    pub categories: Vec<String>,
    pub languages: Vec<String>,
    pub preferred_sources: Vec<String>,
    pub blocked_sources: Vec<String>,
    pub schema_version: u32,
}

impl UserProfile {
    pub fn new(user_id: impl Into<String>) -> Self {
        UserProfile {
            user_id: user_id.into(),
            schema_version: PROFILE_SCHEMA,
            ..Default::default()
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != PROFILE_SCHEMA {
            return Err(Error::config("Unsupported user profile schema"));
        }
        if self.user_id.trim().is_empty() {
            return Err(Error::config("user_id is required"));
        }
        if self.user_id.len() > 256 {
            return Err(Error::config("user_id is too long"));
        }
        for (field, values) in [
            ("interests", &self.interests),
            ("categories", &self.categories),
            ("languages", &self.languages),
            ("preferred_sources", &self.preferred_sources),
            ("blocked_sources", &self.blocked_sources),
        ] {
            if values.iter().any(|v| v.trim().is_empty()) {
                return Err(Error::config(format!("{field} contains invalid values")));
            }
        }
        Ok(())
    }

    pub fn to_value(&self) -> Result<Value> {
        self.validate()?;
        Ok(serde_json::json!({
            "schema_version": self.schema_version,
            "user_id": self.user_id,
            "interests": self.interests,
            "categories": self.categories,
            "languages": self.languages,
            "preferred_sources": self.preferred_sources,
            "blocked_sources": self.blocked_sources,
        }))
    }

    pub fn from_value(data: &Value) -> Result<Self> {
        let obj = data
            .as_object()
            .ok_or_else(|| Error::config("Profile must be an object"))?;
        let str_list = |key: &str| -> Vec<String> {
            obj.get(key)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let profile = UserProfile {
            user_id: obj.get("user_id").and_then(Value::as_str).unwrap_or("").to_string(),
            interests: str_list("interests"),
            categories: str_list("categories"),
            languages: str_list("languages"),
            preferred_sources: str_list("preferred_sources"),
            blocked_sources: str_list("blocked_sources"),
            schema_version: obj.get("schema_version").and_then(Value::as_u64).unwrap_or(0) as u32,
        };
        profile.validate()?;
        Ok(profile)
    }
}

pub fn store_user_profile(cache: &dyn FeedCache, profile: &UserProfile) -> Result<()> {
    let value = profile.to_value()?;
    cache.set("user_profile", &profile.user_id, value, None);
    Ok(())
}

pub fn load_user_profile(cache: &dyn FeedCache, user_id: &str) -> Option<UserProfile> {
    let data = cache.get("user_profile", user_id)?;
    let profile = UserProfile::from_value(&data).ok()?;
    if profile.user_id != user_id {
        return None;
    }
    Some(profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rsnews::cache::InMemoryCache;

    #[test]
    fn roundtrip_and_validation() {
        let cache = InMemoryCache::new();
        let mut profile = UserProfile::new("u1");
        profile.interests = vec!["climate".into()];
        store_user_profile(&cache, &profile).unwrap();
        let loaded = load_user_profile(&cache, "u1").unwrap();
        assert_eq!(loaded.interests, vec!["climate".to_string()]);
        assert!(load_user_profile(&cache, "nobody").is_none());

        let bad = UserProfile { user_id: "  ".into(), schema_version: 1, ..Default::default() };
        assert!(bad.validate().is_err());
        let bad_schema = UserProfile { schema_version: 99, ..UserProfile::new("u") };
        assert!(bad_schema.validate().is_err());
    }

    #[test]
    fn malformed_cached_data_is_not_trusted() {
        let cache = InMemoryCache::new();
        cache.set("user_profile", "u2", serde_json::json!({"user_id": 3}), None);
        assert!(load_user_profile(&cache, "u2").is_none());
    }
}
