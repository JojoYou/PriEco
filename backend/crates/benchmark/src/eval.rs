use std::{
    collections::HashMap,
    fs::read_dir,
    io::{BufRead, Result as IO_RESULT},
    path::{Path, PathBuf},
};

use prieco_core::{colors, icons};

use crate::{DATASETS, dataset::open_text};

pub fn run() -> IO_RESULT<Vec<(String, Vec<Judged>)>> {
    // Get files
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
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
                files.push((path.clone(), dataset.path(qrels_file)));
            }
        }
    }

    // Read files
    let mut evaluated: Vec<(String, Vec<Judged>)> = Vec::with_capacity(files.len());
    for (run_path, qrels_path) in files {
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

        let name = run_path
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        evaluated.push((name, judged(&qrels, &runs)));
    }

    Ok(evaluated)
}

/* Helper functions */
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
