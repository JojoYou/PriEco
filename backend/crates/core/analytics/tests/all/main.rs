//! All prieco_core_analytics integration tests in ONE binary (linking every tests/*.rs
//! separately took most of the test build time).

mod common;

mod analytics;
mod hll;
mod latency;
