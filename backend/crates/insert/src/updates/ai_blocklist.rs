//! # AI Blocklist Update
//!
//! [Update] that removes pages of AI generated content sites.
//!
//! ## Architecture
//!
//! 1. [**Load**:][AiBlocklistUpdate::new] Reads domains from 'data/ai_domains.txt'.
//!     * Source: <https://codeberg.org/just_a_husk/uBlockOrigin-AI-Blocklist> (CC0).
//! 2. [**Match**:][AiBlocklistUpdate::apply] Page host and every parent domain are checked.
//!     * Blocked page is [deleted][UpdateAction::Deleted].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-26
//! * Last Modified: 2026-12-26
//!
//! ## Planned Improvements
//!
//! - [ ] None

use std::collections::HashSet;

use prieco_core_base::WebDocument;
use url::Url;

use crate::update::{Update, UpdateAction};

/* Constants */
/// AI content domains, one per line, lowercase, without 'www.'.
const AI_DOMAINS: &str = include_str!("../../../../data/ai_domains.txt");

/* Structures */
/// Removes pages of domains from the AI blocklist.
pub struct AiBlocklistUpdate {
    /// Blocked domains, lowercase.
    domains: HashSet<&'static str>,
}

impl AiBlocklistUpdate {
    /// Update with domains from [AI_DOMAINS].
    pub fn new() -> Self {
        Self {
            domains: AI_DOMAINS
                .lines()
                .map(|line| line.trim())
                .filter(|line| !line.is_empty())
                .collect(),
        }
    }
}

impl Default for AiBlocklistUpdate {
    fn default() -> Self {
        Self::new()
    }
}

impl Update for AiBlocklistUpdate {
    fn id(&self) -> &'static str {
        "ai_blocklist_v1"
    }

    fn apply(&self, doc: &mut WebDocument) -> UpdateAction {
        let host = match Url::parse(&doc.url)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_lowercase()))
        {
            Some(h) => h,
            None => return UpdateAction::Unchanged,
        };

        // Host and its parent domains
        let mut domain = host.as_str();
        loop {
            if self.domains.contains(domain) {
                return UpdateAction::Deleted;
            }

            match domain.split_once('.') {
                Some((_, parent)) if parent.contains('.') => domain = parent,
                _ => return UpdateAction::Unchanged,
            }
        }
    }
}
