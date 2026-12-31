//! # Dataset
//!
//! Benchmark pipeline shared by every dataset. A [Dataset] only says where its files are
//! and how to read its corpus, the rest is the same for all of them.
//! Searching is done by the web crate, this file prepares the index, the queries and writes TREC run files.
//!
//! ## Architecture
//!
//! 1. [**Prepare**:][index::prepare] Download, set up and index, returns the opened index.
//!     * [**Download**:][download::run] [Dataset::files] into [Dataset::dir].
//!     * [**Setup**:][Dataset::setup] Dataset own step, e.g. unzip and convert to TREC files.
//!     * [**Index**:][index] Once, until 'indexed.txt' exists.
//! 2. [**Queries**:][read_queries] Judged queries of one [QuerySet].
//! 3. [**Docids**:][load_docids] Result url → dataset docid.
//! 4. [**Run file**:][crate::quality::write_run] Ranked docids in TREC format for scoring.
//!     * Docids in [EXCLUDED_FILE] of the query are dropped when scoring.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-04
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

pub mod download;
pub mod index;

/*
  Import system libraries
*/
use std::{
    collections::{HashMap, HashSet},
    error::Error,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

/*
  Import external libraries
*/
use flate2::read::GzDecoder;

/*
  Import own libraries
*/
use prieco_core::{colors, get_datetime, icons, url_to_id};

/*
  Constants
*/
/// Optional, docids that never count for a query, 'qid Q0 docid 0' per line in [Dataset::dir].
pub const EXCLUDED_FILE: &str = "excluded.trec";

/*
  Types
*/
/// Error of every dataset step.
pub type BoxError = Box<dyn Error + Send + Sync>;

/// Query set: name, queries file, qrels file. Files are in [Dataset::dir].
///
/// * Name is unique over all datasets, `make benchmark SETS="..."` selects by it.
/// * Queries file: 'qid \t query' per line, may be '.gz'.
/// * Qrels file: 'qid Q0 docid grade' per line, may be '.gz'.
pub type QuerySet = (&'static str, &'static str, &'static str);

/// One corpus document.
pub struct Doc {
    /// Dataset docid, the one qrels name.
    pub id: String,
    /// Url PriEco indexes, unique in the dataset.
    pub url: String,
    pub title: String,
    pub body: String,
}

/// One benchmark dataset.
pub struct Dataset {
    /// Name in logs and '.zip' files.
    pub name: &'static str,
    /// Everything of the dataset, relative to the repo root.
    pub dir: &'static str,
    /// Language of documents and queries.
    pub lang: &'static str,
    /// Urls downloaded into [Dataset::dir].
    pub files: &'static [&'static str],
    /// Query sets searched on the index.
    pub sets: &'static [QuerySet],
    /// Runs after the download, before indexing. Must skip work that is done.
    pub setup: fn(&Dataset) -> Result<(), BoxError>,
    /// Passes every corpus document to the callback.
    pub corpus: fn(&Dataset, &mut dyn FnMut(Doc) -> Result<(), BoxError>) -> Result<(), BoxError>,
}

impl Dataset {
    /// Path of a downloaded or set up file in [Dataset::data_dir].
    pub fn path(&self, file: &str) -> PathBuf {
        Path::new(&self.data_dir()).join(file)
    }

    /// Downloads, files made from them and the index.
    pub fn data_dir(&self) -> String {
        format!("{}/dataset", self.dir)
    }

    /// TREC run files.
    pub fn quality_dir(&self) -> String {
        format!("{}/quality", self.dir)
    }

    /// Work files.
    pub fn latency_dir(&self) -> String {
        format!("{}/latency", self.dir)
    }

    /// Own [PriecoIndex] of the dataset.
    fn index_dir(&self) -> String {
        format!("{}/index", self.data_dir())
    }

    /// Inserter '.zip' files made from the corpus.
    fn import_dir(&self) -> String {
        format!("{}/import", self.data_dir())
    }

    /// Url → docid, one 'url \t docid' per line.
    fn docids_file(&self) -> PathBuf {
        self.path("docids.tsv")
    }

    /// Exists when indexing finished.
    fn indexed_file(&self) -> PathBuf {
        self.path("indexed.txt")
    }
}

/// [Dataset::setup] of datasets that need none.
pub fn no_setup(_: &Dataset) -> Result<(), BoxError> {
    Ok(())
}

/// Loads the url → docid map written by [convert].
///
/// Qrels and run files name documents only by docid, never by url.
/// Keys are [url_to_id] hashes, smaller than millions of url strings.
///
/// # Arguments
///
/// * `dataset` - Prepared dataset.
///
/// # Returns
///
/// Hashmap of url id and docid.
///
/// An empty map when the docids file can't be read, the error is printed.
///
/// # Panics
///
/// Only if system runs out of memory.
pub fn load_docids(dataset: &Dataset) -> HashMap<u64, String> {
    let path = dataset.docids_file();
    let file = match File::open(&path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!(
                "{} {}{}: Failed to open {}: {}{}",
                get_datetime(),
                icons::BENCHMARK,
                colors::RED,
                path.display(),
                e,
                colors::RESET,
            );
            return HashMap::new();
        }
    };

    let mut docids: HashMap<u64, String> = HashMap::new();
    for line in BufReader::with_capacity(1 << 20, file)
        .lines()
        .map_while(Result::ok)
    {
        if let Some((url, docid)) = line.split_once('\t') {
            docids.insert(url_to_id(url), docid.to_string());
        }
    }

    docids
}

/// Reads queries that have judgements.
///
/// Qrels (query relevance judgments) are human ratings, 'qid Q0 docid relevance' per line.
///
/// # Arguments
///
/// * `dataset` - Dataset of the query set.
/// * `queries_file` - 'qid \t query' in [Dataset::dir].
/// * `qrels_file` - Qrels in [Dataset::dir], first column is qid.
///
/// # Returns
///
/// Vector of (qid, query).
///
/// # Errors
///
/// If a file can't be read.
pub fn read_queries(
    dataset: &Dataset,
    queries_file: &str,
    qrels_file: &str,
) -> Result<Vec<(String, String)>, BoxError> {
    // Judged query ids
    let mut judged: HashSet<String> = HashSet::new();
    for line in open_text(&dataset.path(qrels_file))?.lines() {
        if let Some(qid) = line?.split_whitespace().next() {
            judged.insert(qid.to_string());
        }
    }

    // Queries
    let mut queries: Vec<(String, String)> = Vec::with_capacity(judged.len());
    for line in open_text(&dataset.path(queries_file))?.lines() {
        let line = line?;
        if let Some((qid, query)) = line.split_once('\t')
            && judged.contains(qid)
        {
            queries.push((qid.to_string(), query.to_string()));
        }
    }

    Ok(queries)
}

/// Opens a text file for line reading, '.gz' is decompressed.
///
/// # Arguments
///
/// * `path` - File to open.
///
/// # Returns
///
/// Buffered reader of the text.
///
/// # Errors
///
/// If the file can't be opened.
pub fn open_text(path: &Path) -> Result<Box<dyn BufRead>, BoxError> {
    let file = File::open(path)?;
    Ok(if path.extension().is_some_and(|e| e == "gz") {
        Box::new(BufReader::with_capacity(1 << 20, GzDecoder::new(file)))
    } else {
        Box::new(BufReader::with_capacity(1 << 20, file))
    })
}

pub fn read_score_file(path: &Path, mut line_fn: impl FnMut(&[&str])) {
    // Read
    let reader = match open_text(path) {
        Ok(reader) => reader,
        Err(e) => {
            eprintln!(
                "{} {} {}Eval reading file{}: {:?} error: {}",
                get_datetime(),
                icons::BENCHMARK,
                colors::RED,
                colors::RESET,
                path,
                e
            );
            return;
        }
    };

    for line in reader.lines().map_while(Result::ok) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        line_fn(&parts);
    }
}
