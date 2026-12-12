//! # PriEco Benchmark
//!
//! Measures PriEco search quality on public datasets.
//!
//! * [dataset] - Pipeline shared by every dataset, download and index.
//! * [quality] - MS MARCO and BEIR run files against qrels.
//! * [latency] - Time and work per query.
//! * [runner] - Runs benchmarks through the search pipeline, started by `prieco_rs`.
//! * [constants] - Paths.

pub mod constants;
pub mod dataset;
pub mod latency;
pub mod quality;
pub mod runner;

pub use runner::run;

use dataset::Dataset;
use quality::{beir, msmarco};

/// Every benchmark, `make benchmark` runs them in this order.
pub static DATASETS: &[&Dataset] = &[
    &msmarco::MSMARCO,
    &beir::NFCORPUS,
    &beir::SCIFACT,
    &beir::ARGUANA,
    &beir::SCIDOCS,
    &beir::FIQA,
    &beir::TREC_COVID,
    &beir::TOUCHE,
    &beir::QUORA,
    &beir::NQ,
    &beir::DBPEDIA,
    &beir::HOTPOTQA,
    &beir::FEVER,
    &beir::CLIMATE_FEVER,
];
