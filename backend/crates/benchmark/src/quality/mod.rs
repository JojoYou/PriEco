//! # Quality
//!
//! TREC run files and their judgements, scored by [metrics].
//!
//! * [msmarco] - MS MARCO Document, TREC DL 2019 and 2020.
//! * [beir] - BEIR, 13 datasets.
//! * [bright] - BRIGHT, 12 reasoning-intensive domains.
//! * [metrics] - nDCG, MRR and recall.

pub mod beir;
pub mod bright;
pub mod metrics;
pub mod msmarco;

use std::{
    collections::{HashMap, HashSet},
    fs::{File, create_dir_all, read_dir, rename},
    io::{BufWriter, Result as IO_RESULT, Write},
    path::{Path, PathBuf},
};

use prieco_core::{colors, file_exists, icons, url_to_id};

use crate::{
    DATASETS,
    dataset::{Dataset, EXCLUDED_FILE, read_score_file},
};

/// Run name in TREC run files.
const RUN_TAG: &str = "prieco";

pub fn run() -> IO_RESULT<Vec<(&'static str, String, Vec<Judged>)>> {
    // Get files
    let mut files: Vec<(&'static str, String, PathBuf, PathBuf, PathBuf)> = Vec::new();
    for dataset in DATASETS {
        let dir = dataset.quality_dir();
        if !Path::new(&dir).is_dir() {
            continue;
        }

        for entry in read_dir(&dir)? {
            let path = entry?.path();

            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };

            if path.is_file()
                && name.starts_with("run_")
                && name.ends_with(".trec")
                && name.matches('.').count() == 1
            {
                let set = &name["run_".len()..name.len() - ".trec".len()];
                let Some((_, _, qrels_file)) = dataset.sets.iter().find(|(n, _, _)| *n == set)
                else {
                    continue;
                };
                files.push((
                    dataset.name,
                    set.to_string(),
                    path.clone(),
                    dataset.path(qrels_file),
                    dataset.path(EXCLUDED_FILE),
                ));
            }
        }
    }

    // Read files
    let mut evaluated: Vec<(&'static str, String, Vec<Judged>)> = Vec::with_capacity(files.len());
    for (dataset_name, set, run_path, qrels_path, excluded_path) in files {
        let mut qrels: HashMap<String, HashMap<String, u8>> = HashMap::new();
        read_score_file(&qrels_path, |f| {
            let [qid, _, docid, grade, ..] = f else {
                return;
            };

            let Ok(grade) = grade.parse::<u8>() else {
                return;
            };

            qrels
                .entry(qid.to_string())
                .or_default()
                .insert(docid.to_string(), grade);
        });

        // Excluded docids, 'qid docid'
        let mut excluded: HashSet<String> = HashSet::new();
        if file_exists(&excluded_path) {
            read_score_file(&excluded_path, |f| {
                if let [qid, _, docid, ..] = f {
                    excluded.insert(format!("{} {}", qid, docid));
                }
            });
        }

        let mut runs: HashMap<String, Vec<(String, f32)>> = HashMap::new();
        read_score_file(&run_path, |f| {
            let [qid, _, docid, _, score, ..] = f else {
                return;
            };

            let Ok(score) = score.parse::<f32>() else {
                return;
            };

            if qid == docid || excluded.contains(&format!("{} {}", qid, docid)) {
                return;
            }

            runs.entry(qid.to_string())
                .or_default()
                .push((docid.to_string(), score));
        });

        for ranked in runs.values_mut() {
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.cmp(&a.0)));
        }

        evaluated.push((dataset_name, set, judged(&qrels, &runs)));
    }

    Ok(evaluated)
}

/// Writes ranked results as a TREC run file.
///
/// A run file is the standard results format of TREC: the ranking of a system per query.
/// Tools like 'trec_eval' compare it against qrels to compute nDCG@10 or MRR@10.
///
/// One line per result: 'qid Q0 docid rank score prieco'.
/// Results without a docid are skipped, a docid only counts once per query.
///
/// # Arguments
///
/// * `dataset` - Dataset the results are from.
/// * `name` - Query set name, the file is 'run_<name>.trec' in [Dataset::quality_dir].
/// * `results` - (qid, ranked (url, score)) per query.
/// * `docids` - Map from [load_docids].
///
/// # Returns
///
/// None. Errors are printed.
///
/// # Panics
///
/// Only if system runs out of memory.
pub fn write_run(
    dataset: &Dataset,
    name: &str,
    results: &[(String, Vec<(String, f32)>)],
    docids: &HashMap<u64, String>,
) {
    let dir = dataset.quality_dir();
    if let Err(e) = create_dir_all(&dir) {
        eprintln!(
            "{}{}: Failed to create {}: {}{}",
            icons::BENCHMARK,
            colors::RED,
            dir,
            e,
            colors::RESET,
        );
        return;
    }
    let path = format!("{}/run_{}.trec", dir, name);

    // Atomic swap
    let tmp_path = format!("{}.tmp", path);
    let mut out = BufWriter::new(match File::create(&tmp_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!(
                "{}{}: atomic swap:{} {}",
                icons::BENCHMARK,
                colors::RED,
                colors::RESET,
                e
            );
            return;
        }
    });

    // Write to file
    for (qid, ranked) in results {
        let mut seen: HashSet<&str> = HashSet::with_capacity(ranked.len());
        let mut rank: usize = 0;

        for (url, score) in ranked {
            let Some(docid) = docids.get(&url_to_id(url)) else {
                continue;
            };
            if !seen.insert(docid.as_str()) {
                continue;
            }

            rank += 1;
            if let Err(e) = writeln!(out, "{} Q0 {} {} {} {}", qid, docid, rank, score, RUN_TAG) {
                eprintln!(
                    "{}{}: weteln:{} {}",
                    icons::BENCHMARK,
                    colors::RED,
                    colors::RESET,
                    e
                );
            };
        }
    }
    if let Err(e) = out.flush() {
        eprintln!(
            "{}{}: flush:{} {}",
            icons::BENCHMARK,
            colors::RED,
            colors::RESET,
            e
        );
    };

    // Swap
    if let Err(e) = rename(&tmp_path, &path) {
        eprintln!(
            "{}{}: rename:{} {}",
            icons::BENCHMARK,
            colors::RED,
            colors::RESET,
            e
        );
    };

    println!(
        "{}{}: Wrote {}!{}",
        icons::BENCHMARK,
        colors::GREEN,
        path,
        colors::RESET,
    );
}

pub struct Judged {
    pub ranked: Vec<Option<u8>>,
    pub ideal: Vec<u8>,
    pub relevant: usize,
}

fn judged(
    qrels: &HashMap<String, HashMap<String, u8>>,
    runs: &HashMap<String, Vec<(String, f32)>>,
) -> Vec<Judged> {
    let mut out: Vec<Judged> = Vec::with_capacity(qrels.len());
    for (qid, grades) in qrels {
        let relevant = grades.values().filter(|&&g| g >= 1).count();
        if relevant == 0 {
            continue;
        }

        let ranked: Vec<Option<u8>> = runs
            .get(qid)
            .map(|r| {
                r.iter()
                    .map(|(docid, _)| grades.get(docid).copied())
                    .collect()
            })
            .unwrap_or_default();

        let mut ideal: Vec<u8> = grades.values().copied().collect();
        ideal.sort_unstable_by(|a, b| b.cmp(a));

        out.push(Judged {
            ranked,
            ideal,
            relevant,
        });
    }
    out
}
