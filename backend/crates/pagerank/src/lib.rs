//! # PriEco PageRank
//!
//! Computes PageRank from links found by the crawler and reads the scores.
//!
//! * [compute] - Runs everything.
//! * [import] - Adds new links to the graph.
//! * [nodes] - Builds CSR.
//! * [iter] - Power iteration.
//! * [reader] - [PAGERANK] scores used by search.

pub mod compute;
pub mod import;
pub mod iter;
pub mod nodes;
pub mod reader;

pub use compute::run;
pub use reader::{PAGERANK, PageRank};
