//! # Goggle Resolve
//!
//! Rules of active goggles. Reading active ids from a request is in the web crate.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-07-12
//! * Last Modified: 2026-11-21
//!
//! ## Planned Improvements
//!
//! - [ ] None

use super::storage::get;
use super::types::GoggleRules;
use std::sync::Arc;

/// Rules of stored goggles, unknown ids are skipped.
pub fn load_goggles(ids: &[u64]) -> Vec<Arc<GoggleRules>> {
    ids.iter()
        .filter_map(|&id| get(id))
        .map(|g| Arc::new(g.rules))
        .collect()
}
