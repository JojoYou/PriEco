//! # PriEco Core Query
//!
//! Understanding the query.
//!
//! * [query] - Synonyms, intent, entities, bangs, spell check.
//! * [embedder] - Query embedding.
//! * [reranker] - BGE reranker.

pub mod embedder;
pub mod query;
pub mod reranker;

pub use embedder::*;
pub use query::*;
pub use reranker::*;
