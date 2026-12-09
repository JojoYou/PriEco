//! # PriEco Core
//!
//! Global constants, objects and functions used by all PriEco crates.
//!
//! * [constants] - Paths and sizes.
//! * [globals] - Shared types, config, HTTP clients, colors and icons.
//! * [helpers] - Small file, URL and hashing functions.
//! * [set_up] - Node config and first run set up.
//! * [work] - Work metering of benchmark searches.
//! * [meta] - Meta and blob storage.
//! * [index] - Tantivy index and [PriecoIndex].
//! * [vector] - IVF centroids.
//! * [embedder] - Query embedding.
//! * [reranker] - BGE reranker.
//! * [query] - Synonyms, intent, entities, bangs, spell check.
//! * [analytics] - Anonymous analytics and latency.

pub mod constants;
pub mod globals;
pub mod helpers;
pub mod set_up;
pub mod work;

pub mod analytics;
pub mod embedder;
pub mod index;
pub mod meta;
pub mod query;
pub mod reranker;
pub mod vector;

pub use constants::*;
pub use globals::*;
pub use helpers::*;

pub use analytics::*;
pub use embedder::*;
pub use index::*;
pub use meta::*;
pub use query::*;
pub use reranker::*;
pub use vector::*;
