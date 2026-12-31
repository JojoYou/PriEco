//! # Benchmark
//!
//! Runs the offline benchmarks of this crate through the normal search pipeline.
//! Started by `make benchmark`, which sends SIGUSR1 to the running PriEco.
//!
//! ## Architecture
//!
//! 1. [**Prepare**:][dataset::index::prepare] Download each dataset of [DATASETS] with a selected set, build its own index once.
//! 2. [**Search**:][search_db::run_json] Every judged query of each query set on that index.
//!     * Only sets listed in [SETS_FILE], read on every run, all when it's empty.
//!     * No cache or peers, the official index is never touched.
//!     * Ranking after every pipeline stage is recorded too.
//! 3. [**Run file**:][quality::write_run] TREC run file per query set for scoring, in 'quality/'.
//!     * 'run_<set>.trec' is the final ranking, 'run_<set>.<stage>.trec' one per stage.
//! 4. [**Work**:][crate::latency::work::write_work] Counted work per query, compared to a baseline, in 'latency/'.
//!     * 'work_<set>.tsv', copy it to 'work_<set>.baseline.tsv' to compare later runs.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-11-23
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import system libraries
*/
use std::{collections::HashMap, fs::read_to_string, time::Instant};

/*
  Import own libraries
*/
use crate::{
    DATASETS,
    dataset::{self, QuerySet},
    latency::work::write_work,
    quality,
};
use prieco_core::search::search_db::{self, StageTrace};
use prieco_core::{
    EmbeddingService, colors, get_datetime, icons,
    work::{self, WORK_KINDS, Work},
};

/*
  Constants
*/
/// No location.
const LOC: &str = "";
/// Query sets to run, one name per line, written by `make benchmark SETS="..."`.
/// Empty or missing runs every set of [DATASETS].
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
    println!("{}: Benchmark started!", icons::BENCHMARK);

    let start = Instant::now();

    // Load selected datasets from [SETS_FILE]
    let selected: Vec<String> = read_to_string(SETS_FILE)
        .map(|text| text.split_whitespace().map(String::from).collect())
        .unwrap_or_default();

    // Filter unknown datasets
    for unknown in selected.iter().filter(|set| {
        !DATASETS
            .iter()
            .any(|dataset| dataset.sets.iter().any(|(name, _, _)| name == *set))
    }) {
        println!(
            "{} {}{}: Unknown query set {}{}",
            get_datetime(),
            icons::BENCHMARK,
            colors::YELLOW,
            unknown,
            colors::RESET,
        );
    }

    // Run [DATASETS]
    for &dataset in DATASETS {
        let sets: Vec<&QuerySet> = dataset
            .sets
            .iter()
            .filter(|(name, _, _)| selected.is_empty() || selected.iter().any(|set| set == name))
            .collect();

        if sets.is_empty() {
            continue;
        }

        let Some(index) = dataset::index::prepare(dataset, embedding_service).await else {
            continue;
        };

        let docids: HashMap<u64, String> = dataset::load_docids(dataset);

        for (name, queries_file, qrels_file) in sets {
            let set_start = Instant::now();
            let queries: Vec<(
                String, // qid
                String, // query
            )> = match dataset::read_queries(dataset, queries_file, qrels_file) {
                Ok(queries) => queries,
                Err(e) => {
                    eprintln!(
                        "{} {}{}: Failed to load {}: {}{}",
                        get_datetime(),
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
                    dataset.lang,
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
            quality::write_run(dataset, name, &results, &docids);

            // Write individual stage files
            for (stage, ranked) in &stage_results {
                quality::write_run(dataset, &format!("{}.{}", name, stage), ranked, &docids);
            }
            write_work(&dataset.latency_dir(), name, &works);

            println!(
                "{}: {} took {:.3}s for {} queries",
                icons::BENCHMARK,
                name,
                set_start.elapsed().as_secs_f64(),
                results.len(),
            );
        }
    }

    println!(
        "{}{}: Benchmark finished in {:.3}s!{}",
        icons::BENCHMARK,
        colors::GREEN,
        start.elapsed().as_secs_f64(),
        colors::RESET,
    );
}
