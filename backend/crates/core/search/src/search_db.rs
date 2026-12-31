//! # Index search
//!
//! Performs an index search (JSON) and creates search results out of it.
//!
//! ## Architecture
//!
//! 1. [**run()**:][run] Calls [run_json]() and creates search results.
//! 2. [**run_json()**:][run_json] Performs search indexes pipeline, optionally records every stage.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] Learn to rank
//! - [ ] Better vector index recall

/*
  Import system libraries
*/
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering as AtomicOrdering},
    },
    time::{Duration, Instant},
};

/*
  Import external libraries
*/
use iroh::{EndpointAddr, PublicKey};
use once_cell::sync::Lazy;
use parking_lot::RwLock;
use prieco_core_index::ingest::ingest_peer_documents;
use rayon::{current_num_threads, iter::ParallelIterator, slice::ParallelSlice};
use regex::Regex;
use serde_json::Value as Json_Value;
use tantivy::{
    DocAddress, DocId, Score, SegmentReader, Term,
    collector::{TopNComputer, sort_key::NaturalComparator},
    columnar::Column,
    query::{
        BooleanQuery, BoostQuery, EnableScoring, Occur, PhraseQuery, Query, TermQuery, TermSetQuery,
    },
    schema::{IndexRecordOption, Value},
    tokenizer::TokenStream,
};
use time::{Date, macros::format_description};
use tokio::sync::Semaphore;
use zstd::bulk::Decompressor;

/*
  Import own libraries
*/
use crate::{
    decentralized::{FedQuery, IROH_ENDPOINT, PROFILE_CACHE},
    ranking::{self, goggles::GoggleRules, rrf::RRFParams},
};
use prieco_core_analytics::{ANALYTICS, Stage};
use prieco_core_base::{
    SearchResult, WebDocument, colors, get_datetime, url_to_domain_id, url_to_id,
    work::{self, Work, WorkMeter},
};
use prieco_core_base::{favicon_url, get_domain};
use prieco_core_index::{PAGERANK, PRIECO_INDEX, PriecoIndex, VECTOR_CENTROPOIDS, stem_text};
use prieco_core_meta::META_DECODER;
use prieco_core_query::{EmbeddingService, QueryIntent, RERANKER};

/*
  Constants
*/
/// Places of full text searches, see [FTS_PLACES].
static FTS_GATE: Semaphore = Semaphore::const_new(FTS_PLACES);

/// Max full text results.
const MAX_FTS: usize = 160;
const FTS_DEADLINE: Duration = Duration::from_secs(1);
/// Full text searches at once, the threads of the Tantivy executor.
const FTS_PLACES: usize = 6;
const RARE_DOCS: u64 = 100_000;
/// Queries with more words are long, LLM questions and pasted text.
const LONG_QUERY_WORDS: usize = 20;
/// Max vector results.
const MAX_IVF: usize = 100;
/// IVF buckets searched per query.
const NPROBS: usize = 4;
/// Top results that get PageRank.
const PAGERANK_CUTOFF: usize = 100;
/// Top results that go through reranker.
const RERANK_CUTOFF: usize = 50;
/// Characters of a passage given to the reranker, more than its 512 tokens hold.
const RERANK_CHARS: usize = 2_500;
/// Reranked score is this + reranker logit, so it's always above RRF scores, which are under 1.
const RERANK_TIER: f32 = 1_000.0;
const RARE_WEIGHT: f32 = 4.0;
/// Max results from one domain.
const MAX_PER_DOMAIN: usize = 5;
/// Characters of content that, with the same title, mark a result as a duplicate.
const DUPLICATE_CHARS: usize = 300;

/*
  Structures
*/
/// 'query_lang_loc...' → ranked results, only for [PRIECO_INDEX].
pub static QUERY_CACHE: Lazy<RwLock<HashMap<String, Vec<WebDocument>>>> =
    Lazy::new(|| RwLock::new(HashMap::with_capacity(1_000)));

/// Input of [run].
pub struct SearchDBParams<'r> {
    /// Where results are pushed.
    pub results: &'r mut Vec<SearchResult>,
    /// Search query.
    pub query: &'r str,
    /// Prefered language.
    pub lang: &'r str,
    /// Prefered location.
    pub loc: &'r str,
    /// Query embedder.
    pub embedding_service: &'r EmbeddingService,
    /// Filters.
    pub goggles: Vec<Arc<GoggleRules>>,
    /// Is user using mobile.
    pub mobile: bool,
    /// Ask peers too.
    pub decentralize: bool,
    /// Hide NSFW results.
    pub safe_search: bool,
    /// Query intent, from [query_intent].
    pub intent: QueryIntent,
    /// How many results to return.
    pub limit: usize,
}

/// # Calls [run_json]() and creates [SearchResult]
///
/// This function calls [run_json]() for JSON results.
/// Generates result info, the 3 dots next to each result.
/// Formats JSON as a [SearchResult] object and pushes them to `results`.
///
/// # Arguments
///
/// * `params` - [SearchDBParams].
///
/// # Returns
///
/// None
///
/// # Panics
///
/// Only if system runs out of memory.
pub async fn run(params: SearchDBParams<'_>) {
    let local_results = run_json(
        params.query,
        params.lang,
        params.loc,
        params.embedding_service,
        params.goggles,
        params.mobile,
        params.decentralize,
        params.safe_search,
        PRIECO_INDEX.clone(),
        Some(params.intent),
        params.limit,
        None,
    )
    .await;

    // Create final results
    if let Some(arr) = Json_Value::from(local_results).as_array() {
        for item in arr {
            let url = item
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let html_id = item
                .get("html")
                .and_then(|v| v.as_str())
                .and_then(|html_str| html_str.rsplit('/').next())
                .and_then(|f| f.strip_suffix(".zst").or_else(|| f.strip_suffix(".txt")))
                .map(|id| id.to_string());

            let confidence = item
                .get("confidence")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let reading_level = match confidence {
                c if c >= 70.0 => "📖 Easy Read",
                c if c >= 40.0 => "🎓 Intermediate Read",
                c if c > 0.0 => "🔬 Dense / Academic Read",
                _ => "📄 Unknown Read",
            }
            .to_string();

            let load_time = item.get("load").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let formatted_load = if load_time <= 0.0 {
                "❓ Unknown speed"
            } else if load_time < 1.0 {
                "⚡⚡⚡"
            } else if load_time < 2.5 {
                "⚡⚡"
            } else {
                "⚡"
            };

            let raw_intent = item.get("intent").and_then(|v| v.as_u64()).unwrap_or(5);
            let intent = match raw_intent {
                0 => "🧠 Informational",
                1 => "💳 Transactional",
                2 => "🛍️ Commercial Investigation",
                3 => "🧭 Navigational",
                4 => "📍 Local",
                _ => "🎯 Unknown Intent",
            }
            .to_string();

            let raw_source = item.get("source").and_then(|v| v.as_str()).unwrap_or("");
            let mut source_engine = raw_source.to_string();
            if source_engine.is_empty() {
                source_engine = "🔍 PriEco Index".to_string();
            } else {
                source_engine = source_engine.replace("FTS", "🔍 Keyword");
                source_engine = source_engine.replace("IVF", "🤖 Semantic");
                source_engine = source_engine.replace("DIR", "🗂️ Directory");
            }

            let content = item.get("content").and_then(|v| v.as_str()).unwrap_or("");

            params.results.push(SearchResult {
                url: url.clone(),
                display_url: url
                    .replace("https://", "")
                    .replace("http://", "")
                    .replace("www.", "")
                    .trim_end_matches('/')
                    .replace("/", " › "),
                domain: get_domain(&url, true),
                title: item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                description: item
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                image: item
                    .get("image")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        format!(
                            "<img loading='lazy' alt='‎' src='/proxy?u={}'>",
                            urlencoding::encode(s)
                        )
                    })
                    .unwrap_or_default(),
                favicon: favicon_url(&url),
                html_id,

                reading_level,
                formatted_load: formatted_load.to_string(),
                source_engine,
                content: content.to_string(),
                intent,
                sitelinks: Vec::new(),
            });
        }
    }
}

/// Intent of query, same as [run_json] gets it.
pub fn query_intent(query: &str, lang: &str, loc: &str) -> QueryIntent {
    let mut fts_query = normalize_search_operators(query);
    ranking::meaning::call::process_query(&mut fts_query, lang, loc).0
}

/// Ranking of every pipeline stage: (stage name, urls best first).
pub type StageTrace = Vec<(&'static str, Vec<String>)>;

/// # Search Index Pipeline
///
/// This function checks if results for the same query + lang + loc are already in RAM cache.
/// It's unsed internally and for API calls.
///
/// Performs [Intent classification][ranking::meaning::call::process_query],
/// which also returns coordinates if the query contains a place.
/// And synonym expansion for full-text search.
///
/// Embeds query.
///
/// Performs 3 differnt styles of searches at the same time.
/// * Direct search
///     * Checks for domain results of .com, .net, .org where domain is trimmed query.
///     * Helpful for root domain searches such as YouTube.
/// * Full-text search
///     * PriEco uses Tantivy(https://github.com/quickwit-oss/tantivy).
///     * Tantivy checks for keywords in web page `title`, `description`, `content` (first 500 page characters), `keywords` (manually set keywords by page).
///     * Many rules are applied during this search, especially with query intent and preferred language.
///     * Long queries (over [LONG_QUERY_WORDS] words) have no operators, all their words are searched as plain words.
/// * Vector search
///     * IVF index made by me. I needed a simple vector search that embeds query, finds closest centropoids, mmap sequencially reads those buckets and gets the closest vectors to the query in cosine similarity.
///     * Vectors are normalized to size of 1 for faster math.
///
/// * Reciprocal Rank Fusion merge & Deduplication.
///
/// * Goggle discard filter.
///
/// * Results in user language first.
///
/// * Reranker on the top [RERANK_CUTOFF], score becomes [RERANK_TIER] + reranker logit + [RARE_WEIGHT] × IDF-weighted query term coverage.
///
/// * Hand ranking, bounded quality factors and goggles, reranked always stay on top.
///     * Reranked: [ranking::hand::run_logits] adds logarithm of the boost to the logit.
///     * Others: [ranking::hand::run] multiplies the RRF score by the boost.
///
/// * PageRank, added as logarithm for reranked results, multiplied for others.
///
/// * Results in user language first again, homepage of the queried domain first for navigational queries.
///
/// * Caps results from single domain.
///
/// # Arguments
///
/// * `query` - Search query.
/// * `lang` - Prefered language.
/// * `loc` - Prefered location.
/// * `embedding_manager` - Query embedder.
/// * `goggles` - Filters.
/// * `mobile` - Is user using mobile.
/// * `decentralize` - Ask peers too.
/// * `index` - Index to search, [PRIECO_INDEX] or a benchmark index.
/// * `trace` - Ranking after every stage for the benchmark, `None` records nothing.
///     * Stages: 'tantivy', 'ivf', 'rrf', 'hand', 'pagerank', 'rerank'.
///
/// Any other index than [PRIECO_INDEX] skips [QUERY_CACHE] and peers,
/// so benchmark results never reach users, peers or the official index.
///
/// # Returns
///
/// Vector of JSONs that are made form [WebDocument] objects.
///
/// # Panics
///
/// Only if system runs out of memory.
#[allow(clippy::too_many_arguments)]
pub async fn run_json(
    query: &str,
    lang: &str,
    loc: &str,
    embedding_manager: &EmbeddingService,
    goggles: Vec<Arc<GoggleRules>>,
    mobile: bool,
    decentralize: bool,
    safe_search: bool,
    index: Arc<PriecoIndex>,
    intent: Option<QueryIntent>,
    limit: usize,
    mut trace: Option<&mut StageTrace>,
) -> Vec<Json_Value> {
    let official_index = Arc::ptr_eq(&index, &PRIECO_INDEX);
    let decentralize = decentralize && official_index;

    let search_work = official_index.then(|| SearchWork(Arc::new(WorkMeter::default())));
    let meter = index
        .meter
        .clone()
        .or_else(|| search_work.as_ref().map(|w| w.0.clone()));

    let cache_key = format!(
        "{}_{}_{}_{}_{}",
        query, lang, loc, safe_search, decentralize
    );
    let use_cache = official_index && !goggles.iter().any(|g| g.discard_by_default);
    let cached_data = if use_cache {
        let cache = QUERY_CACHE.read();
        cache.get(&cache_key).cloned()
    } else {
        None
    };

    let intent = intent.unwrap_or_else(|| query_intent(query, lang, loc));

    let mut results = if let Some(cached) = cached_data {
        cached
    } else {
        let contextual_query = if intent == QueryIntent::Local
            || (query.split_whitespace().count() <= 2 && !loc.is_empty())
        {
            format!("{} {}", query, loc)
        } else {
            query.to_string()
        };

        let embed: Vec<f32> = embedding_manager
            .embed_query(&contextual_query, meter.clone())
            .await
            .unwrap_or_default();

        let q_clone = query.to_string();
        let q_clone2 = query.to_string();
        let l_clone = lang.to_string();
        let lang_clone = lang.to_string();
        let loc_clone = loc.to_string();
        let loc_clone2 = loc.to_string();
        let int_clone = intent;
        let emb_clone = embed.clone();
        let g_clone = goggles.clone();

        let index_clone = index.clone();
        let core_meter = meter.clone();

        let core_start = Instant::now();
        let local_task = tokio::spawn(async move {
            let res = run_core_search(
                &q_clone,
                &l_clone,
                &loc_clone,
                &int_clone,
                emb_clone,
                g_clone,
                index_clone,
                core_meter,
            )
            .await;
            (res, core_start.elapsed())
        });

        let experts_task = tokio::spawn(async move {
            if !decentralize {
                return Vec::new();
            }

            let search_future = async {
                let t = Instant::now();

                let mut decentralized_results = Vec::new();
                let query_words: Vec<u64> = q_clone2
                    .split_whitespace()
                    .map(|w| url_to_id(&w.to_lowercase()))
                    .collect();

                let mut scored_nodes: Vec<(PublicKey, usize)> = {
                    let cache = PROFILE_CACHE.read();
                    cache
                        .iter()
                        .map(|(pub_key, profile)| {
                            let mut score = 0;
                            for w in &query_words {
                                if profile.keyword.contains(*w) {
                                    score += 10;
                                }
                            }
                            (*pub_key, score)
                        })
                        .collect()
                };

                scored_nodes.sort_unstable_by_key(|&(_, score)| Reverse(score));
                let best_nodes: Vec<PublicKey> =
                    scored_nodes.into_iter().take(4).map(|(pk, _)| pk).collect();

                let fed_query = FedQuery {
                    query: q_clone2,
                    lang: lang_clone,
                    loc: loc_clone2,
                    depth: 1,
                    embed: embed.clone(),
                };

                ANALYTICS.count("p2p_sent");

                if let Ok(payload) = serde_json::to_vec(&fed_query)
                    && let Some(endpoint) = IROH_ENDPOINT.get()
                {
                    let mut handles = Vec::new();
                    for pub_key in best_nodes {
                        let ep = endpoint.clone();
                        let pl = payload.clone();

                        handles.push(tokio::spawn(async move {
                            let node_addr = EndpointAddr::from(pub_key);

                            let fetch_future = async {
                                let conn = ep.connect(node_addr, b"prieco-search/0").await.ok()?;
                                let (mut send, mut recv) = conn.open_bi().await.ok()?;
                                send.write_all(&pl).await.ok()?;
                                send.finish().ok()?;
                                let data = recv.read_to_end(5 * 1024 * 1024).await.ok()?;
                                serde_json::from_slice::<Vec<WebDocument>>(&data).ok()
                            };

                            match tokio::time::timeout(Duration::from_secs(9), fetch_future).await {
                                Ok(Some(res)) => Some(res),
                                _ => {
                                    let mut cache = PROFILE_CACHE.write();
                                    cache.remove(&pub_key);
                                    None
                                }
                            }
                        }));
                    }
                    for handle in handles {
                        if let Ok(Some(res)) = handle.await {
                            decentralized_results.extend(res);
                        }
                    }
                }
                decentralized_results
                    .sort_by(|a, b| b.search_score.partial_cmp(&a.search_score).unwrap());

                ANALYTICS.count("p2p_sent_ok");
                ANALYTICS.record_latency(Stage::PeerRtt, t.elapsed());

                decentralized_results
            };

            match tokio::time::timeout(Duration::from_secs(10), search_future).await {
                Ok(results) => results,
                Err(_) => {
                    println!("{} Decentralized search timed out!", get_datetime());
                    Vec::new()
                }
            }
        });

        let (local_res, dec_res) = tokio::join!(local_task, experts_task);
        let _rrf_work = work::span(meter.as_deref());

        let ((dir_results, tantivy_results, vector_results), core_elapsed) = local_res.unwrap();
        let decentralized_results = dec_res.unwrap();

        if let Some(stages) = trace.as_mut() {
            stages.push((
                "tantivy",
                tantivy_results.iter().map(|doc| doc.url.clone()).collect(),
            ));
            stages.push((
                "ivf",
                vector_results.iter().map(|doc| doc.url.clone()).collect(),
            ));
        }

        // Local save
        if !decentralized_results.is_empty() {
            let docs_to_ingest = decentralized_results.clone();
            tokio::spawn(async move {
                ingest_peer_documents(docs_to_ingest).await;
            });
        }

        let mut rrf_results: Vec<WebDocument> = ranking::rrf::run(RRFParams {
            query,
            lang,
            intent: &intent,
            dir_results,
            fts_results: tantivy_results,
            ivf_results: vector_results,
            dec_results: decentralized_results,
            k: 10.0,
        });

        if let Some(stages) = trace.as_mut() {
            stages.push((
                "rrf",
                rrf_results.iter().map(|doc| doc.url.clone()).collect(),
            ));
        }

        // Temp remove blocked terms
        if safe_search {
            let blocked_prefixes: &[&str] = &["https://mail.proton.me/u/"];
            rrf_results.retain(|doc| {
                !blocked_prefixes
                    .iter()
                    .any(|prefix| doc.url.starts_with(prefix))
            });

            let blocked_terms: &[&str] = &["porn", "sex", "dick", "fap"];
            rrf_results.retain(|doc| {
                if doc.safe_s {
                    return false;
                }
                let haystack = format!(
                    "{} {} {} {} {}",
                    doc.title.to_lowercase(),
                    doc.description.to_lowercase(),
                    doc.url.to_lowercase(),
                    doc.content.to_lowercase(),
                    doc.keywords.to_lowercase()
                );
                !blocked_terms.iter().any(|term| haystack.contains(term))
            });
        }

        if use_cache && core_elapsed < FTS_DEADLINE {
            let mut cache = QUERY_CACHE.write();
            if cache.len() > 5_000 {
                cache.clear();
            }
            cache.insert(cache_key, rrf_results.clone());
        }

        rrf_results
    };

    let prep_work = work::span(meter.as_deref());

    // Goggle Discard filter
    results.retain(|doc| {
        let domain_id = url_to_domain_id(&doc.url);
        if goggles.iter().any(|g| g.discard.contains(&domain_id)) {
            return false;
        }
        let discard_active = goggles.iter().any(|g| g.discard_by_default);
        if discard_active {
            return goggles.iter().any(|g| {
                g.boost.contains_key(&domain_id)
                    || g.path.iter().any(|(p, _)| path_matches(&doc.url, p))
            });
        }
        true
    });

    if results.is_empty() {
        return Vec::new();
    }

    // User language
    let other_lang = |doc: &WebDocument| -> u8 {
        if lang == "all" || lang.is_empty() || doc.lang == lang {
            0
        } else if doc.lang.is_empty() {
            1
        } else {
            2
        }
    };
    results.sort_by_key(other_lang);

    // RERANKER
    let nn_candidates = results.len().min(RERANK_CUTOFF);
    if nn_candidates > 0 {
        let rerank_start = Instant::now();
        let passages: Vec<String> = results[..nn_candidates]
            .iter()
            .map(|d| {
                let passage = if d.content.starts_with(&d.description) {
                    format!("{} {}", d.title, d.content)
                } else {
                    format!("{} {} {}", d.title, d.description, d.content)
                };
                passage.chars().take(RERANK_CHARS).collect()
            })
            .collect();
        drop(prep_work);

        let scores = RERANKER
            .score_batch(query, &passages, meter.clone())
            .await
            .unwrap_or_else(|e| {
                println!(
                    "{} {}Reranker failed: {}{}",
                    get_datetime(),
                    colors::RED,
                    e,
                    colors::RESET
                );
                vec![0.0; nn_candidates]
            });
        let coverage = rare_coverage(&index, query, &results[..nn_candidates]);
        for ((doc, logit), cover) in results[..nn_candidates]
            .iter_mut()
            .zip(scores)
            .zip(coverage)
        {
            doc.search_score = RERANK_TIER + logit + RARE_WEIGHT * cover;
        }
        results[..nn_candidates]
            .sort_by(|a, b| b.search_score.partial_cmp(&a.search_score).unwrap());

        record_stage(
            official_index,
            meter.as_deref(),
            Stage::Rerank,
            Work::RerankNs,
            rerank_start.elapsed(),
        );
    }

    if let Some(stages) = trace.as_mut() {
        stages.push((
            "rerank",
            results.iter().map(|doc| doc.url.clone()).collect(),
        ));
    }

    let _rank_work = work::span(meter.as_deref());
    let (reranked, rest) = results.split_at_mut(nn_candidates);

    ranking::hand::run_logits(reranked, query, lang, loc, &intent, &goggles, mobile);
    ranking::hand::run(rest, query, lang, loc, &intent, &goggles, mobile);

    if let Some(stages) = trace.as_mut() {
        stages.push(("hand", results.iter().map(|doc| doc.url.clone()).collect()));
    }

    // PageRank
    let pr_candidates = results.len().min(PAGERANK_CUTOFF);
    if pr_candidates > 0 {
        let pr_guard = PAGERANK.read();
        for (rank, doc) in results[..pr_candidates].iter_mut().enumerate() {
            let pr_score = if let Some(pr) = pr_guard.as_ref() {
                pr.get_score(&doc.url)
            } else {
                0.0
            };
            if rank < nn_candidates {
                doc.search_score += (1.0 + pr_score).ln();
            } else {
                doc.search_score *= 1.0 + pr_score;
            }
        }
        drop(pr_guard);
        results[..pr_candidates]
            .sort_by(|a, b| b.search_score.partial_cmp(&a.search_score).unwrap());
    }

    if let Some(stages) = trace.as_mut() {
        stages.push((
            "pagerank",
            results.iter().map(|doc| doc.url.clone()).collect(),
        ));
    }

    results.sort_by_key(other_lang);

    if intent == QueryIntent::Navigational {
        let pr_guard = PAGERANK.read();
        let pr = |doc: &WebDocument| pr_guard.as_ref().map_or(0.0, |pr| pr.get_score(&doc.url));
        let com = |doc: &WebDocument| get_domain(&doc.url, true).ends_with(".com");
        let mut picked: Vec<usize> = results
            .iter()
            .enumerate()
            .filter(|(_, doc)| ranking::hand::navigational_match(&doc.url, query))
            .map(|(i, _)| i)
            .collect();
        picked.sort_by(|&a, &b| {
            pr(&results[b])
                .total_cmp(&pr(&results[a]))
                .then(com(&results[b]).cmp(&com(&results[a])))
                .then(a.cmp(&b))
        });
        picked.truncate(2);
        drop(pr_guard);

        let mut by_index = picked.clone();
        by_index.sort_unstable_by(|a, b| b.cmp(a));
        let mut removed: HashMap<usize, WebDocument> = by_index
            .into_iter()
            .map(|i| (i, results.remove(i)))
            .collect();
        let pinned: Vec<WebDocument> = picked.iter().filter_map(|i| removed.remove(i)).collect();
        results.splice(0..0, pinned);
    }

    // Same page under different URLs
    let mut seen_pages: HashSet<(String, String)> = HashSet::new();
    results.retain(|doc| {
        doc.content.is_empty()
            || seen_pages.insert((
                doc.title.clone(),
                doc.content.chars().take(DUPLICATE_CHARS).collect(),
            ))
    });

    // Cap result count from a single domain
    if !query.contains("site:") {
        let mut domain_counts: HashMap<String, usize> = HashMap::new();
        let mut deduped: Vec<WebDocument> = Vec::with_capacity(results.len());
        for doc in results {
            let domain = get_domain(&doc.url, true);
            let count = domain_counts.entry(domain).or_insert(0);
            if *count < MAX_PER_DOMAIN {
                *count += 1;
                deduped.push(doc);
            }
        }
        results = deduped;
    }

    let shown_results: Vec<WebDocument> = results.iter().take(limit).cloned().collect();
    shown_results
        .into_iter()
        .filter_map(|s| serde_json::to_value(s).ok())
        .collect()
}
/// # Runs all index searches at the same time
///
/// Used by [run_json] and by [peers][crate::decentralized::SearchProtocol].
///
/// # Arguments
///
/// * `query` - Search query.
/// * `lang` - Prefered language.
/// * `loc` - Prefered location.
/// * `intent` - [QueryIntent].
/// * `embed` - Query vector.
/// * `goggles` - Filters.
/// * `index` - Index to search.
/// * `meter` - Counts the work, `None` doesn't count.
///
/// # Returns
///
/// (direct, full text, vector) results, each sorted.
///
/// # Panics
///
/// Only if system runs out of memory.
#[allow(clippy::too_many_arguments)]
pub async fn run_core_search(
    query: &str,
    lang: &str,
    loc: &str,
    intent: &QueryIntent,
    embed: Vec<f32>,
    goggles: Vec<Arc<GoggleRules>>,
    index: Arc<PriecoIndex>,
    meter: Option<Arc<WorkMeter>>,
) -> (Vec<WebDocument>, Vec<WebDocument>, Vec<WebDocument>) {
    let total_start = std::time::Instant::now();
    let record = Arc::ptr_eq(&index, &PRIECO_INDEX);
    let q_clone = query.to_string();
    let q_clone3 = q_clone.clone();

    let fts_query = normalize_search_operators(&q_clone);
    let fts_original_query = fts_query.clone();

    let lang_clone = lang.to_string();
    let loc_clone = loc.to_string();

    let dir_meter = meter.clone();
    let dir_task = tokio::task::spawn_blocking(move || {
        let start = std::time::Instant::now();
        let trimmed = sanitize_string(q_clone.trim()).to_lowercase();
        let mut id_score_vec: Vec<(u64, f32)> = Vec::new();

        let sites = site_domains(&trimmed);
        if !sites.is_empty() {
            if SITE_EXTRACT_RE.replace_all(&trimmed, "").trim().is_empty() {
                let prefixes = [
                    "",
                    "www.",
                    "http://",
                    "http://www.",
                    "https://",
                    "https://www.",
                ];
                for domain in &sites {
                    for prefix in &prefixes {
                        id_score_vec.push((url_to_id(&format!("{}{}/", prefix, domain)), 0.0));
                    }
                }
            }

            println!("DIR lookup took {:.3}s", start.elapsed().as_secs_f32());
            record_stage(
                record,
                dir_meter.as_deref(),
                Stage::Dir,
                Work::DirNs,
                start.elapsed(),
            );

            return id_score_vec;
        }

        for tld in &[".com", ".net", ".org"] {
            for prefix in &[
                "",
                "www.",
                "http://",
                "http://www.",
                "https://",
                "https://www.",
            ] {
                id_score_vec.push((url_to_id(&format!("{}{}{}/", prefix, trimmed, tld)), 0.0));
            }
        }

        println!("DIR lookup took {:.3}s", start.elapsed().as_secs_f32());
        record_stage(
            record,
            dir_meter.as_deref(),
            Stage::Dir,
            Work::DirNs,
            start.elapsed(),
        );

        id_score_vec
    });

    let intent_clone = *intent;
    let goggles_clone = goggles.clone();
    let index_clone = index.clone();
    let fts_meter = meter.clone();
    let tantivy_task = async move {
        // Gate
        let Ok(_place) = FTS_GATE.acquire().await else {
            return Vec::new();
        };

        tokio::task::spawn_blocking(move || {
            let start = std::time::Instant::now();
            let _work = work::span(fts_meter.as_deref());
            if (matches!(lang_clone.as_str(), "zh" | "ja" | "ko" | "th")
                && fts_original_query.chars().count() >= 15)
            //|| fts_original_query.split_whitespace().count() >= 8
            {
                return Vec::new();
            }

            let res = search_tantivy(
                &index_clone,
                &fts_query,
                &lang_clone,
                &loc_clone,
                &intent_clone,
                MAX_FTS,
                &goggles_clone,
                fts_meter.as_deref(),
            )
            .unwrap_or_default();

            println!(
                "Tantivy took {:.3}s with {} segments",
                start.elapsed().as_secs_f32(),
                index_clone.reader.searcher().segment_readers().len()
            );
            record_stage(
                record,
                fts_meter.as_deref(),
                Stage::Fts,
                Work::FtsNs,
                start.elapsed(),
            );

            res
        })
        .await
        .unwrap_or_default()
    };

    let vector_index = index.clone();
    let ivf_meter = meter.clone();
    let vector_task = tokio::task::spawn_blocking(move || {
        let start = std::time::Instant::now();
        if q_clone3.split_whitespace().count() <= LONG_QUERY_WORDS
            && (q_clone3.matches('"').count() >= 2
                || q_clone3.contains('|')
                || q_clone3.contains(" OR ")
                || q_clone3.split_whitespace().any(|word| {
                    (word.len() > 1 && word.starts_with('-'))
                        || word.starts_with("intitle:")
                        || SITE_EXTRACT_RE.is_match(word)
                        || DATE_OPERATOR_RE.is_match(word)
                }))
        {
            return Vec::new();
        }
        let res: Vec<(u64, f32)> = VECTOR_CENTROPOIDS
            .search(
                &embed,
                0,
                NPROBS,
                &vector_index.vector_path,
                ivf_meter.as_deref(),
            )
            .unwrap_or_default();

        let final_res: Vec<(u64, f32)> = res.into_iter().take(MAX_IVF).collect();
        println!("Vector search took {:.3}s", start.elapsed().as_secs_f32());
        record_stage(
            record,
            ivf_meter.as_deref(),
            Stage::Vector,
            Work::IvfNs,
            start.elapsed(),
        );

        final_res
    });

    let (tantivy_ids, vector_ids, dir_ids) = tokio::join!(tantivy_task, vector_task, dir_task);

    println!(
        "Total concurrent query time {:.3}s",
        total_start.elapsed().as_secs_f32()
    );

    let mut engines_map: HashMap<&'static str, Vec<(u64, f32)>> = HashMap::new();
    engines_map.insert("FTS", tantivy_ids);
    engines_map.insert("IVF", vector_ids.unwrap_or_default());
    engines_map.insert("DIR", dir_ids.unwrap_or_default());

    let fetch_start = std::time::Instant::now();
    let mut fetched_results = fetch_documents(&index, engines_map, meter.as_deref());
    println!("Fetch took {:.3}s", fetch_start.elapsed().as_secs_f32());
    record_stage(
        record,
        meter.as_deref(),
        Stage::Fetch,
        Work::FetchNs,
        fetch_start.elapsed(),
    );

    let mut dir_results: Vec<WebDocument> = fetched_results.remove("DIR").unwrap_or_default();
    let mut tantivy_results: Vec<WebDocument> = fetched_results.remove("FTS").unwrap_or_default();
    let mut vector_results: Vec<WebDocument> = fetched_results.remove("IVF").unwrap_or_default();

    dir_results.sort_by(|a, b| b.search_score.partial_cmp(&a.search_score).unwrap());
    tantivy_results.sort_by(|a, b| b.search_score.partial_cmp(&a.search_score).unwrap());
    vector_results.sort_by(|a, b| b.search_score.partial_cmp(&a.search_score).unwrap());

    println!("DIR: {}", dir_results.len());
    println!("Tantivy: {}", tantivy_results.len());
    println!("IVF: {}", vector_results.len());

    if record {
        ANALYTICS.record_latency(Stage::Core, total_start.elapsed());
    }

    (dir_results, tantivy_results, vector_results)
}

/// Work of one search of the official index, sent to [ANALYTICS] when dropped.
struct SearchWork(Arc<WorkMeter>);

impl Drop for SearchWork {
    fn drop(&mut self) {
        ANALYTICS.record_work(&self.0.snapshot());
    }
}

/// Stage time to [ANALYTICS] for the official index, to the work meter of the others.
fn record_stage(
    record: bool,
    meter: Option<&WorkMeter>,
    stage: Stage,
    kind: Work,
    elapsed: std::time::Duration,
) {
    if record {
        ANALYTICS.record_latency(stage, elapsed);
    }
    work::add(meter, kind, elapsed.as_nanos() as u64);
}

/* Index search functions */

/// `site:` operator.
static SITE_EXTRACT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)(site|domain):([^\s\(\)]+)").unwrap());

/// # Performs FTS index search.
///
/// This function prepares a Tantivy call and performs it.
/// For curation uses [QueryIntent], prefered lang and goggles (discard filter).
///
/// # Arguments
///
/// * `index` - Index to search.
/// * `query_text` - Search query.
/// * `lang` - Prefered language.
/// * `loc` - Prefered location.
/// * `intent` - [QueryIntent].
/// * `limit` - How many results to return.
/// * `goggles` - Filters.
///
/// # Returns
///
/// Option, vector of [WebDocument] IDs and their BM25 scores.
///
/// # Panics
///
/// Only if system runs out of memory.
fn search_tantivy(
    index: &PriecoIndex,
    query_text: &str,
    lang: &str,
    loc: &str,
    intent: &QueryIntent,
    limit: usize,
    goggles: &[Arc<GoggleRules>],
    meter: Option<&WorkMeter>,
) -> Option<Vec<(u64, f32)>> {
    let schema = index.tantivy.schema();
    let doc_id = schema.get_field("doc_id").ok()?;
    let domain_id_field = schema.get_field("domain_id").ok()?;
    let _lang_field = schema.get_field("lang").ok()?;
    let loc_field = schema.get_field("loc").ok()?;
    let _intent_field = schema.get_field("intent").ok()?;

    let mut clean_query_text = query_text.to_string();
    let mut site_hashes = Vec::new();

    for raw_domain in site_domains(&clean_query_text) {
        for prefix in ["", "www.", "en.", "m."] {
            let url = format!("http://{}{}", prefix, raw_domain);
            let hash = url_to_domain_id(&url);
            if hash != 0 {
                site_hashes.push(hash);
            }
        }
    }

    clean_query_text = SITE_EXTRACT_RE
        .replace_all(&clean_query_text, "")
        .to_string();

    // Long query
    // Operators become plain words, duplicates and words of no page are dropped
    if clean_query_text.split_whitespace().count() > LONG_QUERY_WORDS
        && let Ok(content) = schema.get_field("content")
        && let Ok(mut analyzer) = index.tantivy.tokenizer_for_field(content)
    {
        let searcher = index.reader.searcher();
        let mut words: Vec<String> = Vec::new();

        analyzer
            .token_stream(&clean_query_text)
            .process(&mut |token| {
                if words.contains(&token.text) {
                    return;
                }

                let docs = searcher
                    .doc_freq(&Term::from_field_text(content, &token.text))
                    .unwrap_or(0);
                if docs > 0 {
                    words.push(token.text.clone());
                }
            });

        clean_query_text = words.join(" ");
    }

    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    if !clean_query_text.trim().is_empty() || site_hashes.is_empty() {
        let parsed_query = flat_query(index, &clean_query_text, lang)
            .unwrap_or_else(|| index.query_parser.parse_query_lenient(&clean_query_text).0);

        clauses.push((Occur::Must, parsed_query));
    }

    if !site_hashes.is_empty() {
        let terms: Vec<Term> = site_hashes
            .into_iter()
            .map(|id| Term::from_field_u64(domain_id_field, id))
            .collect();
        clauses.push((Occur::Must, Box::new(TermSetQuery::new(terms))));
    }

    if intent == &QueryIntent::Local && loc != "all" && !loc.is_empty() {
        let loc_term = Term::from_field_text(loc_field, loc);
        clauses.push((
            Occur::Must,
            Box::new(TermQuery::new(loc_term, IndexRecordOption::Basic)),
        ));
    }

    // Domains kept by $discard goggles, checked while collecting
    // Query stays the same as without goggles, so Block-WAND works
    let discard_goggles: Vec<&GoggleRules> = goggles
        .iter()
        .map(|g| g.as_ref())
        .filter(|g| g.discard_by_default && !g.boost.is_empty())
        .collect();

    let final_query: Box<dyn Query> = if clauses.len() == 1 {
        clauses.pop().unwrap().1
    } else {
        Box::new(BooleanQuery::new(clauses))
    };

    let searcher = index.reader.searcher();
    let weight = final_query
        .weight(EnableScoring::enabled_from_searcher(&searcher))
        .ok()?;
    let deadline = Instant::now() + FTS_DEADLINE;
    let shared_threshold = AtomicU32::new(0);
    let mut segment_order: Vec<(usize, &SegmentReader)> =
        searcher.segment_readers().iter().enumerate().collect();
    segment_order.sort_unstable_by_key(|(_, segment)| Reverse(segment.num_docs()));
    let segments = searcher
        .index()
        .search_executor()
        .map(
            |(ord, segment)| -> tantivy::Result<Vec<(Score, DocAddress)>> {
                if Instant::now() >= deadline {
                    return Ok(Vec::new());
                }
                let _work = work::span(meter);
                let alive = segment.alive_bitset();

                let domain_column: Option<Column<u64>> = if discard_goggles.is_empty() {
                    None
                } else {
                    segment.fast_fields().u64("domain_id").ok()
                };

                let mut top_n: TopNComputer<Score, DocId, _> =
                    TopNComputer::new_with_comparator(limit, NaturalComparator);
                weight.for_each_pruning(Score::MIN, segment, &mut |doc, score| {
                    if Instant::now() >= deadline {
                        return Score::MAX;
                    }

                    if !alive.is_some_and(|bitset| bitset.is_deleted(doc))
                        && (discard_goggles.is_empty()
                            || domain_column.as_ref().is_some_and(|column| {
                                column.first(doc).is_some_and(|id| {
                                    discard_goggles.iter().any(|g| g.boost.contains_key(&id))
                                })
                            }))
                    {
                        top_n.push(score, doc);
                    }
                    if let Some(local) = top_n.threshold {
                        shared_threshold
                            .fetch_max(local.max(0.0).to_bits(), AtomicOrdering::Relaxed);
                    }
                    let shared = f32::from_bits(shared_threshold.load(AtomicOrdering::Relaxed));
                    top_n.threshold.unwrap_or(Score::MIN).max(shared)
                })?;
                Ok(top_n
                    .into_vec()
                    .into_iter()
                    .map(|hit| (hit.sort_key, DocAddress::new(ord as u32, hit.doc)))
                    .collect())
            },
            segment_order.into_iter(),
        )
        .ok()?;
    let mut top_docs: Vec<(Score, DocAddress)> = segments.into_iter().flatten().collect();
    top_docs.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    top_docs.truncate(limit);

    let mut id_score_vec: Vec<(u64, f32)> = Vec::with_capacity(top_docs.len());

    if schema.get_field_entry(doc_id).is_fast() {
        let mut columns: HashMap<u32, Option<Column<u64>>> = HashMap::new();
        for (score, doc_address) in top_docs {
            let column = columns.entry(doc_address.segment_ord).or_insert_with(|| {
                searcher
                    .segment_reader(doc_address.segment_ord)
                    .fast_fields()
                    .u64("doc_id")
                    .ok()
            });
            if let Some(id) = column.as_ref().and_then(|c| c.first(doc_address.doc_id)) {
                id_score_vec.push((id, score));
            }
        }
        return Some(id_score_vec);
    }

    for (score, doc_address) in top_docs {
        let retrieved_doc: tantivy::TantivyDocument = match searcher.doc(doc_address) {
            Ok(doc) => doc,
            Err(e) => {
                println!(
                    "{} {}Tantivy: Failed to fetch document with ID {:?}: {}{}",
                    get_datetime(),
                    colors::YELLOW,
                    doc_address,
                    colors::RESET,
                    e
                );
                continue;
            }
        };

        if let Some(doc_id_value) = retrieved_doc.get_first(doc_id)
            && let Some(id) = doc_id_value.as_u64()
        {
            id_score_vec.push((id, score));
        }
    }

    Some(id_score_vec)
}

/// Fields of the query parser with their boosts.
const FTS_FIELDS: [(&str, f32); 4] = [
    ("title", 1.5),
    ("description", 0.5),
    ("content", 1.0),
    ("keywords", 2.0),
];

/// Stemmed fields with their boosts, half of the exact ones.
const STEM_FIELDS: [(&str, f32); 2] = [("title_stem", 0.75), ("content_stem", 0.5)];

/// Phrase boosts of the whole query, in order with at most [PHRASE_SLOP] words between.
const PHRASE_FIELDS: [(&str, f32); 2] = [("title", 3.0), ("content", 1.5)];
const PHRASE_SLOP: u32 = 2;
/// Queries with more tokens get no phrase boost.
const PHRASE_TOKENS: usize = 10;
/// Extra score of pages with most words of a query with rare words, times their word scores.
const COVERAGE_BOOST: f32 = 1.0;
/// Words of at least this many characters are tried as compounds, like 'bauernhof'.
const COMPOUND_CHARS: usize = 7;
/// Least characters of a compound part.
const COMPOUND_PART: usize = 3;
/// Least pages of a compound part, so parts are real words.
const COMPOUND_DOCS: u64 = 1_000;
/// Fields where both parts of a compound match the word, half of the exact boosts.
const COMPOUND_FIELDS: [(&str, f32); 2] = [("title", 0.75), ("content", 0.5)];

/// # Builds a flat term query
///
/// Same scores as the query parser makes for plain words, every word matches any field.
/// A word in at most [RARE_DOCS] pages is rare. With rare words, at least one is required
/// and pages with most words ([COVERAGE_BOOST]) score more. Without, most words are required.
/// Most is all of up to 3, one in 4 can miss on longer queries, long queries ([LONG_QUERY_WORDS])
/// get neither. Words that aren't required only add score.
/// A word that becomes more tokens, like 'spawn_blocking', is a phrase of them and rare.
/// The whole query as a phrase ([PHRASE_FIELDS]) adds score.
/// When the index has [STEM_FIELDS], stems of a word ([stem_text]) match it too.
/// A long word also matches its two parts ([COMPOUND_FIELDS]), so compounds of
/// German, Dutch, Finnish and other languages find pages with the parts.
///
/// # Arguments
///
/// * `index` - Index to search.
/// * `text` - Search query.
/// * `lang` - Query language, picks the stemmer.
///
/// # Returns
///
/// `None` for operators or no tokens, the parser handles those.
fn flat_query(index: &PriecoIndex, text: &str, lang: &str) -> Option<Box<dyn Query>> {
    if text.contains([
        '"', '\'', ':', '(', ')', '[', ']', '{', '}', '^', '*', '~', '\\',
    ]) || text
        .split_whitespace()
        .any(|word| word.starts_with(['-', '+']) || matches!(word, "AND" | "OR" | "NOT"))
    {
        return None;
    }

    let schema = index.tantivy.schema();
    let content = schema.get_field("content").ok()?;
    let searcher = index.reader.searcher();
    let words: Vec<&str> = text.split_whitespace().collect();

    // Stems
    // Stems of the whole query, so its language is detected once, split per word by token count
    let content_stem = schema.get_field("content_stem").ok();
    let stemmed = if content_stem.is_some() {
        stem_text(text, lang)
    } else {
        String::new()
    };
    let stems: Vec<&str> = stemmed.split_whitespace().collect();
    let stem_counts: Vec<usize> = words
        .iter()
        .map(|word| stem_text(word, "en").split_whitespace().count())
        .collect();
    let stems_aligned = stem_counts.iter().sum::<usize>() == stems.len();

    // Words
    // Every word is one group of its field and stem matches, with its pages count
    let mut groups: Vec<(u64, Box<dyn Query>)> = Vec::new();
    let mut stem_start = 0;
    for (i, word) in words.iter().enumerate() {
        let mut alternatives: Vec<(Occur, Box<dyn Query>)> = Vec::new();
        let mut docs: u64 = 0;
        let mut content_token: Option<String> = None;
        for (name, boost) in FTS_FIELDS {
            let field = schema.get_field(name).ok()?;
            let mut analyzer = index.tantivy.tokenizer_for_field(field).ok()?;
            let mut terms: Vec<(usize, Term)> = Vec::new();
            analyzer.token_stream(word).process(&mut |token| {
                terms.push((token.position, Term::from_field_text(field, &token.text)))
            });
            if terms.is_empty() {
                continue;
            }

            if name == "content" {
                docs = terms
                    .iter()
                    .map(|(_, term)| searcher.doc_freq(term).unwrap_or(0))
                    .min()
                    .unwrap_or(0);

                if terms.len() > 1 && docs > 0 {
                    docs = docs.min(RARE_DOCS);
                }
                if terms.len() == 1 {
                    content_token = terms[0].1.value().as_str().map(String::from);
                }
            }
            let query: Box<dyn Query> = if terms.len() == 1 {
                Box::new(TermQuery::new(
                    terms.remove(0).1,
                    IndexRecordOption::WithFreqs,
                ))
            } else {
                Box::new(PhraseQuery::new_with_offset(terms))
            };
            alternatives.push((Occur::Should, Box::new(BoostQuery::new(query, boost))));
        }

        // Compound
        // Best split into two parts of at least COMPOUND_DOCS pages, a German linking 's' dropped,
        // used when the parts' geometric mean of pages is above the word's own
        if let Some(token) = content_token
            .filter(|token| token.chars().count() >= COMPOUND_CHARS)
            .filter(|_| words.len() <= LONG_QUERY_WORDS)
        {
            let bounds: Vec<usize> = token.char_indices().map(|(at, _)| at).collect();
            let mut best: Option<(f64, String, String, u64)> = None;

            for &at in &bounds[COMPOUND_PART..=bounds.len() - COMPOUND_PART] {
                let (left, right) = token.split_at(at);
                let right_docs = searcher
                    .doc_freq(&Term::from_field_text(content, right))
                    .unwrap_or(0);

                if right_docs < COMPOUND_DOCS {
                    continue;
                }

                for left in [left, left.strip_suffix('s').unwrap_or(left)] {
                    if left.chars().count() < COMPOUND_PART {
                        continue;
                    }

                    let left_docs = searcher
                        .doc_freq(&Term::from_field_text(content, left))
                        .unwrap_or(0);

                    let score = (left_docs as f64 * right_docs as f64).sqrt();

                    if left_docs >= COMPOUND_DOCS
                        && score > docs as f64
                        && best.as_ref().is_none_or(|(top, ..)| score > *top)
                    {
                        best = Some((
                            score,
                            left.to_string(),
                            right.to_string(),
                            left_docs.min(right_docs),
                        ));
                    }
                }
            }

            if let Some((_, left, right, parts_docs)) = best {
                for (name, boost) in COMPOUND_FIELDS {
                    let field = schema.get_field(name).ok()?;

                    let parts: Box<dyn Query> = Box::new(BooleanQuery::new(
                        [&left, &right]
                            .into_iter()
                            .map(|part| {
                                let part_query: Box<dyn Query> = Box::new(TermQuery::new(
                                    Term::from_field_text(field, part),
                                    IndexRecordOption::WithFreqs,
                                ));
                                (Occur::Must, part_query)
                            })
                            .collect(),
                    ));

                    alternatives.push((Occur::Should, Box::new(BoostQuery::new(parts, boost))));
                }

                if docs == 0 {
                    docs = parts_docs;
                }
            }
        }

        if let Some(content_stem) = content_stem {
            let word_stems: Vec<String> = if stems_aligned {
                stems[stem_start..stem_start + stem_counts[i]]
                    .iter()
                    .map(|stem| stem.to_string())
                    .collect()
            } else if stems.is_empty() {
                Vec::new()
            } else {
                stem_text(word, lang)
                    .split_whitespace()
                    .map(String::from)
                    .collect()
            };
            stem_start += stem_counts[i];

            for (name, boost) in STEM_FIELDS {
                let field = schema.get_field(name).ok()?;
                let mut analyzer = index.tantivy.tokenizer_for_field(field).ok()?;
                for stem in &word_stems {
                    let mut terms = Vec::new();
                    analyzer
                        .token_stream(stem)
                        .process(&mut |token| terms.push(token.text.clone()));

                    for term_text in terms {
                        if docs == 0 && name == "content_stem" {
                            docs = searcher
                                .doc_freq(&Term::from_field_text(content_stem, &term_text))
                                .unwrap_or(0);
                        }
                        let term_query: Box<dyn Query> = Box::new(TermQuery::new(
                            Term::from_field_text(field, &term_text),
                            IndexRecordOption::WithFreqs,
                        ));
                        alternatives
                            .push((Occur::Should, Box::new(BoostQuery::new(term_query, boost))));
                    }
                }
            }
        }

        if !alternatives.is_empty() {
            groups.push((docs, Box::new(BooleanQuery::new(alternatives))));
        }
    }
    if groups.is_empty() {
        return None;
    }

    // Phrase
    // Whole query in order, only when every token is in some page
    let mut phrases: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    for (name, boost) in PHRASE_FIELDS {
        let field = schema.get_field(name).ok()?;
        let mut analyzer = index.tantivy.tokenizer_for_field(field).ok()?;
        let mut terms: Vec<(usize, Term)> = Vec::new();
        analyzer.token_stream(text).process(&mut |token| {
            terms.push((token.position, Term::from_field_text(field, &token.text)))
        });
        if !(2..=PHRASE_TOKENS).contains(&terms.len())
            || terms.iter().any(|(_, term)| {
                let content_term =
                    Term::from_field_text(content, term.value().as_str().unwrap_or(""));
                searcher.doc_freq(&content_term).unwrap_or(0) == 0
            })
        {
            continue;
        }

        let query: Box<dyn Query> =
            Box::new(PhraseQuery::new_with_offset_and_slop(terms, PHRASE_SLOP));
        phrases.push((Occur::Should, Box::new(BoostQuery::new(query, boost))));
    }

    // Required words
    let found = groups.iter().filter(|(docs, _)| *docs > 0).count();
    let minimum = if found <= 3 { found } else { found - found / 4 };
    let short = found >= 2 && words.len() <= LONG_QUERY_WORDS;
    let (required, scoring): (Box<dyn Query>, Vec<(Occur, Box<dyn Query>)>) = if groups
        .iter()
        .any(|(docs, _)| (1..=RARE_DOCS).contains(docs))
    {
        let coverage: Vec<(Occur, Box<dyn Query>)> = if short {
            vec![(
                Occur::Should,
                Box::new(BoostQuery::new(
                    Box::new(BooleanQuery::with_minimum_required_clauses(
                        groups
                            .iter()
                            .filter(|(docs, _)| *docs > 0)
                            .map(|(_, query)| (Occur::Should, query.box_clone()))
                            .collect(),
                        minimum,
                    )),
                    COVERAGE_BOOST,
                )),
            )]
        } else {
            Vec::new()
        };

        let (rare, common): (Vec<_>, Vec<_>) = groups
            .into_iter()
            .partition(|(docs, _)| (1..=RARE_DOCS).contains(docs));

        let required = Box::new(BooleanQuery::new(
            rare.into_iter()
                .map(|(_, query)| (Occur::Should, query))
                .collect(),
        ));

        let scoring = common
            .into_iter()
            .map(|(_, query)| (Occur::Should, query))
            .chain(phrases)
            .chain(coverage)
            .collect();

        (required, scoring)
    } else if short {
        let (found_groups, missing): (Vec<_>, Vec<_>) =
            groups.into_iter().partition(|(docs, _)| *docs > 0);

        let required = Box::new(BooleanQuery::with_minimum_required_clauses(
            found_groups
                .into_iter()
                .map(|(_, query)| (Occur::Should, query))
                .collect(),
            minimum,
        ));

        let scoring = missing
            .into_iter()
            .map(|(_, query)| (Occur::Should, query))
            .chain(phrases)
            .collect();

        (required, scoring)
    } else {
        return Some(Box::new(BooleanQuery::new(
            groups
                .into_iter()
                .map(|(_, query)| (Occur::Should, query))
                .collect(),
        )));
    };

    Some(scoring.into_iter().fold(required, |query, should| {
        Box::new(BooleanQuery::new(vec![(Occur::Must, query), should]))
    }))
}

/* Helper functions*/
fn site_domains(query: &str) -> Vec<String> {
    SITE_EXTRACT_RE
        .captures_iter(query)
        .map(|caps| {
            let raw = caps[2]
                .to_lowercase()
                .replace("https://", "")
                .replace("http://", "");
            raw.strip_prefix("www.")
                .unwrap_or(&raw)
                .trim_end_matches('/')
                .to_string()
        })
        .collect()
}

fn rare_coverage(index: &PriecoIndex, query: &str, docs: &[WebDocument]) -> Vec<f32> {
    let none = || vec![0.0; docs.len()];

    let Ok(field) = index.tantivy.schema().get_field("content") else {
        return none();
    };

    let Ok(mut analyzer) = index.tantivy.tokenizer_for_field(field) else {
        return none();
    };

    let mut tokens = |text: &str| {
        let mut out = HashSet::new();
        analyzer.token_stream(text).process(&mut |token| {
            out.insert(token.text.clone());
        });
        out
    };

    let searcher = index.reader.searcher();
    let total_docs = searcher.num_docs() as f32;
    let weights: Vec<(String, f32)> = tokens(&SITE_EXTRACT_RE.replace_all(query, ""))
        .into_iter()
        .map(|text| {
            let df = searcher
                .doc_freq(&Term::from_field_text(field, &text))
                .unwrap_or(0) as f32;
            let idf = (1.0 + (total_docs - df + 0.5) / (df + 0.5)).ln();
            (text, idf)
        })
        .collect();

    let total: f32 = weights.iter().map(|(_, idf)| idf).sum();
    if total <= 0.0 {
        return none();
    }

    docs.iter()
        .map(|doc| {
            let words = tokens(&format!(
                "{} {} {} {}",
                doc.title, doc.description, doc.content, doc.keywords
            ));
            weights
                .iter()
                .filter(|(text, _)| words.contains(text))
                .map(|(_, idf)| idf)
                .sum::<f32>()
                / total
        })
        .collect()
}

/// # Fetches documents from meta storage.
///
/// This funtion takes in batch all IDs needed for fetching.
/// Deduplicates IDs.
/// Sorts them for slightly better sequencial locality.
/// Spins up multithreated disk seeks.
/// [META_DICTIONARY] decompresses data.
///
/// # Arguments
///
/// * `index` - Index whose meta storage is read.
/// * `engines` - Hashmap of index names and result IDs + scores they returned.
///
/// # Returns
///
/// Hashmap of index names and vector of [WebDocument].
///
/// # Panics
///
/// Only if system runs out of memory.
fn fetch_documents(
    index: &PriecoIndex,
    engines: HashMap<&'static str, Vec<(u64, f32)>>,
    meter: Option<&WorkMeter>,
) -> HashMap<&'static str, Vec<WebDocument>> {
    let mut unique_ids = HashSet::new();
    for id_scores in engines.values() {
        for &(id, _) in id_scores {
            unique_ids.insert(id);
        }
    }

    let mut ids_to_fetch: Vec<u64> = unique_ids.into_iter().collect();
    ids_to_fetch.sort_unstable(); // Optimistic attempt to increase locality

    let chunk_size = ids_to_fetch
        .len()
        .div_ceil(current_num_threads() * 3)
        .max(1);
    let fetched_docs: HashMap<u64, WebDocument> = ids_to_fetch
        .par_chunks(chunk_size)
        .map_init(
            || match &*META_DECODER {
                Some(decoder) => Decompressor::with_prepared_dictionary(decoder).unwrap(),
                None => Decompressor::new().unwrap(),
            },
            |decompressor, chunk| {
                let _work = work::span(meter);
                let mut local_docs = Vec::with_capacity(chunk.len());

                for &id in chunk {
                    let key = id.to_be_bytes();

                    // Get data
                    let compressed_data = match index.meta_ks.get(key) {
                        Ok(Some(data)) => data,
                        _ => {
                            continue;
                        }
                    };
                    work::add(
                        meter,
                        Work::MetaBytes,
                        compressed_data.as_ref().len() as u64,
                    );

                    // Decompress
                    let capacity =
                        zstd::zstd_safe::get_frame_content_size(compressed_data.as_ref())
                            .ok()
                            .flatten()
                            .map_or(5 * 1024 * 1024, |size| size as usize)
                            .min(64 * 1024 * 1024);
                    let decompressed_buf =
                        match decompressor.decompress(compressed_data.as_ref(), capacity) {
                            Ok(buf) => buf,
                            Err(e) => {
                                println!(
                                    "{} {}ZSTD DECODE ERROR for ID {}: {}{}",
                                    get_datetime(),
                                    colors::RED,
                                    id,
                                    e,
                                    colors::RESET
                                );
                                continue;
                            }
                        };

                    // Deserialize
                    match serde_json::from_slice::<WebDocument>(&decompressed_buf) {
                        Ok(doc) => local_docs.push((id, doc)),
                        Err(e) => println!(
                            "{} {}JSON ERROR for ID {}: {}{}",
                            get_datetime(),
                            colors::RED,
                            id,
                            e,
                            colors::RESET
                        ),
                    }
                }

                local_docs
            },
        )
        .flatten()
        .collect();

    let mut final_results: HashMap<&'static str, Vec<WebDocument>> = HashMap::new();
    for (engine_name, id_scores) in engines {
        let mut docs = Vec::with_capacity(id_scores.len());
        for (id, score) in id_scores {
            if let Some(mut doc) = fetched_docs.get(&id).cloned() {
                doc.search_score = match engine_name {
                    "FTS" => score / (score + 40.0),
                    "IVF" => ((score - 0.75) / 0.25).clamp(0.0, 1.0),
                    "DIR" => 0.8,
                    _ => score,
                };
                docs.push(doc);
            }
        }
        final_results.insert(engine_name, docs);
    }

    final_results
}

/// Removes `"` and `'` from text.
fn sanitize_string(s: &str) -> String {
    s.replace(['"', '\''], "")
}

/// Checks if URL matches a goggle path pattern.
///
/// * `^/path$` - Exact.
/// * `^/path` - Starts with.
/// * `/path$` - Ends with.
/// * `/path` - Contains.
pub fn path_matches(url: &str, pattern: &str) -> bool {
    if let Some(rest) = pattern.strip_prefix('^') {
        if let Some(core) = rest.strip_suffix('$') {
            return url == core; // Exact match
        }
        return url.starts_with(rest); // Anchored start
    }
    if let Some(core) = pattern.strip_suffix('$') {
        return url.ends_with(core); // Anchored end
    }
    url.contains(pattern)
}

/// `before:` and `after:` with YYYY-MM-DD.
static DATE_OPERATOR_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)(before|after):(\d{4}-\d{2}-\d{2})").unwrap());

/// Turns user operators into Tantivy syntax.
///
/// * `before:2026-01-02` → `date:{* TO 260102}`, `after:` the other way.
/// * `intitle:` → `title:`.
/// * ` | ` → ` OR `.
/// * Apostrophes, curly quotes and an unpaired `"` → space, only paired `"` make a phrase.
fn normalize_search_operators(query: &str) -> String {
    let mut normalized = query.to_string();

    normalized = DATE_OPERATOR_RE
        .replace_all(&normalized, |caps: &regex::Captures| {
            let operator = caps[1].to_lowercase();
            let date_str = &caps[2];

            if let Ok(date) = Date::parse(
                date_str,
                format_description!("[year]-[month padding:none]-[day padding:none]"),
            ) {
                let formatted_date = date
                    .format(format_description!("[year repr:last_two][month][day]"))
                    .unwrap_or_default();
                if let Ok(date_int) = formatted_date.parse::<i64>() {
                    match operator.as_str() {
                        "before" => format!("date:{{* TO {}}}", date_int),
                        "after" => format!("date:{{{} TO *}}", date_int),
                        _ => caps[0].to_string(),
                    }
                } else {
                    caps[0].to_string()
                }
            } else {
                caps[0].to_string()
            }
        })
        .to_string();

    normalized = normalized.replace("intitle:", "title:");
    normalized = normalized.replace(" | ", " OR ");
    normalized = normalized.replace(['\'', '‘', '’', '“', '”', '„'], " ");
    if normalized.matches('"').count() % 2 == 1 {
        normalized = normalized.replace('"', " ");
    }

    normalized
}
