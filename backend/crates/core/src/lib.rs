//! # PriEco Core
//!
//! The search engine. Every part is its own crate, this one re-exports them all.
//!
//! * [prieco_core_base] - Constants, types, config, helpers.
//! * [prieco_core_meta] - Page storage.
//! * [prieco_core_analytics] - Anonymous analytics and latency.
//! * [prieco_core_index] - Tantivy, vectors, PageRank, ingest.
//! * [prieco_core_query] - Query understanding, embedder, reranker.
//! * [search] - Index search, ranking, peers.

pub use prieco_core_analytics::*;
pub use prieco_core_base::*;
pub use prieco_core_index::*;
pub use prieco_core_meta::*;
pub use prieco_core_query::*;
pub use prieco_core_search as search;
