//! # BRIGHT Benchmark
//!
//! BRIGHT: reasoning-intensive retrieval, 12 domains with long questions an LLM would ask.
//! StackExchange posts, coding, math and theorems, BM25 scores badly on it.
//! The pipeline is [crate::dataset], this file only describes the datasets.
//!
//! ## Architecture
//!
//! 1. [**Datasets**:][BIOLOGY] One [Dataset] per BRIGHT domain, query set 'bright_<domain>'.
//! 2. [**Setup**:][setup] Converts 'examples.parquet' to TREC files.
//!     * 'query' → 'queries.tsv'.
//!     * 'gold_ids' → 'qrels.trec', grade 1.
//!     * 'excluded_ids' → [EXCLUDED_FILE], dropped from runs when scoring.
//! 3. [**Corpus**:][corpus] 'documents.parquet', every document gets its own url and domain.
//!     * 'https://d<row>.<domain>.bright/doc', so the domain cap and homepage boost never apply.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-29
//! * Last Modified: 2026-12-29
//!
//! ## Planned Improvements
//!
//! - [ ] Long documents split, 'gold_ids_long'

/*
  Import system libraries
*/
use std::{
    fs::{File, rename, write},
    path::Path,
};

/*
  Import external libraries
*/
use parquet::{
    file::reader::SerializedFileReader,
    record::{Field, Row},
};

/*
  Import own libraries
*/
use crate::dataset::{BoxError, Dataset, Doc, EXCLUDED_FILE};
use prieco_core::file_exists;

/*
  Constants
*/
/// Judged queries, 'qid \t query'.
const QUERIES_FILE: &str = "queries.tsv";
/// Gold documents, 'qid 0 docid 1'.
const QRELS_FILE: &str = "qrels.trec";
/// Queries with gold and excluded ids, downloaded.
const EXAMPLES_FILE: &str = "examples.parquet";
/// Corpus, downloaded.
const DOCUMENTS_FILE: &str = "documents.parquet";

macro_rules! bright {
    ($dataset:ident, $name:literal) => {
        #[doc = concat!("BRIGHT ", $name, ".")]
        pub static $dataset: Dataset = Dataset {
            name: concat!("bright_", $name),
            dir: concat!("runtime/benchmarks/bright/", $name),
            lang: "en",
            files: &[
                concat!(
                    "https://huggingface.co/datasets/xlangai/BRIGHT/resolve/main/examples/",
                    $name,
                    "-00000-of-00001.parquet#examples.parquet"
                ),
                concat!(
                    "https://huggingface.co/datasets/xlangai/BRIGHT/resolve/main/documents/",
                    $name,
                    "-00000-of-00001.parquet#documents.parquet"
                ),
            ],
            sets: &[(concat!("bright_", $name), QUERIES_FILE, QRELS_FILE)],
            setup,
            corpus,
        };
    };
}

bright!(BIOLOGY, "biology");
bright!(EARTH_SCIENCE, "earth_science");
bright!(ECONOMICS, "economics");
bright!(PSYCHOLOGY, "psychology");
bright!(ROBOTICS, "robotics");
bright!(STACKOVERFLOW, "stackoverflow");
bright!(SUSTAINABLE_LIVING, "sustainable_living");
bright!(LEETCODE, "leetcode");
bright!(PONY, "pony");
bright!(AOPS, "aops");
bright!(THEOREMQA_QUESTIONS, "theoremqa_questions");
bright!(THEOREMQA_THEOREMS, "theoremqa_theorems");

/// Writes queries, gold ids and excluded ids as TREC files.
///
/// Does nothing when [QUERIES_FILE], [QRELS_FILE] and [EXCLUDED_FILE] exist.
/// Whitespace in ids becomes '_', TREC files split on it.
///
/// # Arguments
///
/// * `dataset` - BRIGHT dataset, downloaded.
///
/// # Returns
///
/// `Ok(())` when all three files exist.
///
/// # Errors
///
/// * [EXAMPLES_FILE] can't be read.
/// * A file can't be written.
fn setup(dataset: &Dataset) -> Result<(), BoxError> {
    let queries_path = dataset.path(QUERIES_FILE);
    let qrels_path = dataset.path(QRELS_FILE);
    let excluded_path = dataset.path(EXCLUDED_FILE);
    if file_exists(&queries_path) && file_exists(&qrels_path) && file_exists(&excluded_path) {
        return Ok(());
    }

    let mut queries = String::new();
    let mut qrels = String::new();
    let mut excluded = String::new();
    rows(&dataset.path(EXAMPLES_FILE), &mut |row| {
        let Some(qid) = column(row, "id").pop() else {
            return Ok(());
        };
        let qid = qid.replace(char::is_whitespace, "_");

        // Query
        let query = column(row, "query").concat();
        queries.push_str(&format!(
            "{}\t{}\n",
            qid,
            query.replace(['\t', '\n', '\r'], " ")
        ));

        // Gold
        for docid in column(row, "gold_ids") {
            qrels.push_str(&format!(
                "{} 0 {} 1\n",
                qid,
                docid.replace(char::is_whitespace, "_")
            ));
        }

        // Excluded
        // 'N/A' means none
        for docid in column(row, "excluded_ids") {
            if docid == "N/A" {
                continue;
            }
            excluded.push_str(&format!(
                "{} 0 {} 0\n",
                qid,
                docid.replace(char::is_whitespace, "_")
            ));
        }

        Ok(())
    })?;

    // Atomic swap
    let queries_tmp = dataset.path(&format!("{}.tmp", QUERIES_FILE));
    let qrels_tmp = dataset.path(&format!("{}.tmp", QRELS_FILE));
    let excluded_tmp = dataset.path(&format!("{}.tmp", EXCLUDED_FILE));
    write(&queries_tmp, queries)?;
    write(&qrels_tmp, qrels)?;
    write(&excluded_tmp, excluded)?;
    rename(queries_tmp, queries_path)?;
    rename(qrels_tmp, qrels_path)?;
    rename(excluded_tmp, excluded_path)?;

    Ok(())
}

/// Reads [DOCUMENTS_FILE], one document per row.
///
/// Documents have no title, all text is the body.
///
/// # Arguments
///
/// * `dataset` - BRIGHT dataset, downloaded.
/// * `emit` - Receives every document.
///
/// # Returns
///
/// `Ok(())` when the whole corpus is read.
///
/// # Errors
///
/// * Corpus is missing or isn't parquet.
/// * `emit` failed.
fn corpus(
    dataset: &Dataset,
    emit: &mut dyn FnMut(Doc) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let name = dataset.dir.rsplit('/').next().unwrap_or_default();
    let mut row_no: usize = 0;
    rows(&dataset.path(DOCUMENTS_FILE), &mut |row| {
        row_no += 1;
        let Some(id) = column(row, "id").pop() else {
            return Ok(());
        };

        emit(Doc {
            id: id.replace(char::is_whitespace, "_"),
            url: format!("https://d{}.{}.bright/doc", row_no, name),
            title: String::new(),
            body: column(row, "content").concat(),
        })
    })
}

/* Helper functions */

/// Passes every row of a parquet file to the callback.
///
/// # Arguments
///
/// * `path` - Parquet file.
/// * `row_fn` - Receives every row.
///
/// # Returns
///
/// `Ok(())` when every row is read.
///
/// # Errors
///
/// * File is missing or isn't parquet.
/// * `row_fn` failed.
fn rows(
    path: &Path,
    row_fn: &mut dyn FnMut(&Row) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    for row in SerializedFileReader::try_from(File::open(path)?)? {
        row_fn(&row?)?;
    }

    Ok(())
}

/// Values of one column as text, a list column gives one value per element.
///
/// # Arguments
///
/// * `row` - Parquet row.
/// * `name` - Column name.
///
/// # Returns
///
/// Vector of values, empty when the column is missing or null.
///
/// # Panics
///
/// Only if system runs out of memory.
fn column(row: &Row, name: &str) -> Vec<String> {
    let Some((_, field)) = row.get_column_iter().find(|(n, _)| *n == name) else {
        return Vec::new();
    };

    let fields: &[Field] = match field {
        Field::ListInternal(list) => list.elements(),
        single => std::slice::from_ref(single),
    };

    fields
        .iter()
        .filter_map(|f| match f {
            Field::Null => None,
            Field::Str(text) => Some(text.clone()),
            other => Some(other.to_string()),
        })
        .collect()
}
