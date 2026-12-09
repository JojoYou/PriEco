//! # PriEco Benchmark
//!
//! Measures PriEco search quality on public datasets.
//!
//! * [dataset] - Pipeline shared by every dataset.
//! * [msmarco] - MS MARCO Document, TREC DL 2019 and 2020.
//! * [beir] - BEIR, 13 datasets.
//! * [eval] - Run files against qrels.
//! * [download] - Dataset download.
//! * [runner] - Runs benchmarks through the search pipeline, started by `prieco_rs`.
//! * [constants] - Paths.

pub mod beir;
pub mod constants;
pub mod dataset;
pub mod download;
pub mod eval;
pub mod msmarco;
pub mod runner;

pub use runner::run;

use dataset::Dataset;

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
