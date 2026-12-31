//! # Work
//!
//! 'work_<set>.tsv': counted work and stage times per query, compared to a baseline.

use std::{
    collections::HashMap,
    fs::{create_dir_all, read_dir, read_to_string, write},
};

use crate::{DATASETS, dataset::read_score_file};
use prieco_core::{
    colors, get_datetime, icons,
    work::{WORK_KINDS, Work},
};

/// Every column of each 'work_<set>.tsv': (set, (column, values per query, sorted)).
pub fn work() -> Vec<(String, Vec<(String, Vec<f64>)>)> {
    let mut out: Vec<(String, Vec<(String, Vec<f64>)>)> = Vec::new();
    for dataset in DATASETS {
        let Ok(entries) = read_dir(dataset.latency_dir()) else {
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

/// Writes 'work_<set>.tsv' and prints work per query, compared to 'work_<set>.baseline.tsv' if it exists.
///
/// Comparison is the sum over queries in both files, current / baseline, under 1 is less work.
///
/// # Arguments
///
/// * `dir` - Folder of the work files, created when missing.
/// * `name` - Query set.
/// * `works` - (qid, work in [Work::ALL] order).
///
/// # Returns
///
/// None. Errors and results are printed.
pub fn write_work(dir: &str, name: &str, works: &[(String, [u64; WORK_KINDS])]) {
    if let Err(e) = create_dir_all(dir) {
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
    let path = format!("{}/work_{}.tsv", dir, name);
    let keys: Vec<&str> = Work::ALL.iter().map(|work| work.key()).collect();
    let mut text = format!("qid\t{}\n", keys.join("\t"));
    for (qid, values) in works {
        let cols: Vec<String> = values.iter().map(u64::to_string).collect();
        text.push_str(&format!("{}\t{}\n", qid, cols.join("\t")));
    }
    if let Err(e) = write(&path, text) {
        eprintln!(
            "{} {}{}: Failed to write {}: {}{}",
            get_datetime(),
            icons::BENCHMARK,
            colors::RED,
            path,
            e,
            colors::RESET,
        );
    }

    let baseline_path = format!("{}/work_{}.baseline.tsv", dir, name);
    let baseline = read_to_string(&baseline_path)
        .map(|text| parse_work(&text))
        .unwrap_or_default();

    println!(
        "{}: {} work per query, {} queries",
        icons::BENCHMARK,
        name,
        works.len()
    );
    for (i, work) in Work::ALL.iter().enumerate() {
        let mean = works.iter().map(|(_, values)| values[i]).sum::<u64>() as f64
            / works.len().max(1) as f64;

        let mut current_sum = 0u64;
        let mut baseline_sum = 0u64;
        let mut paired = 0usize;
        for (qid, values) in works {
            if let Some(base) = baseline.get(qid).and_then(|row| row.get(work.key())) {
                current_sum += values[i];
                baseline_sum += base;
                paired += 1;
            }
        }
        let compared = match (paired, baseline_sum) {
            (0, _) => String::new(),
            (_, 0) if current_sum == 0 => "same as baseline".to_string(),
            (_, 0) => "baseline had none".to_string(),
            _ => format!("{:.2}× baseline", current_sum as f64 / baseline_sum as f64),
        };

        println!("    {:<14} {:>16.0}  {}", work.key(), mean, compared);
    }
}

/// Reads a 'work_<set>.tsv' file.
///
/// # Arguments
///
/// * `text` - File content, first line is the header.
///
/// # Returns
///
/// qid → column name → value.
pub fn parse_work(text: &str) -> HashMap<String, HashMap<String, u64>> {
    let mut lines = text.lines();
    let Some(header) = lines.next() else {
        return HashMap::new();
    };
    let keys: Vec<&str> = header.split('\t').skip(1).collect();

    lines
        .filter_map(|line| {
            let mut cols = line.split('\t');
            let qid = cols.next()?.to_string();
            let row: HashMap<String, u64> = keys
                .iter()
                .zip(cols)
                .filter_map(|(key, value)| Some((key.to_string(), value.parse().ok()?)))
                .collect();
            Some((qid, row))
        })
        .collect()
}
