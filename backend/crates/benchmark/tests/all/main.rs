//! All stateless / temp-dir prieco_benchmark integration tests in ONE binary.
//! `eval_fs.rs` stays its own binary because it sets the process working directory.

mod dataset;
mod download;
mod eval_metrics;
mod formats;
