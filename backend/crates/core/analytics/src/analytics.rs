//! # Analytics (AI generated!!!)
//!
//! [ANALYTICS], anonymous daily counters, see [AnalyticsDb]. Latency per [Stage].
//! Unique visitors are HyperLogLog sketches, see [hll_estimate].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-31

/*
  Import system libraries
*/
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::fs::write;
use std::hash::{Hash, Hasher};
use std::str::from_utf8;
use std::sync::atomic::{AtomicI64, Ordering};

/*
  Import external libraries
*/
use fjall::{Database as FJALL_DATABASE, Keyspace};
use once_cell::sync::Lazy;
use parking_lot::{Mutex, RwLock};
use rand::TryRng;
use time::macros::format_description;
use time::{Date, Duration, OffsetDateTime};
use twox_hash::XxHash3_64;

/*
  Import own libraries
*/
use prieco_core_base::{
    DAILY_SALT_FILE, get_datetime, read_file,
    work::{WORK_KINDS, Work},
};
use prieco_core_meta::PRIECO_META;

/*
  Analytics (only PriEco purely vibe coded part)
  They don't matter enough, and AI can do a good job in this
*/
/// Anonymous analytics of this node.
pub static ANALYTICS: Lazy<AnalyticsDb> = Lazy::new(|| {
    let date = OffsetDateTime::now_utc().date();

    AnalyticsDb {
        db: PRIECO_META.meta_db.clone(),
        ks: PRIECO_META.analytics_ks.clone(),

        salt: RwLock::new((date, generate_analytics_salt(date))),

        pending: Mutex::new(HashMap::new()),
        pending_hll: Mutex::new(HashMap::new()),
        flush_lock: Mutex::new(()),
        last_flush: AtomicI64::new(OffsetDateTime::now_utc().unix_timestamp()),

        inc_lock: Mutex::new(()),
    }
});

/*
  Latency stages
*/
/// Measured part of search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Whole run_core_search (concurrent engines + fetch + sort)
    Core,
    /// Tantivy full text search
    Fts,
    /// Vector / IVF search
    Vector,
    /// Direct domain lookup
    Dir,
    /// Document fetch from the KV store
    Fetch,
    /// Reranker on the top results
    Rerank,
    /// Handling an inbound federated query from a peer
    PeerServe,
    /// Round trip of an outbound federated query
    PeerRtt,
}

impl Stage {
    /// All stages, in showing order.
    pub const ALL: [Stage; 8] = [
        Stage::Core,
        Stage::Fts,
        Stage::Vector,
        Stage::Dir,
        Stage::Fetch,
        Stage::Rerank,
        Stage::PeerServe,
        Stage::PeerRtt,
    ];

    /// Key used in storage.
    pub fn key(self) -> &'static str {
        match self {
            Stage::Core => "core",
            Stage::Fts => "fts",
            Stage::Vector => "ivf",
            Stage::Dir => "dir",
            Stage::Fetch => "fetch",
            Stage::Rerank => "rerank",
            Stage::PeerServe => "peer_serve",
            Stage::PeerRtt => "peer_rtt",
        }
    }

    /// Name for stats page.
    pub fn label(self) -> &'static str {
        match self {
            Stage::Core => "End to end",
            Stage::Fts => "Full text",
            Stage::Vector => "Vector",
            Stage::Dir => "Direct lookup",
            Stage::Fetch => "Doc fetch",
            Stage::Rerank => "Reranker",
            Stage::PeerServe => "Peer serve",
            Stage::PeerRtt => "Peer round trip",
        }
    }

    /// Description for stats page.
    pub fn desc(self) -> &'static str {
        match self {
            Stage::Core => "All engines, fetch and sort",
            Stage::Fts => "Tantivy search",
            Stage::Vector => "IVF centroid search",
            Stage::Dir => "Domain guess lookup",
            Stage::Fetch => "Metadata read from storage",
            Stage::Rerank => "BGE scoring of the top results",
            Stage::PeerServe => "Answering other nodes",
            Stage::PeerRtt => "Asking other nodes",
        }
    }
}

/*
  Log-scale histogram: 16 buckets per e-fold -> ~6.5% relative error on every percentile.
  Bucket b covers [e^(b/16), e^((b+1)/16)) microseconds.
*/
/// Buckets per e-fold of latency histogram, ~6.5% error.
const LAT_RES: f64 = 16.0;
/// Last bucket.
const LAT_MAX_BUCKET: u16 = 400;

/// Histogram bucket of latency in microseconds.
fn lat_bucket(micros: u64) -> u16 {
    ((micros.max(1) as f64).ln() * LAT_RES)
        .floor()
        .min(LAT_MAX_BUCKET as f64) as u16
}

/// Geometric middle of a bucket, in milliseconds
pub fn lat_bucket_ms(bucket: u16) -> f64 {
    (((bucket as f64) + 0.5) / LAT_RES).exp() / 1000.0
}

/// Percentiles in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct LatencySummary {
    /// Samples.
    pub count: u64,
    /// Median.
    pub p50: f64,
    /// 95th percentile.
    pub p95: f64,
    /// 99th percentile.
    pub p99: f64,
}

/// Percentile `q` (0..1) of histogram in ms, nearest rank. 0 when empty.
pub fn percentile(hist: &BTreeMap<u16, u64>, q: f64) -> f64 {
    let total: u64 = hist.values().sum();
    if total == 0 {
        return 0.0;
    }

    // Nearest-rank method
    let rank = ((q * total as f64).ceil() as u64).clamp(1, total);
    let mut cumulative = 0u64;

    for (bucket, count) in hist {
        cumulative += count;
        if cumulative >= rank {
            return lat_bucket_ms(*bucket);
        }
    }

    hist.keys()
        .next_back()
        .map(|b| lat_bucket_ms(*b))
        .unwrap_or(0.0)
}

/// [LatencySummary] of histogram.
pub fn summarize(hist: &BTreeMap<u16, u64>) -> LatencySummary {
    LatencySummary {
        count: hist.values().sum(),
        p50: percentile(hist, 0.50),
        p95: percentile(hist, 0.95),
        p99: percentile(hist, 0.99),
    }
}

/// Parts of user agents of bots, monitors, scripts and link previews, lowercase.
const BOT_MARKERS: [&str; 15] = [
    "bot/",
    "bot;",
    "bot-",
    "crawl",
    "spider",
    "slurp",
    "headless",
    "lighthouse",
    "preview",
    "monitor",
    "http",
    "compatible;",
    "python",
    "curl",
    "wget",
];

/// Is `user_agent` a real browser: 'Mozilla/5.0 (...)' with Firefox or Safari engine token, no bot marker.
pub fn real_browser(user_agent: &str) -> bool {
    if !user_agent.starts_with("Mozilla/5.0 (")
        || !(user_agent.contains("Firefox/") || user_agent.contains("Safari/"))
    {
        return false;
    }

    let lower = user_agent.to_lowercase();
    !BOT_MARKERS.iter().any(|marker| lower.contains(marker))
}

/*
  HyperLogLog: distinct counts without storing who was counted.
  Register = first p hash bits, rank = leading zeros of the rest + 1, register keeps the highest rank.
*/
/// Precision of visitor, searcher and worker sketches: 2^14 registers (16 KB), ~0.8% standard error.
const HLL_P: u32 = 14;
/// Precision of country sketches: 2^10 registers (1 KB), ~3% standard error.
const HLL_P_COUNTRY: u32 = 10;

/// Adds `hash` to sketch `regs`, length must be a power of two.
pub fn hll_insert(regs: &mut [u8], hash: u64) {
    let p = regs.len().trailing_zeros();
    let idx = (hash >> (64 - p)) as usize;
    let rank = ((hash << p).leading_zeros().min(64 - p) + 1) as u8;
    regs[idx] = regs[idx].max(rank);
}

/// Distinct count of sketch `regs`, 0 when empty or invalid.
///
/// Ertl's improved estimator (arXiv:1702.01284), no bias correction tables needed.
pub fn hll_estimate(regs: &[u8]) -> u64 {
    if regs.len() < 2 || !regs.len().is_power_of_two() {
        return 0;
    }
    let m = regs.len() as f64;
    let q = (64 - regs.len().trailing_zeros()) as usize;

    let mut hist = vec![0u32; q + 2];
    for r in regs {
        hist[(*r as usize).min(q + 1)] += 1;
    }

    let mut z = m * hll_tau(1.0 - hist[q + 1] as f64 / m);
    for k in (1..=q).rev() {
        z = 0.5 * (z + hist[k] as f64);
    }
    z += m * hll_sigma(hist[0] as f64 / m);

    (m * m / (2.0 * std::f64::consts::LN_2) / z).round() as u64
}

/// Sigma function of [hll_estimate].
fn hll_sigma(x: f64) -> f64 {
    if x == 1.0 {
        return f64::INFINITY;
    }
    let (mut x, mut y, mut z) = (x, 1.0, x);
    loop {
        x *= x;
        let prev = z;
        z += x * y;
        y += y;
        if z == prev {
            return z;
        }
    }
}

/// Tau function of [hll_estimate].
fn hll_tau(x: f64) -> f64 {
    if x == 0.0 || x == 1.0 {
        return 0.0;
    }
    let (mut x, mut y, mut z) = (x, 1.0, 1.0 - x);
    loop {
        x = x.sqrt();
        let prev = z;
        y *= 0.5;
        z -= (1.0 - x).powi(2) * y;
        if z == prev {
            return z / 3.0;
        }
    }
}

/*
  Work per search: same log histogram as latency, bucket 0 holds zeros.
*/
/// [Work] kinds kept for every search of the official index.
pub const SEARCH_WORK: [Work; 7] = [
    Work::CpuNs,
    Work::GpuNs,
    Work::ReadBytes,
    Work::AllocBytes,
    Work::EmbedTokens,
    Work::RerankTokens,
    Work::IvfVectors,
];

/// Histogram bucket of a work amount, 0 only for 0.
fn work_bucket(amount: u64) -> u16 {
    if amount == 0 {
        0
    } else {
        lat_bucket(amount) + 1
    }
}

/// Geometric middle of a work bucket, in the unit of its [Work].
fn work_bucket_value(bucket: u16) -> f64 {
    if bucket == 0 {
        0.0
    } else {
        lat_bucket_ms(bucket - 1) * 1000.0
    }
}

/// Work of one kind per search, in the unit of its [Work].
#[derive(Clone, Copy, Debug, Default)]
pub struct WorkSummary {
    /// Searches.
    pub count: u64,
    /// Average.
    pub avg: f64,
    /// Median.
    pub p50: f64,
    /// 95th percentile.
    pub p95: f64,
    /// 99th percentile.
    pub p99: f64,
}

/// Daily counters in the analytics keyspace.
///
/// No IPs or user agents are stored. Unique visitors, searchers and workers are a salted
/// hash added to a daily HyperLogLog sketch, no list of who was counted is kept.
/// The salt changes every day. Everything older than 30 days is removed.
pub struct AnalyticsDb {
    /// Meta database.
    db: FJALL_DATABASE,
    /// Analytics keyspace.
    ks: Keyspace,
    /// Salt of today.
    salt: RwLock<(Date, [u8; 32])>,

    /// Buffered counter increments.
    pending: Mutex<HashMap<String, u64>>,
    /// Buffered sketch updates.
    pending_hll: Mutex<HashMap<String, Vec<u8>>>,
    /// One flush at a time.
    flush_lock: Mutex<()>,
    /// Unix time of last flush.
    last_flush: AtomicI64,

    /// One direct increment at a time.
    inc_lock: Mutex<()>,
}

impl AnalyticsDb {
    // Write
    /// Counts one search.
    pub fn record_query(&self) {
        self.inc(&format!("queries:{}", self.today()), 1);
    }

    /// Counts a page view and, once per day, a unique visitor and their country.
    ///
    /// Only for a [real browser][is_real_browser].
    ///
    /// # Arguments
    ///
    /// * `ip` - Visitor IP, only hashed.
    /// * `user_agent` - Only hashed.
    /// * `entity_id` - Counted thing, visitor is unique per entity.
    /// * `country_code` - Country from settings, 'all' is skipped.
    ///
    /// # Panics
    ///
    /// If write fails.
    pub fn record_visitor(
        &self,
        ip: &str,
        user_agent: &str,
        entity_id: &str,
        country_code: Option<&str>,
    ) {
        if !real_browser(user_agent) {
            return;
        }

        let date = self.today();
        self.inc(&format!("pageviews:{}", date), 1);

        let hash = self.visitor_hash(ip, user_agent, entity_id, date);
        self.hll_add("visitors", hash);

        if let Some(cc) = country_code
            && cc != "all"
        {
            self.hll_add(&format!("country:{}", cc.to_lowercase()), hash);
        }
    }

    /// Counts a visitor that searched, once per day.
    ///
    /// Only for a [real browser][is_real_browser].
    ///
    /// # Arguments
    ///
    /// * `ip` - Visitor IP, only hashed.
    /// * `user_agent` - Only hashed.
    pub fn record_searcher(&self, ip: &str, user_agent: &str) {
        if !real_browser(user_agent) {
            return;
        }

        let hash = self.visitor_hash(ip, user_agent, "search", self.today());
        self.hll_add("searchers", hash);
    }

    /// Counts one API request.
    pub fn record_api_request(&self) {
        let date = self.today();
        let mut batch = self.db.batch();
        let total_key = format!("api:total:{}", date);
        batch.insert(
            &self.ks,
            total_key.as_bytes(),
            (self.get_u64(&total_key) + 1).to_le_bytes(),
        );
        batch.commit().expect("API request tracking write failed");
    }

    /// Counts one CSE search and, once per day, its searcher. Kept apart from PriEco searches.
    ///
    /// Searchers only for a [real browser][is_real_browser].
    ///
    /// # Arguments
    ///
    /// * `ip` - Visitor IP, only hashed.
    /// * `user_agent` - Only hashed.
    pub fn record_cse_query(&self, ip: &str, user_agent: &str) {
        self.count("cse_queries");

        if !real_browser(user_agent) {
            return;
        }

        let hash = self.visitor_hash(ip, user_agent, "cse_search", self.today());
        self.hll_add("cse_searchers", hash);
    }

    /// Counts a CSE page view, once per day a unique CSE visitor and the site as active.
    ///
    /// Only for a [real browser][is_real_browser].
    ///
    /// # Arguments
    ///
    /// * `ip` - Visitor IP, only hashed.
    /// * `user_agent` - Only hashed.
    /// * `slug` - CSE site.
    pub fn record_cse_visitor(&self, ip: &str, user_agent: &str, slug: &str) {
        if !real_browser(user_agent) {
            return;
        }

        let date = self.today();
        self.count("cse_pageviews");

        let hash = self.visitor_hash(ip, user_agent, "cse", date);
        self.hll_add("cse_visitors", hash);

        let site_hash = self.visitor_hash("", "", slug, date);
        self.hll_add("cse_sites", site_hash);
    }

    /// Record one latency sample. Cheap: one mutex + hashmap increment.
    pub fn record_latency(&self, stage: Stage, elapsed: std::time::Duration) {
        let key = format!(
            "lat:{}:{}:{:03}",
            self.today(),
            stage.key(),
            lat_bucket(elapsed.as_micros() as u64)
        );
        *self.pending.lock().entry(key).or_insert(0) += 1;
        self.maybe_flush();
    }

    /// Records the work of one search, `work` in [Work::ALL] order. Buffered.
    pub fn record_work(&self, work: &[u64; WORK_KINDS]) {
        let date = self.today();
        {
            let mut pending = self.pending.lock();
            for kind in SEARCH_WORK {
                let amount = work[kind as usize];
                *pending
                    .entry(format!(
                        "work:{}:{}:{:03}",
                        date,
                        kind.key(),
                        work_bucket(amount)
                    ))
                    .or_insert(0) += 1;
                *pending
                    .entry(format!("ctr:{}:work_sum_{}", date, kind.key()))
                    .or_insert(0) += amount;
            }
            *pending
                .entry(format!("ctr:{}:work_searches", date))
                .or_insert(0) += 1;
        }
        self.maybe_flush();
    }

    /// Generic daily counter, e.g. count("p2p_served")
    pub fn count(&self, name: &str) {
        self.count_by(name, 1);
    }

    /// Adds `n` to daily counter `name`. Buffered.
    pub fn count_by(&self, name: &str, n: u64) {
        if n == 0 {
            return;
        }
        let key = format!("ctr:{}:{}", self.today(), name);
        *self.pending.lock().entry(key).or_insert(0) += n;
        self.maybe_flush();
    }

    /// One mini crawler batch was accepted by the main crawler.
    /// Unique contributors are counted with the same daily salted sketch as visitors.
    pub fn record_worker_batch(&self, ip: &str, pages: u64, bytes: u64) {
        self.count("worker_batches");
        self.count_by("worker_pages", pages);
        self.count_by("worker_bytes", bytes);

        let hash = self.visitor_hash(ip, "mini-crawler", "worker", self.today());
        self.hll_add("workers", hash);
    }

    // Read
    /// Searches per day, oldest first.
    pub fn daily_queries(&self, days: u32) -> Vec<(String, u64)> {
        let today = self.today();
        (0..days)
            .rev()
            .map(|i| {
                let date = today - Duration::days(i as i64);
                (date.to_string(), self.get_u64(&format!("queries:{}", date)))
            })
            .collect()
    }

    /// Unique visitors per day, oldest first.
    pub fn daily_visitors(&self, days: u32) -> Vec<(String, u64)> {
        self.flush();
        let today = self.today();
        (0..days)
            .rev()
            .map(|i| {
                let date = today - Duration::days(i as i64);
                (date.to_string(), self.visitors_on(date))
            })
            .collect()
    }

    /// (visitors today, visitors yesterday, page views today, page views yesterday).
    pub fn visitor_stats(&self) -> (u64, u64, u64, u64) {
        self.flush();
        let today = self.today();
        let yesterday = today - Duration::days(1);
        (
            self.visitors_on(today),
            self.visitors_on(yesterday),
            self.get_u64(&format!("pageviews:{}", today)),
            self.get_u64(&format!("pageviews:{}", yesterday)),
        )
    }

    /// Visitors per country today, most first.
    pub fn top_countries(&self) -> Vec<(String, u64)> {
        self.flush();
        let prefix = format!("hll:{}:country:", self.today());
        let mut results: Vec<(String, u64)> = self
            .ks
            .prefix(prefix.as_bytes())
            .filter_map(|item| {
                let (k, v) = match item.into_inner() {
                    Ok(kv) => kv,
                    Err(_) => return None,
                };

                let key_str = std::str::from_utf8(&k).ok()?;

                if !key_str.starts_with(&prefix) {
                    return None;
                }

                let cc = key_str.rsplit(':').next()?.to_string();
                Some((cc, hll_estimate(&v)))
            })
            .collect();
        results.sort_by_key(|a| Reverse(a.1));
        results
    }

    /// API requests per day, oldest first.
    pub fn daily_api_requests(&self, days: u32) -> Vec<(String, u64)> {
        let today = self.today();
        (0..days)
            .rev()
            .map(|i| {
                let date = today - Duration::days(i as i64);
                (
                    date.to_string(),
                    self.get_u64(&format!("api:{}:{}", "total", date)),
                )
            })
            .collect()
    }

    /// (API requests today, yesterday).
    pub fn api_stats_today_yesterday(&self) -> (u64, u64) {
        let today = self.today();
        let yesterday = today - Duration::days(1);
        (
            self.get_u64(&format!("api:total:{}", today)),
            self.get_u64(&format!("api:total:{}", yesterday)),
        )
    }

    /// Daily values of a generic counter, oldest first (last item = today)
    pub fn counter_series(&self, name: &str, days: u32) -> Vec<(String, u64)> {
        self.flush();
        let today = self.today();
        (0..days)
            .rev()
            .map(|i| {
                let date = today - Duration::days(i as i64);
                (
                    date.to_string(),
                    self.get_u64(&format!("ctr:{}:{}", date, name)),
                )
            })
            .collect()
    }

    /// Daily distinct counts of a sketch, e.g. "searchers", oldest first (last item = today)
    pub fn unique_series(&self, name: &str, days: u32) -> Vec<(String, u64)> {
        self.flush();
        let today = self.today();
        (0..days)
            .rev()
            .map(|i| {
                let date = today - Duration::days(i as i64);
                (date.to_string(), self.unique_on(name, date).unwrap_or(0))
            })
            .collect()
    }

    /// [WorkSummary] of `kind` over the last `days` days (1 = today only).
    pub fn work_summary(&self, kind: Work, days: u32) -> WorkSummary {
        self.flush();
        let today = self.today();
        let mut hist: BTreeMap<u16, u64> = BTreeMap::new();
        let (mut sum, mut searches) = (0u64, 0u64);

        for i in 0..days {
            let date = today - Duration::days(i as i64);
            sum += self.get_u64(&format!("ctr:{}:work_sum_{}", date, kind.key()));
            searches += self.get_u64(&format!("ctr:{}:work_searches", date));

            let prefix = format!("work:{}:{}:", date, kind.key());
            for item in self.ks.prefix(prefix.as_bytes()) {
                let Ok((k, v)) = item.into_inner() else {
                    continue;
                };
                let Some(bucket) = std::str::from_utf8(&k)
                    .ok()
                    .and_then(|s| s.rsplit(':').next())
                    .and_then(|s| s.parse::<u16>().ok())
                else {
                    continue;
                };
                *hist.entry(bucket).or_insert(0) +=
                    u64::from_le_bytes((&v[..]).try_into().unwrap_or([0; 8]));
            }
        }

        let count: u64 = hist.values().sum();
        let pick = |q: f64| -> f64 {
            if count == 0 {
                return 0.0;
            }
            let rank = ((q * count as f64).ceil() as u64).clamp(1, count);
            let mut cumulative = 0u64;
            for (bucket, n) in &hist {
                cumulative += n;
                if cumulative >= rank {
                    return work_bucket_value(*bucket);
                }
            }
            0.0
        };

        WorkSummary {
            count,
            avg: if searches == 0 {
                0.0
            } else {
                sum as f64 / searches as f64
            },
            p50: pick(0.50),
            p95: pick(0.95),
            p99: pick(0.99),
        }
    }

    /// Merged histogram of the last `days` days (1 = today only)
    pub fn latency_hist(&self, stage: Stage, days: u32) -> BTreeMap<u16, u64> {
        self.flush();
        let today = self.today();
        let mut merged: BTreeMap<u16, u64> = BTreeMap::new();

        for i in 0..days {
            let date = today - Duration::days(i as i64);
            for (bucket, count) in self.day_hist(date, stage) {
                *merged.entry(bucket).or_insert(0) += count;
            }
        }

        merged
    }

    /// [LatencySummary] of last `days` days.
    pub fn latency_summary(&self, stage: Stage, days: u32) -> LatencySummary {
        summarize(&self.latency_hist(stage, days))
    }

    /// Per-day percentiles, oldest first
    pub fn latency_daily(&self, stage: Stage, days: u32) -> Vec<(String, LatencySummary)> {
        self.flush();
        let today = self.today();
        (0..days)
            .rev()
            .map(|i| {
                let date = today - Duration::days(i as i64);
                (date.to_string(), summarize(&self.day_hist(date, stage)))
            })
            .collect()
    }

    // Purge
    /// Removes counters older than 30 days.
    ///
    /// # Panics
    ///
    /// If write fails.
    pub fn purge_expired(&self) {
        let cutoff = self.today() - Duration::days(30);
        let mut batch = self.db.batch();
        for prefix in [
            "queries:",
            "visitors:",
            "pageviews:",
            "country:",
            "seen:",
            "api:",
            "lat:",
            "ctr:",
            "wseen:",
            "qseen:",
            "hll:",
            "work:",
        ] {
            let legacy = matches!(prefix, "seen:" | "wseen:" | "qseen:");
            for item in self.ks.prefix(prefix.as_bytes()) {
                let k = match item.key() {
                    Ok(i) => i,
                    Err(_) => continue,
                };
                if legacy {
                    batch.remove(&self.ks, k);
                    continue;
                }
                let Ok(key_str) = std::str::from_utf8(&k) else {
                    continue;
                };

                // The date is not always the first segment ("api:total:2026-01-01"),
                // so take the first segment that parses as a date.
                let date = key_str[prefix.len()..].split(':').find_map(|part| {
                    Date::parse(part, format_description!("[year]-[month]-[day]")).ok()
                });

                if let Some(date) = date
                    && date < cutoff
                {
                    batch.remove(&self.ks, k);
                }
            }
        }
        batch.commit().expect("Analytics purge failed");
    }

    /// Purges now and every midnight UTC. Never returns.
    pub async fn background_purge_task(&self) {
        self.purge_expired();
        loop {
            let now = OffsetDateTime::now_utc();
            let secs_until_midnight = {
                let tomorrow = (now.date() + Duration::days(1)).midnight().assume_utc();
                (tomorrow - now).whole_seconds().max(0) as u64
            };
            tokio::time::sleep(tokio::time::Duration::from_secs(secs_until_midnight)).await;
            self.purge_expired();
        }
    }

    // Buffered writes
    /// Write all buffered increments to the database. Safe to call from anywhere, any time.
    pub fn flush(&self) {
        let _guard = self.flush_lock.lock();

        let drained: HashMap<String, u64> = std::mem::take(&mut *self.pending.lock());
        let drained_hll: HashMap<String, Vec<u8>> = std::mem::take(&mut *self.pending_hll.lock());
        self.last_flush.store(
            OffsetDateTime::now_utc().unix_timestamp(),
            Ordering::Relaxed,
        );

        if drained.is_empty() && drained_hll.is_empty() {
            return;
        }

        let mut batch = self.db.batch();
        for (key, delta) in drained {
            batch.insert(
                &self.ks,
                key.as_bytes(),
                (self.get_u64(&key) + delta).to_le_bytes(),
            );
        }
        for (key, mut regs) in drained_hll {
            if let Some(stored) = self.ks.get(key.as_bytes()).ok().flatten()
                && stored.len() == regs.len()
            {
                for (r, s) in regs.iter_mut().zip(stored.iter()) {
                    *r = (*r).max(*s);
                }
            }
            batch.insert(&self.ks, key.as_bytes(), regs);
        }

        if let Err(e) = batch.commit() {
            eprintln!("{} Analytics flush failed: {}", get_datetime(), e);
        }
    }

    /// Flushes when last flush is 30s old.
    fn maybe_flush(&self) {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let last = self.last_flush.load(Ordering::Relaxed);

        if now - last >= 30
            && self
                .last_flush
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            self.flush();
        }
    }

    /// Latency histogram of one day.
    fn day_hist(&self, date: Date, stage: Stage) -> BTreeMap<u16, u64> {
        let prefix = format!("lat:{}:{}:", date, stage.key());
        let mut hist = BTreeMap::new();

        for item in self.ks.prefix(prefix.as_bytes()) {
            let Ok((k, v)) = item.into_inner() else {
                continue;
            };
            let Some(bucket) = std::str::from_utf8(&k)
                .ok()
                .and_then(|s| s.rsplit(':').next())
                .and_then(|s| s.parse::<u16>().ok())
            else {
                continue;
            };
            let count = u64::from_le_bytes((&v[..]).try_into().unwrap_or([0; 8]));
            hist.insert(bucket, count);
        }

        hist
    }

    // Helpers
    /// Today in UTC.
    fn today(&self) -> Date {
        OffsetDateTime::now_utc().date()
    }

    /// Counter value, 0 when missing.
    fn get_u64(&self, key: &str) -> u64 {
        self.ks
            .get(key.as_bytes())
            .ok()
            .flatten()
            .map(|v| u64::from_le_bytes((&v[..]).try_into().unwrap_or([0; 8])))
            .unwrap_or(0)
    }

    /// Adds to counter directly, without buffer.
    ///
    /// # Panics
    ///
    /// If write fails.
    fn inc(&self, key: &str, delta: u64) {
        let _guard = self.inc_lock.lock();
        let current = self.get_u64(key);
        self.ks
            .insert(key.as_bytes(), current.saturating_add(delta).to_le_bytes())
            .expect("Analytics write failed");
    }

    /// Salt of `today`, new one when day changed.
    fn get_daily_salt(&self, today: Date) -> [u8; 32] {
        {
            let guard = self.salt.read();
            if guard.0 == today {
                return guard.1;
            }
        }

        let mut guard = self.salt.write();

        if guard.0 == today {
            return guard.1;
        }

        let new_salt = generate_analytics_salt(today);

        *guard = (today, new_salt);

        new_salt
    }

    /// Adds `hash` to today's sketch `name`. Buffered.
    fn hll_add(&self, name: &str, hash: u64) {
        let p = if name.starts_with("country:") {
            HLL_P_COUNTRY
        } else {
            HLL_P
        };
        let key = format!("hll:{}:{}", self.today(), name);
        hll_insert(
            self.pending_hll
                .lock()
                .entry(key)
                .or_insert_with(|| vec![0; 1 << p]),
            hash,
        );
        self.maybe_flush();
    }

    /// Distinct count of sketch `name` on `date`, `None` when there is no sketch.
    fn unique_on(&self, name: &str, date: Date) -> Option<u64> {
        self.ks
            .get(format!("hll:{}:{}", date, name).as_bytes())
            .ok()
            .flatten()
            .map(|v| hll_estimate(&v))
    }

    /// Unique visitors on `date`, old 'visitors:' counter for days before sketches.
    fn visitors_on(&self, date: Date) -> u64 {
        self.unique_on("visitors", date)
            .unwrap_or_else(|| self.get_u64(&format!("visitors:{}", date)))
    }

    /// Hash of salt, IP, user agent, date and entity.
    fn visitor_hash(&self, ip: &str, user_agent: &str, entity_id: &str, date: Date) -> u64 {
        let mut hasher = XxHash3_64::default();
        self.get_daily_salt(date).hash(&mut hasher);
        ip.hash(&mut hasher);
        user_agent.hash(&mut hasher);
        date.to_string().hash(&mut hasher);
        entity_id.hash(&mut hasher);
        hasher.finish()
    }
}

/// Salt of `date` from [prieco_core_base::DAILY_SALT_FILE], new random one if the file is from a different day.
///
/// # Panics
///
/// If the file can't be written.
fn generate_analytics_salt(date: Date) -> [u8; 32] {
    let data = read_file(DAILY_SALT_FILE);

    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() == 2 && parts[0] == date.to_string() {
        let mut salt = [0u8; 32];
        let mut valid = true;

        for (i, chunk) in parts[1].as_bytes().chunks(2).enumerate() {
            if i >= 32 {
                break;
            }

            if let Ok(str_chunk) = from_utf8(chunk) {
                if let Ok(byte) = u8::from_str_radix(str_chunk, 16) {
                    salt[i] = byte;
                } else {
                    valid = false;
                }
            } else {
                valid = false;
            }
        }

        if valid {
            return salt;
        }
    }

    // Generate new salt
    let mut new_salt = [0u8; 32];
    rand::rng().try_fill_bytes(&mut new_salt);

    let salt_hex: String = new_salt.iter().map(|b| format!("{:02x}", b)).collect();
    let content = format!("{}:{}", date, salt_hex);

    write(DAILY_SALT_FILE, content).expect("Failed to write daily salt file");

    new_salt
}
