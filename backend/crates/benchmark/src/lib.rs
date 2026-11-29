//! # PriEco Benchmark
//!
//! Measures PriEco search quality on public datasets.
//!
//! * [msmarco] - MS MARCO Document, TREC DL 2019 and 2020.
//! * [download] - Dataset download.
//! * [constants] - Paths.

pub mod constants;
pub mod download;
pub mod eval;
pub mod msmarco;
