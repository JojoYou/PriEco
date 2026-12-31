//! # Quality
//!
//! TREC run files and their judgements, scored by [metrics].
//!
//! * [msmarco] - MS MARCO Document, TREC DL 2019 and 2020.
//! * [beir] - BEIR, 13 datasets.
//! * [bright] - BRIGHT, 12 reasoning-intensive domains.
//! * [miracl] - MIRACL, 18 languages.
//! * [metrics] - nDCG, MRR and recall.

pub mod beir;
pub mod bright;
pub mod metrics;
pub mod miracl;
pub mod msmarco;

use std::{
    collections::{HashMap, HashSet},
    fs::{File, create_dir_all, metadata, read_dir, rename},
    io::{BufWriter, Result as IO_RESULT, Write},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::SystemTime,
};

use parking_lot::Mutex;
use prieco_core::{colors, file_exists, get_datetime, icons, url_to_id};

use crate::{
    DATASETS,
    dataset::{Dataset, EXCLUDED_FILE, read_score_file},
};

/// Run name in TREC run files.
const RUN_TAG: &str = "prieco";
/// Pipeline stages in the order they run, 'run_<set>.<stage>.trec' files.
pub const STAGES: [&str; 6] = ["tantivy", "ivf", "rrf", "rerank", "hand", "pagerank"];

/// Scored run files: run path → (newest change of run, qrels and excluded file, judged queries).
/// Only new or changed files are read again.
static SCORED: LazyLock<Mutex<HashMap<PathBuf, (SystemTime, Vec<Judged>)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Scores every run file against its qrels.
///
/// Final ranking is 'run_<set>.trec', set name '<set>'.
/// Ranking after a pipeline stage is 'run_<set>.<stage>.trec', set name '<set>.<stage>',
/// right after its final ranking in [STAGES] order.
/// Scores are kept in [SCORED], a file is read again only when it or its qrels changed.
///
/// # Returns
///
/// Vector of (dataset name, set name, judged queries), in [DATASETS] order.
///
/// # Errors
///
/// If a quality directory can't be read.
pub fn run() -> IO_RESULT<Vec<(&'static str, String, Vec<Judged>)>> {
    // Get files
    let mut files: Vec<(&'static str, String, PathBuf, PathBuf, PathBuf)> = Vec::new();
    for dataset in DATASETS {
        let mut dataset_files: Vec<(String, usize, PathBuf, PathBuf)> = Vec::new();
        let dir = dataset.quality_dir();
        if !Path::new(&dir).is_dir() {
            continue;
        }

        for entry in read_dir(&dir)? {
            let path = entry?.path();

            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };

            if !path.is_file() || !name.starts_with("run_") || !name.ends_with(".trec") {
                continue;
            }

            // Set and stage, final ranking is 0
            let label = &name["run_".len()..name.len() - ".trec".len()];
            let (set, order) = match label.split_once('.') {
                None => (label, 0),
                Some((set, stage)) => match STAGES.iter().position(|s| *s == stage) {
                    Some(position) => (set, position + 1),
                    None => continue,
                },
            };

            let Some((_, _, qrels_file)) = dataset.sets.iter().find(|(n, _, _)| *n == set) else {
                continue;
            };
            dataset_files.push((
                set.to_string(),
                order,
                path.clone(),
                dataset.path(qrels_file),
            ));
        }

        // Final ranking, then stages in pipeline order
        dataset_files.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        for (set, order, run_path, qrels_path) in dataset_files {
            let label = if order == 0 {
                set
            } else {
                format!("{}.{}", set, STAGES[order - 1])
            };
            files.push((
                dataset.name,
                label,
                run_path,
                qrels_path,
                dataset.path(EXCLUDED_FILE),
            ));
        }
    }

    // Changed files
    // Newest change of run, qrels and excluded file
    let changed: Vec<SystemTime> = files
        .iter()
        .map(|(_, _, run_path, qrels_path, excluded_path)| {
            [run_path, qrels_path, excluded_path]
                .iter()
                .filter_map(|path| metadata(path).and_then(|m| m.modified()).ok())
                .max()
                .unwrap_or(SystemTime::UNIX_EPOCH)
        })
        .collect();
    let stale: Vec<usize> = {
        let scored = SCORED.lock();
        (0..files.len())
            .filter(|&i| {
                scored
                    .get(&files[i].2)
                    .is_none_or(|(modified, _)| *modified != changed[i])
            })
            .collect()
    };

    // Score changed files
    // In parallel, every thread takes every n-th file
    if !stale.is_empty() {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(stale.len());
        let fresh: Vec<(usize, Vec<Judged>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .map(|thread| {
                    let files = &files;
                    let stale = &stale;
                    scope.spawn(move || {
                        let mut out: Vec<(usize, Vec<Judged>)> = Vec::new();
                        for &i in stale.iter().skip(thread).step_by(threads) {
                            let (_, _, run_path, qrels_path, excluded_path) = &files[i];
                            out.push((i, score(run_path, qrels_path, excluded_path)));
                        }

                        out
                    })
                })
                .collect();

            handles
                .into_iter()
                .flat_map(|handle| handle.join().unwrap_or_default())
                .collect()
        });

        let mut scored = SCORED.lock();
        for (i, judged) in fresh {
            scored.insert(files[i].2.clone(), (changed[i], judged));
        }
    }

    // Results from [SCORED]
    let scored = SCORED.lock();
    let evaluated: Vec<(&'static str, String, Vec<Judged>)> = files
        .into_iter()
        .map(|(dataset_name, set, run_path, _, _)| {
            let judged = scored
                .get(&run_path)
                .map(|(_, judged)| judged.clone())
                .unwrap_or_default();
            (dataset_name, set, judged)
        })
        .collect();

    Ok(evaluated)
}

/// Scores one run file against its qrels.
///
/// Docids equal to the qid and pairs in the excluded file never count.
///
/// # Arguments
///
/// * `run_path` - TREC run file.
/// * `qrels_path` - Qrels of its query set.
/// * `excluded_path` - Optional [EXCLUDED_FILE] of its dataset.
///
/// # Returns
///
/// Judged queries, empty when files can't be read, errors are printed.
///
/// # Panics
///
/// Only if system runs out of memory.
fn score(run_path: &Path, qrels_path: &Path, excluded_path: &Path) -> Vec<Judged> {
    // Qrels
    let mut qrels: HashMap<String, HashMap<String, u8>> = HashMap::new();
    read_score_file(qrels_path, |f| {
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
    if file_exists(excluded_path) {
        read_score_file(excluded_path, |f| {
            if let [qid, _, docid, ..] = f {
                excluded.insert(format!("{} {}", qid, docid));
            }
        });
    }

    // Run
    let mut runs: HashMap<String, Vec<(String, f32)>> = HashMap::new();
    read_score_file(run_path, |f| {
        let [qid, _, docid, _, score, ..] = f else {
            return;
        };

        let Ok(score) = score.parse::<f32>() else {
            return;
        };

        if qid == docid
            || (!excluded.is_empty() && excluded.contains(&format!("{} {}", qid, docid)))
        {
            return;
        }

        runs.entry(qid.to_string())
            .or_default()
            .push((docid.to_string(), score));
    });

    for ranked in runs.values_mut() {
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.cmp(&a.0)));
    }

    judged(&qrels, &runs)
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
            "{} {}{}: Failed to create {}: {}{}",
            get_datetime(),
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
                "{} {}{}: atomic swap:{} {}",
                get_datetime(),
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
                    "{} {}{}: weteln:{} {}",
                    get_datetime(),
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
            "{} {}{}: flush:{} {}",
            get_datetime(),
            icons::BENCHMARK,
            colors::RED,
            colors::RESET,
            e
        );
    };

    // Swap
    if let Err(e) = rename(&tmp_path, &path) {
        eprintln!(
            "{} {}{}: rename:{} {}",
            get_datetime(),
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

#[derive(Clone)]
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
