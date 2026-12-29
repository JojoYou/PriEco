//! # MIRACL Benchmark
//!
//! MIRACL: Wikipedia passages and questions with human judgements in 18 languages.
//! Measures search in languages other than English, stemming included.
//! The pipeline is [crate::dataset], this file only describes the datasets.
//!
//! ## Architecture
//!
//! 1. [**Datasets**:][FINNISH] One [Dataset] per language, all 18, query set 'miracl_<lang>', dev split.
//!     * Queries 'qid \t query' and qrels 'qid Q0 docid grade' are used as downloaded.
//! 2. [**Corpus**:][corpus] Every downloaded 'docs-<n>.jsonl.gz', one passage per line.
//!     * 'https://d<line>.<lang>.miracl/doc', so the domain cap and homepage boost never apply.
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
//! - [ ] None

/*
  Import system libraries
*/
use std::io::BufRead;

/*
  Import external libraries
*/
use serde_json::Value;

/*
  Import own libraries
*/
use crate::dataset::{BoxError, Dataset, Doc, no_setup, open_text};

macro_rules! corpus_url {
    ($lang:literal, $n:literal) => {
        concat!(
            "https://huggingface.co/datasets/miracl/miracl-corpus/resolve/main/miracl-corpus-v1.0-",
            $lang,
            "/docs-",
            $n,
            ".jsonl.gz"
        )
    };
}

macro_rules! topics_url {
    ($lang:literal) => {
        concat!(
            "https://huggingface.co/datasets/miracl/miracl/resolve/main/miracl-v1.0-",
            $lang,
            "/topics/topics.miracl-v1.0-",
            $lang,
            "-dev.tsv"
        )
    };
}

macro_rules! qrels_url {
    ($lang:literal) => {
        concat!(
            "https://huggingface.co/datasets/miracl/miracl/resolve/main/miracl-v1.0-",
            $lang,
            "/qrels/qrels.miracl-v1.0-",
            $lang,
            "-dev.tsv"
        )
    };
}

macro_rules! miracl {
    ($dataset:ident, $lang:literal, [$($n:literal),*]) => {
        #[doc = concat!("MIRACL ", $lang, ", dev split.")]
        pub static $dataset: Dataset = Dataset {
            name: concat!("miracl_", $lang),
            dir: concat!("runtime/benchmarks/miracl/", $lang),
            lang: $lang,
            files: &[topics_url!($lang), qrels_url!($lang), $(corpus_url!($lang, $n)),*],
            sets: &[(
                concat!("miracl_", $lang),
                concat!("topics.miracl-v1.0-", $lang, "-dev.tsv"),
                concat!("qrels.miracl-v1.0-", $lang, "-dev.tsv"),
            )],
            setup: no_setup,
            corpus,
        };
    };
}

miracl!(ARABIC, "ar", ["0", "1", "2", "3", "4"]);
miracl!(BENGALI, "bn", ["0"]);
miracl!(
    GERMAN,
    "de",
    [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31"
    ]
);
miracl!(
    ENGLISH,
    "en",
    [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31",
        "32", "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46",
        "47", "48", "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59", "60", "61",
        "62", "63", "64", "65"
    ]
);
miracl!(
    SPANISH,
    "es",
    [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        "17", "18", "19", "20"
    ]
);
miracl!(PERSIAN, "fa", ["0", "1", "2", "3", "4"]);
miracl!(FINNISH, "fi", ["0", "1", "2", "3"]);
miracl!(
    FRENCH,
    "fr",
    [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29"
    ]
);
miracl!(HINDI, "hi", ["0", "1"]);
miracl!(INDONESIAN, "id", ["0", "1", "2"]);
miracl!(
    JAPANESE,
    "ja",
    [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13"
    ]
);
miracl!(KOREAN, "ko", ["0", "1", "2"]);
miracl!(
    RUSSIAN,
    "ru",
    [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        "17", "18", "19"
    ]
);
miracl!(SWAHILI, "sw", ["0"]);
miracl!(TELUGU, "te", ["0", "1"]);
miracl!(THAI, "th", ["0", "1"]);
miracl!(YORUBA, "yo", ["0"]);
miracl!(
    CHINESE,
    "zh",
    ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"]
);

/// Reads every downloaded 'docs-<n>.jsonl.gz', one passage per line.
///
/// A line is '{"docid", "title", "text"}', docid is '<article>#<passage>'.
///
/// # Arguments
///
/// * `dataset` - MIRACL dataset, downloaded.
/// * `emit` - Receives every passage.
///
/// # Returns
///
/// `Ok(())` when every corpus file is read.
///
/// # Errors
///
/// * A corpus file is missing or a line isn't JSON.
/// * `emit` failed.
fn corpus(
    dataset: &Dataset,
    emit: &mut dyn FnMut(Doc) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let mut line_no: usize = 0;
    for url in dataset.files {
        let name = url.rsplit('/').next().unwrap_or_default();
        if !name.starts_with("docs-") {
            continue;
        }

        for line in open_text(&dataset.path(name))?.lines() {
            line_no += 1;
            let passage: Value = serde_json::from_str(&line?)?;
            let Some(id) = passage["docid"].as_str() else {
                continue;
            };

            emit(Doc {
                id: id.to_string(),
                url: format!("https://d{}.{}.miracl/doc", line_no, dataset.lang),
                title: passage["title"].as_str().unwrap_or_default().to_string(),
                body: passage["text"].as_str().unwrap_or_default().to_string(),
            })?;
        }
    }

    Ok(())
}
