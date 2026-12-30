//! # No Domain Update
//!
//! [Update] that removes pages without a real domain.
//!
//! ## Architecture
//!
//! 1. [**Match**:][NoDomainUpdate::apply] Page URL is parsed and its domain is read.
//!     * Unparsable URL (titles, missing scheme) is [deleted][UpdateAction::Deleted].
//!     * URL with an IP address instead of a domain is [deleted][UpdateAction::Deleted].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-30
//! * Last Modified: 2026-12-30
//!
//! ## Planned Improvements
//!
//! - [ ] None

use prieco_core_base::WebDocument;
use url::Url;

use crate::update::{Update, UpdateAction};

/* Structures */
/// Removes pages whose URL has no domain.
pub struct NoDomainUpdate;

impl Update for NoDomainUpdate {
    fn id(&self) -> &'static str {
        "no_domain_v1"
    }

    fn apply(&self, doc: &mut WebDocument) -> UpdateAction {
        match Url::parse(&doc.url) {
            Ok(url) if url.domain().is_some() => UpdateAction::Unchanged,
            _ => UpdateAction::Deleted,
        }
    }
}
