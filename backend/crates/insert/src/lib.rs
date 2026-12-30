//! # PriEco Inserter
//!
//! Inserts crawled pages to the index and keeps the index up to date.
//!
//! * [db_insert] - Inserts '.zip' files to meta storage, Tantivy and vector index.
//! * [update] - Applies rules to already indexed pages.
//! * [reindex] - Rebuilds Tantivy from meta storage, temporary.
//! * [updates] - The rules.

pub mod db_insert;
pub use db_insert::run;
pub mod update;
/// Rules for [update::UpdateEngine].
pub mod updates {
    pub mod ai_blocklist;
    pub mod no_domain;
}
pub mod reindex;
