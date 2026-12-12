//! # MS MARCO Benchmark
//!
//! MS MARCO Document (~3.2M web pages) with TREC DL 2019, 2020 and dev queries.
//! The pipeline is [crate::dataset], this file only describes the dataset.
//!
//! ## Architecture
//!
//! 1. [**Dataset**:][MSMARCO] Files, query sets and [corpus] reader.
//! 2. [**Corpus**:][corpus] 'msmarco-docs.tsv.gz': docid \t url \t title \t body.
//! 3. [**Wrappers**:][prepare] [crate::dataset] functions bound to [MSMARCO].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-11-22
//! * Last Modified: 2026-12-04
//!
//! ## Planned Improvements
//!
//! - [ ] MS MARCO Passage

/*
  Import system libraries
*/
use std::{collections::HashMap, io::BufRead, sync::Arc};

/*
  Import own libraries
*/
use crate::{
    constants::MSMARCO_DIR,
    dataset::{self, BoxError, Dataset, Doc, QuerySet, no_setup, open_text},
};
use prieco_core::{EmbeddingService, PriecoIndex};

/*
  Constants
*/
/// Everything downloaded into [MSMARCO_DIR].
const FILES: &[&str] = &[
    // Corpus: docid \t url \t title \t body
    "https://msmarco.z22.web.core.windows.net/msmarcoranking/msmarco-docs.tsv.gz",
    // Dev: sparse qrels, for MRR@10
    "https://msmarco.z22.web.core.windows.net/msmarcoranking/msmarco-docdev-queries.tsv.gz",
    "https://msmarco.z22.web.core.windows.net/msmarcoranking/msmarco-docdev-qrels.tsv.gz",
    // TREC DL: graded 0-3 qrels, for nDCG@10. Queries are shared by document and passage
    "https://msmarco.z22.web.core.windows.net/msmarcoranking/msmarco-test2019-queries.tsv.gz",
    "https://msmarco.z22.web.core.windows.net/msmarcoranking/msmarco-test2020-queries.tsv.gz",
    "https://trec.nist.gov/data/deep/2019qrels-docs.txt",
    "https://trec.nist.gov/data/deep/2020qrels-docs.txt",
    // Passage: corpus + queries + dev qrels (~1 GB tar.gz)
    "https://msmarco.z22.web.core.windows.net/msmarcoranking/collectionandqueries.tar.gz",
    "https://trec.nist.gov/data/deep/2019qrels-pass.txt",
    "https://trec.nist.gov/data/deep/2020qrels-pass.txt",
];
/// Document corpus: docid, url, title, body.
const CORPUS_FILE: &str = "msmarco-docs.tsv.gz";

/// QUERY SETS: name, queries file, qrels file
pub const QUERY_SETS: &[QuerySet] = &[
    (
        "trec_dl_2019",
        "msmarco-test2019-queries.tsv.gz",
        "2019qrels-docs.txt",
    ),
    (
        "trec_dl_2020",
        "msmarco-test2020-queries.tsv.gz",
        "2020qrels-docs.txt",
    ),
    (
        "msmarco_dev",
        "msmarco-docdev-queries.tsv.gz",
        "msmarco-docdev-qrels.tsv.gz",
    ),
];

/// MS MARCO Document.
pub static MSMARCO: Dataset = Dataset {
    name: "msmarco",
    dir: MSMARCO_DIR,
    lang: "en",
    files: FILES,
    sets: QUERY_SETS,
    setup: no_setup,
    corpus,
};

/// [dataset::index::prepare] of [MSMARCO].
pub async fn prepare(service: &EmbeddingService) -> Option<Arc<PriecoIndex>> {
    dataset::index::prepare(&MSMARCO, service).await
}

/// [dataset::load_docids] of [MSMARCO].
pub fn load_docids() -> HashMap<u64, String> {
    dataset::load_docids(&MSMARCO)
}

/// [dataset::read_queries] of [MSMARCO].
pub fn read_queries(
    queries_file: &str,
    qrels_file: &str,
) -> Result<Vec<(String, String)>, BoxError> {
    dataset::read_queries(&MSMARCO, queries_file, qrels_file)
}

/// [crate::quality::write_run] of [MSMARCO].
pub fn write_run(
    name: &str,
    results: &[(String, Vec<(String, f32)>)],
    docids: &HashMap<u64, String>,
) {
    crate::quality::write_run(&MSMARCO, name, results, docids)
}

/* Helper functions */

/// Reads 'msmarco-docs.tsv.gz', one document per line.
///
/// # Arguments
///
/// * `dataset` - [MSMARCO].
/// * `emit` - Receives every document.
///
/// # Returns
///
/// `Ok(())` when the whole corpus is read.
///
/// # Errors
///
/// * Corpus is missing or not valid gzip.
/// * `emit` failed.
fn corpus(
    dataset: &Dataset,
    emit: &mut dyn FnMut(Doc) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    for line in open_text(&dataset.path(CORPUS_FILE))?.lines() {
        let line = line?;

        let parts: Vec<&str> = line.splitn(4, '\t').collect();
        if parts.len() != 4 {
            continue;
        }

        emit(Doc {
            id: parts[0].to_string(),
            url: parts[1].to_string(),
            title: parts[2].to_string(),
            body: parts[3].to_string(),
        })?;
    }

    Ok(())
}
