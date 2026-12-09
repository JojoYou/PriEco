//! # PriEco Core Index
//!
//! Search index: full text, vectors and PageRank.
//!
//! * [index] - Tantivy index and [PriecoIndex].
//! * [ingest] - Writes crawled pages to an index.
//! * [vector] - IVF centroids.
//! * [pagerank] - PageRank scores.

pub mod index;
pub mod ingest;
pub mod pagerank;
pub mod vector;

pub use index::*;
pub use pagerank::*;
pub use vector::*;
