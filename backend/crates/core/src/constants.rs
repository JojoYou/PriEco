//! # Constants
//!
//! All constatns PriEco uses.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-11-21
//! * Last Modified: 2026-12-09
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import external libraries
*/
use dashmap::DashSet;
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};

/*
  Constants
*/
/// Added to CSS URLs, change it to refresh browser caches.
pub const CSS_VERSION: &str = "0.2.0";
/// Added to JS URLs, change it to refresh browser caches.
pub const JS_VERSION: &str = "0.2.0";

// Terminal print colors
/// ANSI colors for terminal prints.
pub mod colors {
    /// Must be used after every colored print.
    pub const RESET: &str = "\x1b[0m";
    pub const BLACK: &str = "\x1b[30m";
    pub const RED: &str = "\x1b[31m";
    pub const GREEN: &str = "\x1b[32m";
    pub const YELLOW: &str = "\x1b[33m";
    pub const BLUE: &str = "\x1b[34m";
    pub const MAGENTA: &str = "\x1b[35m";
    pub const CYAN: &str = "\x1b[36m";
    pub const WHITE: &str = "\x1b[37m";
}

/// Prefixes of terminal prints, one per service.
pub mod icons {
    /// Blob storage.
    pub const BLOB: &str = "🪼";
    /// Inserter.
    pub const DB_INSERT: &str = "💾";
    /// PageRank.
    pub const PAGERANK_ICON: &str = "📋";
    /// Mini crawler.
    pub const MINI_CRAWLER_ICON: &str = "👾";
    /// Index updater.
    pub const INDEX_UPDATER: &str = "📚";
    /// Benchmark.
    pub const BENCHMARK: &str = "📏";
}

/*
  Structures
*/
/// Sub page shown under a result.
#[derive(Serialize)]
pub struct Sitelink {
    pub title: String,
    pub url: String,
}

/// One web result, as the search template gets it.
#[derive(Serialize)]
pub struct SearchResult {
    pub url: String,
    /// URL shortened for showing.
    pub display_url: String,
    pub domain: String,

    pub title: String,
    pub description: String,

    pub image: String,
    pub favicon: String,

    /// Blob id, when the page has cached html.
    pub html_id: Option<String>,

    /// Page text start.
    pub content: String,
    /// Label from Flesch Reading Ease.
    pub reading_level: String,
    /// Loading time for showing.
    pub formatted_load: String,
    /// Page intent label.
    pub intent: String,
    /// Where the result came from, e.g. 'PriEco Index'.
    pub source_engine: String,

    pub sitelinks: Vec<Sitelink>,
}

/// One image result.
#[derive(Serialize, Clone)]
pub struct ImgResult {
    /// Small image.
    pub thumbnail: String,
    pub image: String,

    pub title: String,

    /// Page with the image.
    pub site_url: String,
    pub site_domain: String,
    pub favicon: String,
}
/// Product card result.
#[derive(Serialize)]
pub struct WebScrollResult {
    pub url: String,
    pub domain: String,
    pub image: String,
    pub favicon: String,
    pub title: String,
    pub price: String,
}
// Index documents
/// [QueryIntent::Unknown][crate::QueryIntent::Unknown] as u8, for documents saved before intent existed.
fn default_unknown_intent() -> u8 {
    5
}
/// One indexed page, stored as zstd compressed JSON in meta storage.
///
/// Key is [url_to_id] of `url`.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct WebDocument {
    pub url: String,

    /// Max 60 characters.
    pub title: String,
    /// Max 160 characters.
    pub description: String,
    /// First 500 characters of page text.
    pub content: String,
    pub favicon: String,
    pub image: String,
    /// Meta keywords.
    pub keywords: String,

    /// True if page is NSFW.
    pub safe_s: bool,
    /// ISO 639-1 language code.
    pub lang: String,
    /// Country code of server.
    pub loc: String,

    /// Html blob id.
    pub html: String,

    /// Not counted yet.
    pub impressions: u32,
    /// Not counted yet.
    pub clicks: u32,
    /// Flesch Reading Ease and text to image ratio.
    pub confidence: f32,
    /// Text effort.
    pub effort: f32,
    /// Quality score.
    pub qna: f32,
    /// Fourth crawler page score.
    pub sts: f32,

    /// Loading time in seconds.
    pub load: f64,
    /// Date of crawling.
    pub date: i64,

    /// Page intent, [QueryIntent][crate::QueryIntent] as u8.
    #[serde(default = "default_unknown_intent")]
    pub intent: u8,

    /// Page has mobile viewport.
    #[serde(default)]
    pub is_mobile: bool,
    /// Page has at least 500 words.
    #[serde(default)]
    pub has_500_words: bool,

    // Dynamic data
    /// Score during search, not stored.
    #[serde(default)]
    pub search_score: f32,
    /// Search engines that found it during search, not stored.
    #[serde(default)]
    pub source: String,
}

/// Paths being written, see [crate::acquire_file_lock].
pub struct FileLocks {
    /// Locked paths.
    pub set: Mutex<DashSet<String>>,
    /// Wakes threads waiting for a path.
    pub condvar: Condvar,
}

/*
  Paths
*/
// Frontend
/// CSS, JS, images and fonts.
pub const STATIC_DIR: &str = "frontend/static";
/// Handlebars templates.
pub const TEMPLATES_DIR: &str = "frontend/templates";
/// Blog post templates.
pub const BLOG_POSTS_DIR: &str = "frontend/templates/blog/post";
/// Built MkDocs and API docs, served on '/docs'.
pub const DOCS_DIR: &str = "frontend/site";

// Data
/// BGE reranker ONNX model.
pub const BGE_MODEL: &str = "backend/data/bge/model.onnx";
/// Multilingual Mini2026-11-24 ONNX model for query and page vectors.
pub const EMBED_MODEL: &str = "backend/data/paraphrase-multilingual-MiniLM-L12-v2_O3.onnx";

// Runtime
/// Node settings, see [crate::set_up].
pub const CONFIG_FILE: &str = "runtime/config/settings.conf";
/// Iroh secret key of this node.
pub const IROH_SECRET_FILE: &str = "runtime/config/iroh/iroh_secret.bin";
/// Salt of anonymous analytics, changes every day.
pub const DAILY_SALT_FILE: &str = "runtime/config/analytics_daily_salt.txt";
/// Progress of index updates.
pub const INDEX_UPDATES_FILE: &str = "runtime/config/index_updates.json";
/// zstd dictionary of meta storage. Can be changed with `PRIECO_ZSTD_DICT`.
pub const ZSTD_DICT: &str = "runtime/prieco_zstd.dict";
/// When this file exists, background work stops.
pub const STOP_FILE: &str = "runtime/stop.txt";
/// When this file exists, inserter doesn't merge after insertion.
pub const SKIP_MERGE_FILE: &str = "runtime/dont_merge.txt";
/// When this file exists, ranking weights are reloaded from [WEIGHTS_JSON].
pub const WEIGHTS_READY: &str = "runtime/weights.ready";
/// Hand ranking weights.
pub const WEIGHTS_JSON: &str = "runtime/weights.json";
/// Service worker cache version.
pub const CACHE_VERSION_FILE: &str = "runtime/cache_version.txt";

// Storage
/// Tantivy index.
pub const DEFAULT_TANTIVY: &str = "runtime/idx/tantivy";
/// IVF vector buckets.
pub const DEFAULT_VECTORS: &str = "runtime/idx/vectors";

/// Meta storage.
pub const DEFAULT_META: &str = "runtime/idx/meta";
/// Blob storage.
pub const DEFAULT_BLOB: &str = "runtime/idx/blob";

// Pagerank
/// PageRank url id → node id map.
pub const ID_MAP_FILE: &str = "runtime/pagerank/id_map.bin";
/// Computed PageRank scores.
pub const FINAL_SCORES: &str = "runtime/pagerank/pageranks.bin";

/// Cached image search results.
pub const IMG_CACHE_DIR: &str = "runtime/cache/img/bing";

/*
  Inserter
*/
// Insterter
/// Bytes of page id in vector records.
pub const ID_SIZE: usize = 8;
/// Dimensions of page and query vectors.
pub const VECTOR_DIM: usize = 384;
/// Bytes of one vector record: id + f32 vector.
pub const RECORD_SIZE: usize = ID_SIZE + (VECTOR_DIM * 4);

// Blob storage
/// First hash seed of blob ids.
pub const SEARCHED_K1: u64 = 0xC70F6907A1C9566B;
/// Second hash seed of blob ids.
pub const SEARCHED_K2: u64 = 0x85E4C66FC71D33EF;
