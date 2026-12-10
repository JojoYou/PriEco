//! # Benchmark
//!
//! Runs the offline benchmarks of this crate through the normal search pipeline.
//! Started by `make benchmark`, which sends SIGUSR1 to the running PriEco.
//!
//! ## Architecture
//!
//! 1. [**Prepare**:][msmarco::prepare] Download MS MARCO, build its own index once.
//! 2. [**Search**:][search_db::run_json] Every judged query of each query set on that index.
//!     * Only sets listed in [SETS_FILE], read on every run, all when it's empty.
//!     * No cache, peers or discovery, the official index is never touched.
//!     * Ranking after every pipeline stage is recorded too.
//! 3. [**Run file**:][msmarco::write_run] TREC run file per query set for scoring.
//!     * 'run_<set>.trec' is the final ranking, 'run_<set>.<stage>.trec' one per stage.
//! 4. [**Work**:][write_work] Counted work per query, compared to a baseline.
//!     * 'work_<set>.tsv', copy it to 'work_<set>.baseline.tsv' to compare later runs.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-11-23
//! * Last Modified: 2026-11-27
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import system libraries
*/
use std::{
    collections::HashMap,
    fs::{read_to_string, write},
    time::Instant,
};

/*
  Import own libraries
*/
use crate::{constants::MSMARCO_DIR, msmarco};
use prieco_core::search::search_db::{self, StageTrace};
use prieco_core::{
    EmbeddingService, colors, icons,
    work::{self, WORK_KINDS, Work},
};

/*
  Constants
*/
/// Language of benchmark queries.
const LANG: &str = "en";
/// No location.
const LOC: &str = "";
/// Query sets to run, one name per line, written by `make benchmark SETS="..."`.
/// Empty or missing runs all [msmarco::QUERY_SETS].
const SETS_FILE: &str = "runtime/benchmarks/sets.txt";

/// Runs every benchmark once.
///
/// # Arguments
///
/// * `embedding_service` - Query embedder, same as for users.
///
/// # Returns
///
/// None. Progress, errors and run file paths are printed.
///
/// # Panics
///
/// Only if system runs out of memory.
pub async fn run(embedding_service: &EmbeddingService) {
    let start = Instant::now();
    println!("{}: Benchmark started!", icons::BENCHMARK);

    /* MS MARCO */
    let index = match msmarco::prepare(embedding_service).await {
        Some(index) => index,
        None => return,
    };
    let docids: HashMap<u64, String> = msmarco::load_docids();

    let selected: Vec<String> = read_to_string(SETS_FILE)
        .map(|text| text.split_whitespace().map(String::from).collect())
        .unwrap_or_default();
    for unknown in selected
        .iter()
        .filter(|set| !msmarco::QUERY_SETS.iter().any(|(name, _, _)| name == set))
    {
        println!(
            "{}{}: Unknown query set {}{}",
            icons::BENCHMARK,
            colors::YELLOW,
            unknown,
            colors::RESET,
        );
    }

    for (name, queries_file, qrels_file) in msmarco::QUERY_SETS {
        if !selected.is_empty() && !selected.iter().any(|set| set == name) {
            continue;
        }

        let set_start = Instant::now();
        let queries: Vec<(
            String, // qid
            String, // query
        )> = match msmarco::read_queries(queries_file, qrels_file) {
            Ok(queries) => queries,
            Err(e) => {
                eprintln!(
                    "{}{}: Failed to load {}: {}{}",
                    icons::BENCHMARK,
                    colors::RED,
                    queries_file,
                    e,
                    colors::RESET,
                );
                Vec::new()
            }
        };

        // Search queries
        let mut results: Vec<(String, Vec<(String, f32)>)> = Vec::with_capacity(queries.len());
        let mut stage_results: HashMap<&'static str, Vec<(String, Vec<(String, f32)>)>> =
            HashMap::new();
        let mut works: Vec<(
            String,            // qid
            [u64; WORK_KINDS], // work, [Work::ALL] order
        )> = Vec::with_capacity(queries.len());
        for (qid, query) in queries {
            println!("Query: {}", query);

            let mut trace: StageTrace = Vec::new();
            let work_before = index.meter.as_ref().map(|meter| meter.snapshot());
            let query_start = Instant::now();
            let docs = search_db::run_json(
                &query,
                LANG,
                LOC,
                embedding_service,
                Vec::new(),
                false,
                false,
                false,
                index.clone(),
                None,
                20,
                Some(&mut trace),
            )
            .await;
            work::add(
                index.meter.as_deref(),
                Work::TotalNs,
                query_start.elapsed().as_nanos() as u64,
            );

            if let (Some(meter), Some(before)) = (index.meter.as_ref(), work_before) {
                let after = meter.snapshot();
                let work: [u64; WORK_KINDS] =
                    std::array::from_fn(|i| after[i].saturating_sub(before[i]));
                works.push((qid.clone(), work));
            }

            // Ranked (url, score) per stage
            for (stage, urls) in trace {
                let count = urls.len() as f32;
                let ranked: Vec<(String, f32)> = urls
                    .into_iter()
                    .enumerate()
                    .map(|(i, url)| (url, count - i as f32))
                    .collect();
                stage_results
                    .entry(stage)
                    .or_default()
                    .push((qid.clone(), ranked));
            }

            // Ranked (url, score)
            let ranked: Vec<(String, f32)> = docs
                .iter()
                .filter_map(|doc| {
                    let url = doc.get("url")?.as_str()?.to_string();
                    let score = doc.get("search_score")?.as_f64()? as f32;
                    Some((url, score))
                })
                .collect();

            results.push((qid, ranked));
        }

        // Write run
        msmarco::write_run(name, &results, &docids);
        // Write individual stage files
        for (stage, ranked) in &stage_results {
            msmarco::write_run(&format!("{}.{}", name, stage), ranked, &docids);
        }
        write_work(name, &works);

        println!(
            "{}: {} took {:.3}s for {} queries",
            icons::BENCHMARK,
            name,
            set_start.elapsed().as_secs_f64(),
            results.len(),
        );
    }

    println!(
        "{}{}: Benchmark finished in {:.3}s!{}",
        icons::BENCHMARK,
        colors::GREEN,
        start.elapsed().as_secs_f64(),
        colors::RESET,
    );
}

/// Writes 'work_<set>.tsv' and prints work per query, compared to 'work_<set>.baseline.tsv' if it exists.
///
/// Comparison is the sum over queries in both files, current / baseline, under 1 is less work.
///
/// # Arguments
///
/// * `name` - Query set.
/// * `works` - (qid, work in [Work::ALL] order).
///
/// # Returns
///
/// None. Errors and results are printed.
fn write_work(name: &str, works: &[(String, [u64; WORK_KINDS])]) {
    let path = format!("{}/work_{}.tsv", MSMARCO_DIR, name);
    let keys: Vec<&str> = Work::ALL.iter().map(|work| work.key()).collect();
    let mut text = format!("qid\t{}\n", keys.join("\t"));
    for (qid, values) in works {
        let cols: Vec<String> = values.iter().map(u64::to_string).collect();
        text.push_str(&format!("{}\t{}\n", qid, cols.join("\t")));
    }
    if let Err(e) = write(&path, text) {
        eprintln!(
            "{}{}: Failed to write {}: {}{}",
            icons::BENCHMARK,
            colors::RED,
            path,
            e,
            colors::RESET,
        );
    }

    let baseline_path = format!("{}/work_{}.baseline.tsv", MSMARCO_DIR, name);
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
fn parse_work(text: &str) -> HashMap<String, HashMap<String, u64>> {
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
