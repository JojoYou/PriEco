//! # BEIR Benchmark
//!
//! BEIR: 13 public retrieval datasets in one format, from 3.6k to 5.4M documents.
//! The pipeline is [crate::dataset], this file only describes the datasets.
//!
//! ## Architecture
//!
//! 1. [**Datasets**:][SCIFACT] One [Dataset] per BEIR dataset, query set 'beir_<name>'.
//! 2. [**Setup**:][setup] Unzips '<name>.zip' and converts its test split to TREC files.
//!     * 'queries.jsonl' → 'queries.tsv'.
//!     * 'qrels/test.tsv' → 'qrels.trec'.
//! 3. [**Corpus**:][corpus] 'corpus.jsonl', every document gets its own url and domain.
//!     * 'https://d<line>.<name>.beir/doc', so the domain cap and homepage boost never apply.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-04
//! * Last Modified: 2026-12-04
//!
//! ## Planned Improvements
//!
//! - [ ] CQADupStack, it has 12 sub-corpora

/*
  Import system libraries
*/
use std::{
    fs::{File, rename, write},
    io::BufRead,
    path::PathBuf,
};

/*
  Import external libraries
*/
use serde_json::Value;
use zip::ZipArchive;

/*
  Import own libraries
*/
use crate::dataset::{BoxError, Dataset, Doc, open_text};
use prieco_core::file_exists;

/*
  Constants
*/
/// Judged queries of the test split, 'qid \t query'.
const QUERIES_FILE: &str = "queries.tsv";
/// Qrels of the test split, 'qid 0 docid grade'.
const QRELS_FILE: &str = "qrels.trec";

macro_rules! beir {
    ($dataset:ident, $name:literal) => {
        #[doc = concat!("BEIR ", $name, ".")]
        pub static $dataset: Dataset = Dataset {
            name: concat!("beir_", $name),
            dir: concat!("runtime/benchmarks/beir/", $name),
            lang: "en",
            files: &[concat!(
                "https://public.ukp.informatik.tu-darmstadt.de/thakur/BEIR/datasets/",
                $name,
                ".zip"
            )],
            sets: &[(concat!("beir_", $name), QUERIES_FILE, QRELS_FILE)],
            setup,
            corpus,
        };
    };
}

beir!(NFCORPUS, "nfcorpus");
beir!(SCIFACT, "scifact");
beir!(ARGUANA, "arguana");
beir!(SCIDOCS, "scidocs");
beir!(FIQA, "fiqa");
beir!(TREC_COVID, "trec-covid");
beir!(TOUCHE, "webis-touche2020");
beir!(QUORA, "quora");
beir!(NQ, "nq");
beir!(DBPEDIA, "dbpedia-entity");
beir!(HOTPOTQA, "hotpotqa");
beir!(FEVER, "fever");
beir!(CLIMATE_FEVER, "climate-fever");

/* Helper functions */

/// BEIR name of a dataset, e.g. 'scifact'. Also the folder inside its '.zip'.
fn beir_name(dataset: &Dataset) -> &str {
    dataset.dir.rsplit('/').next().unwrap_or_default()
}

/// Folder the '.zip' is extracted to.
fn source_dir(dataset: &Dataset) -> PathBuf {
    dataset.path(beir_name(dataset))
}

/// Unzips the dataset and writes the test split as TREC files.
///
/// Does nothing when [QUERIES_FILE] and [QRELS_FILE] exist.
///
/// # Arguments
///
/// * `dataset` - BEIR dataset, downloaded.
///
/// # Returns
///
/// `Ok(())` when [QUERIES_FILE] and [QRELS_FILE] exist.
///
/// # Errors
///
/// * '.zip' can't be read or extracted.
/// * A file can't be read or written.
fn setup(dataset: &Dataset) -> Result<(), BoxError> {
    let queries_path = dataset.path(QUERIES_FILE);
    let qrels_path = dataset.path(QRELS_FILE);
    if file_exists(&queries_path) && file_exists(&qrels_path) {
        return Ok(());
    }

    // Unzip
    let source = source_dir(dataset);
    if !source.join("corpus.jsonl").exists() {
        let zip_path = dataset.path(&format!("{}.zip", beir_name(dataset)));
        ZipArchive::new(File::open(zip_path)?)?.extract(dataset.data_dir())?;
    }

    // Qrels
    let mut qrels = String::new();
    for line in open_text(&source.join("qrels").join("test.tsv"))?
        .lines()
        .skip(1)
    {
        let line = line?;
        let mut cols = line.split('\t');
        if let (Some(qid), Some(docid), Some(grade)) = (cols.next(), cols.next(), cols.next()) {
            qrels.push_str(&format!("{} 0 {} {}\n", qid, docid, grade.trim()));
        }
    }

    // Queries
    let mut queries = String::new();
    for line in open_text(&source.join("queries.jsonl"))?.lines() {
        let query: Value = serde_json::from_str(&line?)?;
        if let (Some(qid), Some(text)) = (json_id(&query), query["text"].as_str()) {
            queries.push_str(&format!(
                "{}\t{}\n",
                qid,
                text.replace(['\t', '\n', '\r'], " ")
            ));
        }
    }

    // Atomic swap
    let qrels_tmp = dataset.path(&format!("{}.tmp", QRELS_FILE));
    let queries_tmp = dataset.path(&format!("{}.tmp", QUERIES_FILE));
    write(&qrels_tmp, qrels)?;
    write(&queries_tmp, queries)?;
    rename(qrels_tmp, qrels_path)?;
    rename(queries_tmp, queries_path)?;

    Ok(())
}

/// Reads 'corpus.jsonl', one document per line.
///
/// # Arguments
///
/// * `dataset` - BEIR dataset, set up.
/// * `emit` - Receives every document.
///
/// # Returns
///
/// `Ok(())` when the whole corpus is read.
///
/// # Errors
///
/// * Corpus is missing or a line isn't JSON.
/// * `emit` failed.
fn corpus(
    dataset: &Dataset,
    emit: &mut dyn FnMut(Doc) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let name = beir_name(dataset);
    for (line_no, line) in open_text(&source_dir(dataset).join("corpus.jsonl"))?
        .lines()
        .enumerate()
    {
        let doc: Value = serde_json::from_str(&line?)?;
        let Some(id) = json_id(&doc) else {
            continue;
        };

        emit(Doc {
            id,
            url: format!("https://d{}.{}.beir/doc", line_no, name),
            title: doc["title"].as_str().unwrap_or_default().to_string(),
            body: doc["text"].as_str().unwrap_or_default().to_string(),
        })?;
    }

    Ok(())
}

/// '_id' of a BEIR line, a string or a number.
fn json_id(value: &Value) -> Option<String> {
    match &value["_id"] {
        Value::String(id) => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}
