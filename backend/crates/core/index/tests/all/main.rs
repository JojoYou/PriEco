//! All prieco_core_index integration tests in ONE binary (linking every tests/*.rs
//! separately took most of the test build time).

mod common;

mod index_and_ingest;
mod pagerank_mmap;
mod text_data;
mod types_and_constants;
