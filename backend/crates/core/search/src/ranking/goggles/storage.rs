//! # Goggle Storage
//!
//! Goggles in [goggles keyspace][prieco_core_meta::PriecoMetaStorage::goggles_ks], key is goggle id.
//! Public list is cached until a goggle changes.
//!
//! [Built-in goggles][BUILTIN_GOGGLE_FILES] are compiled in, they're web search types next to General.
//! They're never in the keyspace, so refresh never touches them, and they aren't in the store.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-07-12
//! * Last Modified: 2026-12-26
//!
//! ## Planned Improvements
//!
//! - [ ] None

use once_cell::sync::Lazy;
use parking_lot::RwLock;
use prieco_core_meta::PRIECO_META;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use prieco_core_base::url_to_id;
use time::OffsetDateTime;

use super::parse::parse_goggle;
use super::types::{Goggle, GoggleRules};

/// Built-in goggles: web search type label, URL served by PriEco, goggle text.
pub static BUILTIN_GOGGLE_FILES: [(&str, &str, &str); 2] = [
    (
        "Scholar",
        "https://prieco.net/goggles/scholar.goggle",
        include_str!("../../../../../../data/goggles/scholar.goggle"),
    ),
    (
        "Small Web",
        "https://prieco.net/goggles/smallweb.goggle",
        include_str!("../../../../../../data/goggles/smallweb.goggle"),
    ),
];
/// Parsed [BUILTIN_GOGGLE_FILES].
pub(super) static BUILTIN_GOGGLES: Lazy<Vec<Goggle>> = Lazy::new(|| {
    BUILTIN_GOGGLE_FILES
        .iter()
        .map(|(_, url, text)| {
            let meta = parse_goggle(text);
            Goggle {
                id: url_to_id(url),
                name: meta.name,
                description: meta.description,
                public: meta.public,
                author: meta.author,
                avatar: meta.avatar,
                rules: meta.rules,
                url: url.to_string(),
                fetched_at: 0,
                content_hash: url_to_id(text),
            }
        })
        .collect()
});

/// Public goggles without rules.
static PUBLIC_CACHE: Lazy<RwLock<Option<Arc<Vec<Goggle>>>>> = Lazy::new(|| RwLock::new(None));
/// Changes on every write, so an old list isn't cached after a write.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Saves goggle.
///
/// # Panics
///
/// If write fails.
pub fn put(goggle: &Goggle) {
    let key = goggle.id.to_be_bytes();
    let value = serde_json::to_vec(goggle).expect("Failed to serialize StoredGoggle");
    PRIECO_META
        .goggles_ks
        .insert(key, &value)
        .expect("Failed to write goggle");
    invalidate_public();
}

/// Goggle by id, built-in goggles first.
pub fn get(id: u64) -> Option<Goggle> {
    if let Some(builtin) = BUILTIN_GOGGLES.iter().find(|g| g.id == id) {
        return Some(builtin.clone());
    }

    let raw = PRIECO_META.goggles_ks.get(id.to_be_bytes()).ok()??;
    serde_json::from_slice(&raw).ok()
}

/// Removes goggle.
pub fn delete(id: u64) {
    let _ = PRIECO_META.goggles_ks.remove(id.to_be_bytes());
    invalidate_public();
}

/// Marks goggle as downloaded now.
pub fn touch_fetched_at(id: u64) {
    if let Some(mut g) = get(id) {
        g.fetched_at = OffsetDateTime::now_utc().unix_timestamp();
        put(&g);
    }
}

/// All stored goggles, without built-in goggles.
pub fn list_all() -> Vec<Goggle> {
    PRIECO_META
        .goggles_ks
        .iter()
        .filter_map(|guard| serde_json::from_slice(&guard.value().ok()?).ok())
        .collect()
}

/// Public goggles for store and settings, without rules and built-in goggles.
pub fn list_public() -> Vec<Goggle> {
    if let Some(cached) = PUBLIC_CACHE.read().as_ref() {
        return cached.as_ref().clone();
    }

    let gen_before = GENERATION.load(Ordering::SeqCst);
    let fresh: Arc<Vec<Goggle>> = Arc::new(
        list_all()
            .into_iter()
            .filter(|g| g.public)
            .map(|mut g| {
                g.rules = GoggleRules::default();
                g
            })
            .collect(),
    );

    let mut slot = PUBLIC_CACHE.write();
    if GENERATION.load(Ordering::SeqCst) == gen_before {
        *slot = Some(Arc::clone(&fresh));
    }
    fresh.as_ref().clone()
}

/* Helper function */
/// Drops cached public list.
fn invalidate_public() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    *PUBLIC_CACHE.write() = None;
}
