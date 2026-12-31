//! # Hand Ranking
//!
//! It's called this way as it's a hand picked set of ranking factors.
//! Quality factors multiply the score of a result, all together by at most [QUALITY_BOUND].
//! For reranked results [run_logits] adds their logarithm to the reranker logit instead.
//! Goggles aren't bounded. Language and navigational queries are hard rules in
//! [run_json][crate::search_db::run_json].
//!
//! ## Factors
//!
//! * **Intent:** Shops for shopping, Wikipedia, gov and edu for learning.
//! * **Location:** Server country, country TLD.
//! * **URL:** HTTPS, TLD, bad patterns, path depth.
//! * **Page:** Load speed, share of query words in title, crawler quality scores, 500+ words, mobile.
//! * **Goggles:** Boost, downrank, important, paths.
//!
//! ## Training
//!
//! Weights are tuned with a Mwmbl NDCG test. An outside script writes [WEIGHTS_JSON] and
//! creates [WEIGHTS_READY], the next search [loads them][check_for_updated_weights].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-03-05
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::RwLock;
use std::{fs, sync::Arc};

use prieco_core_base::{WEIGHTS_JSON, WEIGHTS_READY, WebDocument, get_datetime, url_to_domain_id};
use prieco_core_query::QueryIntent;

use crate::ranking::goggles::GoggleRules;
use crate::search_db::path_matches;

/// Multipliers of ranking factors. Over 1 raises, under 1 lowers.
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
pub struct RankingWeights {
    /// Query is the domain name.
    pub domain_match_boost: f64,
    /// Homepage of that domain.
    pub homepage_boost: f64,
    /// Page in user language.
    pub lang_boost: f64,
    /// Server in user country.
    pub loc_boost: f64,
    /// TLD of user country.
    pub tld_loc_boost: f64,
    /// Wikipedia.
    pub wiki_boost: f64,
    /// HTTPS.
    pub https_boost: f64,
    /// .dev and .com.
    pub dev_com_boost: f64,
    /// .org and .net.
    pub org_net_boost: f64,
    /// Spammy URL patterns.
    pub bad_url_penalty: f64,
    /// Deep URL paths.
    pub path_depth_penalty: f64,
    /// Reading ease weight.
    pub confidence_multi: f64,
    /// Text effort weight.
    pub effort_multi: f64,
    /// Page has 500+ words.
    pub has_500_words_boost: f64,
    /// Mobile friendly page for mobile users.
    pub is_mobile_boost: f64,
    /// Not mobile friendly page for mobile users.
    pub mobile_unfriendly_penalty: f64,
    /// Product page for shopping queries.
    pub shopping_product_boost: f64,
    /// Shop domain for shopping queries.
    pub shopping_domain_boost: f64,
    /// Wiki for learning queries.
    pub info_wiki_boost: f64,
    /// gov and edu for learning queries.
    pub info_gov_edu_boost: f64,
    /// Shop for learning queries.
    pub info_shop_penalty: f64,
    /// Whole query in title, a share of query words gets that share of the boost.
    pub title_match_boost: f64,
}

impl Default for RankingWeights {
    fn default() -> Self {
        Self {
            domain_match_boost: 4.164,
            homepage_boost: 1.8207127570559796,
            lang_boost: 1.01,
            loc_boost: 1.242,
            tld_loc_boost: 1.2,
            wiki_boost: 1.3905070941466917,
            https_boost: 1.3521680592049155,
            dev_com_boost: 1.01,
            org_net_boost: 1.0343461125773576,
            bad_url_penalty: 0.99,
            path_depth_penalty: 0.7579354778664352,
            confidence_multi: 0.001,
            effort_multi: 0.26516713994470764,
            has_500_words_boost: 1.15,
            is_mobile_boost: 1.0,
            mobile_unfriendly_penalty: 1.0,
            shopping_product_boost: 1.2,
            shopping_domain_boost: 1.1151867372193276,
            info_wiki_boost: 1.3623035283335967,
            info_gov_edu_boost: 1.2588360222339798,
            info_shop_penalty: 0.6423278191323988,
            title_match_boost: 1.3818951856263455,
        }
    }
}

/// Max share all [quality] factors together raise or lower a score by.
pub const QUALITY_BOUND: f64 = 0.2;

/// Weights in use, swapped by [check_for_updated_weights].
static ACTIVE_WEIGHTS: Lazy<RwLock<RankingWeights>> =
    Lazy::new(|| RwLock::new(RankingWeights::default()));

/// Applies hand ranking by multiplying scores and sorts results.
///
/// Score is multiplied by [quality], bounded by [QUALITY_BOUND], and by [goggle_factor], unbounded.
///
/// # Arguments
///
/// * `results` - Results with RRF score in `search_score`.
/// * `query` - User query.
/// * `lang` - User language.
/// * `loc` - User location.
/// * `intent` - Query intent.
/// * `goggles` - Active goggles.
/// * `user_is_mobile` - User on a phone.
///
/// # Returns
///
/// None, `results` are changed and sorted.
pub fn run(
    results: &mut [WebDocument],
    query: &str,
    lang: &str,
    loc: &str,
    intent: &QueryIntent,
    goggles: &[Arc<GoggleRules>],
    user_is_mobile: bool,
) {
    let boosts = boosts(results, query, lang, loc, intent, goggles, user_is_mobile);
    for (doc, boost) in results.iter_mut().zip(boosts) {
        doc.search_score = (doc.search_score as f64 * boost) as f32;
    }

    sort(results);
}

/// Applies hand ranking to reranker logits and sorts results.
///
/// Logarithm of the same boost as [run] is added, so ×1.2 is +0.18 logits.
///
/// # Arguments
///
/// * `results` - Results with reranker logit, plus any constant, in `search_score`.
/// * `query` - User query.
/// * `lang` - User language.
/// * `loc` - User location.
/// * `intent` - Query intent.
/// * `goggles` - Active goggles.
/// * `user_is_mobile` - User on a phone.
///
/// # Returns
///
/// None, `results` are changed and sorted.
pub fn run_logits(
    results: &mut [WebDocument],
    query: &str,
    lang: &str,
    loc: &str,
    intent: &QueryIntent,
    goggles: &[Arc<GoggleRules>],
    user_is_mobile: bool,
) {
    let boosts = boosts(results, query, lang, loc, intent, goggles, user_is_mobile);
    for (doc, boost) in results.iter_mut().zip(boosts) {
        doc.search_score = (doc.search_score as f64 + boost.ln()) as f32;
    }

    sort(results);
}

fn boosts(
    results: &[WebDocument],
    query: &str,
    lang: &str,
    loc: &str,
    intent: &QueryIntent,
    goggles: &[Arc<GoggleRules>],
    user_is_mobile: bool,
) -> Vec<f64> {
    // Training
    check_for_updated_weights(); // PHP might have generated new weights to be tested
    let weights = {
        let w = ACTIVE_WEIGHTS.read().unwrap();
        *w
    };

    results
        .iter()
        .map(|doc| {
            let quality = quality(doc, query, lang, loc, intent, &weights, user_is_mobile)
                .clamp(1.0 / (1.0 + QUALITY_BOUND), 1.0 + QUALITY_BOUND);
            quality * goggle_factor(doc, goggles)
        })
        .collect()
}

/// Sorts by score, best first.
fn sort(results: &mut [WebDocument]) {
    results.sort_by(|a, b| {
        b.search_score
            .partial_cmp(&a.search_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// Product of all hand picked quality factors, before bounding.
///
/// # Arguments
///
/// * `doc` - Result.
/// * `query` - User query.
/// * `lang` - User language.
/// * `loc` - User location.
/// * `intent` - Query intent.
/// * `weights` - Factor weights.
/// * `user_is_mobile` - User on a phone.
///
/// # Returns
///
/// Multiplier, over 1 raises, under 1 lowers.
pub fn quality(
    doc: &WebDocument,
    query: &str,
    lang: &str,
    loc: &str,
    intent: &QueryIntent,
    weights: &RankingWeights,
    user_is_mobile: bool,
) -> f64 {
    let clean_url = strip_url_noise(&doc.url);

    let mut boost: f64 = 1.0; // Multiplicative base

    // Shopping intent
    if *intent == QueryIntent::CommercialInvestigation {
        if clean_url.contains("/product/")
            || clean_url.contains("/item/")
            || clean_url.contains("review")
        {
            boost *= weights.shopping_product_boost;
        }

        if clean_url.contains(".com") || clean_url.contains(".shop") || clean_url.contains(".store")
        {
            boost *= weights.shopping_domain_boost;
        }
    }

    // Informational: learning
    if *intent == QueryIntent::Informational {
        if clean_url.contains(".wikipedia.org") {
            boost *= weights.info_wiki_boost;
        }

        if clean_url.contains(".org") || clean_url.contains(".edu") || clean_url.contains(".gov") {
            boost *= weights.info_gov_edu_boost;
        }

        if clean_url.contains(".shop") || clean_url.contains("/product/") {
            boost *= weights.info_shop_penalty;
        }
    }

    // Location
    if *intent == QueryIntent::Local && doc.loc == loc {
        boost *= weights.loc_boost;
    }

    let tld_matches_loc = clean_url
        .split("://")
        .nth(1)
        .and_then(|s| s.trim_end_matches('/').split('.').next_back())
        .is_some_and(|tld| tld.eq_ignore_ascii_case(loc));
    if tld_matches_loc {
        boost *= weights.tld_loc_boost;
    }

    // Wikipedia authority signal
    if clean_url.contains(".wikipedia.org/wiki/") {
        let wiki_lang = clean_url
            .split("://")
            .nth(1)
            .and_then(|s| s.split('.').next())
            .unwrap_or("");

        if wiki_lang == lang {
            boost *= weights.wiki_boost;
        }
    }

    // SSL
    if clean_url.starts_with("https://") {
        boost *= weights.https_boost;
    }

    // TLD quality
    if clean_url.contains(".dev") || clean_url.contains(".com") {
        boost *= weights.dev_com_boost;
    } else if clean_url.contains(".org") || clean_url.contains(".net") {
        boost *= weights.org_net_boost;
    }

    // Load speed
    boost *= match doc.load {
        // Fast Boosts
        l if l < 0.2 => 1.08,
        l if l < 0.3 => 1.05,
        l if l < 0.5 => 1.02,

        // Baseline
        l if l < 1.2 => 1.00,

        // Penalties
        l if l < 2.0 => 0.90,
        l if l < 3.5 => 0.70,
        l if l < 5.0 => 0.40,

        _ => 0.10, // > 5s
    };

    // Bad URL patterns
    let url_body = clean_url.split("://").nth(1).unwrap_or(clean_url);
    if url_body.contains('_') || url_body.contains(",,") || url_body.contains(':') {
        boost *= weights.bad_url_penalty;
    }

    // Deep url
    let path_depth = clean_url.trim_end_matches('/').matches('/').count();
    if path_depth > 2 {
        let extra_slashes = (path_depth - 2) as i32;
        boost *= weights.path_depth_penalty.powi(extra_slashes);
    }

    // Query in title
    let title = doc.title.to_lowercase();
    let query_lower = query.to_lowercase();

    let title_words: Vec<&str> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let query_words: Vec<&str> = query_lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2)
        .collect();

    let title_share = if title.contains(&query_lower) {
        1.0
    } else if query_words.is_empty() {
        0.0
    } else {
        query_words
            .iter()
            .filter(|word| title_words.iter().any(|t| t.starts_with(**word)))
            .count() as f64
            / query_words.len() as f64
    };

    boost *= 1.0 + (weights.title_match_boost - 1.0) * title_share;

    // Quality score
    boost *= 1.0 + (doc.qna as f64 / 2400.0).clamp(-0.20, 0.25);

    // Relevance
    match intent {
        QueryIntent::Informational => {
            // Query complexity (Avg word len)
            let words: Vec<&str> = query.split_whitespace().collect();
            let avg_word_len = if !words.is_empty() {
                words.iter().map(|w| w.len()).sum::<usize>() as f64 / words.len() as f64
            } else {
                5.0
            };

            let normalized_readability = (doc.confidence as f64 / 100.0).clamp(0.0, 1.0);

            if avg_word_len > 7.0 {
                // Complex query: prioritize low readability
                let technical_boost = 1.0 - normalized_readability;
                boost *= 1.0 + (technical_boost * weights.confidence_multi * 1.4);
            } else {
                // Simple query: prioritize high readability
                boost *= 1.0 + (normalized_readability * weights.confidence_multi * 1.4);
            }
        }
        QueryIntent::CommercialInvestigation | QueryIntent::Transactional => {
            // Quality
            if doc.qna > 0.0 {
                boost *= 1.0 + (doc.qna as f64 / 1200.0).clamp(0.0, 0.20);
            }

            // Penalize too long unstructured pages
            if doc.effort > 500.0 {
                boost *= 0.85;
            }
        }
        QueryIntent::Navigational => {}
        _ => {
            if doc.confidence > 0.0 {
                boost *= 1.0
                    + (doc.confidence as f64 / 100.0).clamp(0.0, 1.0)
                        * weights.confidence_multi
                        * 10.0;
            }

            boost *= 1.0 + (doc.effort as f64 / 1000.0).clamp(0.0, 0.5) * weights.effort_multi;
        }
    }

    // Usability
    if user_is_mobile {
        if doc.is_mobile {
            boost *= weights.is_mobile_boost;
        } else {
            boost *= weights.mobile_unfriendly_penalty;
        }
    }
    if doc.has_500_words {
        if *intent == QueryIntent::Informational || *intent == QueryIntent::CommercialInvestigation
        {
            boost *= weights.has_500_words_boost * 1.1;
        } else {
            boost *= weights.has_500_words_boost;
        }
    } else if *intent == QueryIntent::Informational {
        boost *= 0.9;
    }

    boost
}

/// Goggle boosts, downranks and paths, not bounded as they're the user's choice.
///
/// # Arguments
///
/// * `doc` - Result.
/// * `goggles` - Active goggles.
///
/// # Returns
///
/// Multiplier, an important goggle replaces the other goggles.
pub fn goggle_factor(doc: &WebDocument, goggles: &[Arc<GoggleRules>]) -> f64 {
    let clean_url = strip_url_noise(&doc.url);
    let mut factor: f64 = 1.0;

    if !goggles.is_empty() {
        let domain_id = url_to_domain_id(&doc.url);
        let important_goggle = goggles.iter().find(|g| g.important.contains(&domain_id));

        if let Some(g) = important_goggle {
            if let Some(b) = g.boost.get(&domain_id) {
                factor = 1.0 + (b.min(3.0) * 0.15);
            } else if let Some(d) = g.downrank.get(&domain_id) {
                factor = 1.0 / (1.0 + d.min(3.0));
            }
        } else {
            for g in goggles {
                if let Some(b) = g.boost.get(&domain_id) {
                    factor *= 1.0 + (b.min(3.0) * 0.15);
                }
                if let Some(d) = g.downrank.get(&domain_id) {
                    factor *= 1.0 / (1.0 + d.min(3.0));
                }
            }
        }
        for (pattern, b) in goggles.iter().flat_map(|g| &g.path) {
            if path_matches(clean_url, pattern) {
                factor *= 1.0 + (b.min(3.0) * 0.15);
            }
        }
    }

    factor
}

/* Training */
/// Loads [WEIGHTS_JSON] when [WEIGHTS_READY] exists, then removes [WEIGHTS_READY] to signal the script to go on.
fn check_for_updated_weights() {
    let ready_path = Path::new(WEIGHTS_READY);
    let json_path = Path::new(WEIGHTS_JSON);

    if ready_path.exists() {
        // PHP generated new weights to be tested
        if let Ok(json_data) = fs::read_to_string(json_path) {
            if let Ok(new_weights) = serde_json::from_str::<RankingWeights>(&json_data) {
                if let Ok(mut current_weights) = ACTIVE_WEIGHTS.write() {
                    *current_weights = new_weights;
                    println!("⚡ PriEco swapped ranking weights.");
                }
            } else {
                eprintln!("{} ❌ Failed to parse weights.json format.", get_datetime());
            }
        }
        let _ = fs::remove_file(ready_path); // Remove the trigger file to signal PHP to proceed
    }
}
/* Helper functions */
/// URL without query and fragment.
fn strip_url_noise(url: &str) -> &str {
    let url = url.split('?').next().unwrap_or(url);

    (url.split('#').next().unwrap_or(url)) as _
}

/// Homepage of the domain the query names, 'github' matches 'https://www.github.com/en/'.
///
/// # Arguments
///
/// * `url` - Result URL.
/// * `query` - User query.
///
/// # Returns
///
/// True for the homepage of the queried domain.
pub fn navigational_match(url: &str, query: &str) -> bool {
    let clean_url = strip_url_noise(url);
    let domain_root = clean_url
        .split("://")
        .nth(1)
        .and_then(|s| s.split('/').next())
        .and_then(|d| d.strip_prefix("www.").or(Some(d)))
        .and_then(|d| d.split('.').next())
        .unwrap_or("");

    domain_root.eq_ignore_ascii_case(query.trim()) && effectively_homepage(clean_url)
}

/// True for domain root and single locale paths like '/en/' or '/en-CA/'.
fn effectively_homepage(url: &str) -> bool {
    let path = url
        .split("://")
        .nth(1)
        .unwrap_or("")
        .trim_end_matches('/')
        .split_once('/')
        .map(|x| x.1) // everything after the domain
        .unwrap_or("");

    if path.is_empty() {
        return true;
    }

    // Match locale-only paths: en, en-CA, fr-FR, zh-Hans, pt-BR etc.
    let is_locale = |seg: &str| -> bool {
        let alpha = |s: &str, n: std::ops::RangeInclusive<usize>| {
            n.contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphabetic())
        };
        let (lang, region) = seg.split_once(['-', '_']).unwrap_or((seg, ""));
        alpha(lang, 2..=2) && (region.is_empty() || alpha(region, 2..=4))
    };

    // Single locale segment: /en-CA/ or /en/
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    matches!(segments.as_slice(), [seg] if is_locale(seg))
}
