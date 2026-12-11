use std::{
    collections::HashMap,
    fs::read_dir,
    io::{BufRead, Result as IO_RESULT},
    path::{Path, PathBuf},
};

use prieco_core::{colors, icons};

use crate::{DATASETS, dataset::open_text};

pub fn run() -> IO_RESULT<Vec<(&'static str, String, Vec<Judged>)>> {
    // Get files
    let mut files: Vec<(&'static str, String, PathBuf, PathBuf)> = Vec::new();
    for dataset in DATASETS {
        if !Path::new(dataset.dir).is_dir() {
            continue;
        }

        for entry in read_dir(dataset.dir)? {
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
                ));
            }
        }
    }

    // Read files
    let mut evaluated: Vec<(&'static str, String, Vec<Judged>)> = Vec::with_capacity(files.len());
    for (dataset_name, set, run_path, qrels_path) in files {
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

        let mut runs: HashMap<String, Vec<(String, f32)>> = HashMap::new();
        read_score_file(&run_path, |f| {
            let [qid, _, docid, _, score, ..] = f else {
                return;
            };

            let Ok(score) = score.parse::<f32>() else {
                return;
            };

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

/// Mean nDCG@k over queries, linear gain like 'trec_eval'.
pub fn ndcg(judged: &[Judged], k: usize) -> f64 {
    let dcg = |grades: &mut dyn Iterator<Item = u8>| -> f64 {
        grades
            .take(k)
            .enumerate()
            .map(|(i, g)| g as f64 / (i as f64 + 2.0).log2())
            .sum()
    };
    mean(judged, |j| {
        let ideal = dcg(&mut j.ideal.iter().copied());
        if ideal == 0.0 {
            return 0.0;
        }
        dcg(&mut j.ranked.iter().map(|g| g.unwrap_or(0))) / ideal
    })
}

/// Mean reciprocal rank of the first relevant result in the top k.
pub fn mrr(judged: &[Judged], k: usize) -> f64 {
    mean(judged, |j| {
        j.ranked
            .iter()
            .take(k)
            .position(|g| g.is_some_and(|g| g >= 1))
            .map_or(0.0, |i| 1.0 / (i as f64 + 1.0))
    })
}

/// Mean share of relevant documents found in the top k.
pub fn recall(judged: &[Judged], k: usize) -> f64 {
    mean(judged, |j| {
        let found = j
            .ranked
            .iter()
            .take(k)
            .filter(|g| g.is_some_and(|g| g >= 1))
            .count();
        found as f64 / j.relevant as f64
    })
}

/// Stage columns of 'work_<set>.tsv' with their names, end to end first.
pub const STAGES: [(&str, &str); 6] = [
    ("total_ns", "End to end"),
    ("dir_ns", "Direct lookup"),
    ("fts_ns", "Full text"),
    ("ivf_ns", "Vector"),
    ("fetch_ns", "Fetch"),
    ("rerank_ns", "Rerank"),
];

/// Every column of each 'work_<set>.tsv': (set, (column, values per query, sorted)).
pub fn work() -> Vec<(String, Vec<(String, Vec<f64>)>)> {
    let mut out: Vec<(String, Vec<(String, Vec<f64>)>)> = Vec::new();
    for dataset in DATASETS {
        let Ok(entries) = read_dir(dataset.dir) else {
            continue;
        };
        for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
            let Some(set) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix("work_"))
                .and_then(|n| n.strip_suffix(".tsv"))
                .filter(|n| !n.contains('.'))
                .map(String::from)
            else {
                continue;
            };
            let mut columns: Vec<(String, Vec<f64>)> = Vec::new();
            read_score_file(&path, |f| {
                if f.first() == Some(&"qid") {
                    columns = f[1..].iter().map(|c| (c.to_string(), Vec::new())).collect();
                    return;
                }
                for ((_, values), value) in columns.iter_mut().zip(&f[1..]) {
                    if let Ok(value) = value.parse::<f64>() {
                        values.push(value);
                    }
                }
            });
            for (_, values) in &mut columns {
                values.sort_by(f64::total_cmp);
            }
            out.push((set, columns));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Mean of values, 0 when empty.
pub fn average(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f64>() / values.len() as f64
}

/// Nearest-rank percentile of sorted values, 0 when empty.
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

/* Helper functions */
fn mean(judged: &[Judged], score: impl Fn(&Judged) -> f64) -> f64 {
    if judged.is_empty() {
        return 0.0;
    }
    judged.iter().map(score).sum::<f64>() / judged.len() as f64
}

pub struct Judged {
    pub ranked: Vec<Option<u8>>,
    pub ideal: Vec<u8>,
    pub relevant: usize,
}

fn read_score_file(path: &Path, mut line_fn: impl FnMut(&[&str])) {
    // Read
    let reader = match open_text(path) {
        Ok(reader) => reader,
        Err(e) => {
            eprintln!(
                "{} {}Eval reading file{}: {:?} error: {}",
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
