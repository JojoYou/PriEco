//! # Discovery Search
//!
//! Runs in the background, sends result URLs to the crawler. Users never wait for it.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-06-27
//! * Last Modified: 2026-12-18
//!
//! ## Planned Improvements
//!
//! - [ ] None

use std::time::Duration;

use prieco_core_base::{CLIENT, WebDocument, favicon_url};
use serde::Deserialize;

/// Discovery API response.
#[derive(Deserialize)]
struct DiscoveryResponse {
    results: Vec<DiscoveryResult>,
}

/// One discovery result.
#[derive(Deserialize)]
struct DiscoveryResult {
    url: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
}

/// Runs discovery and sends every result URL to the crawler.
///
/// # Arguments
///
/// * `query` - User query.
///
/// # Returns
///
/// Discovery results in their order, empty on error or after 5 s.
pub async fn discover(query: &str) -> Vec<WebDocument> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }

    let url = format!("https://puri.li/api/search?q={}", urlencoding::encode(q));
    let Ok(res) = CLIENT
        .get(&url)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    else {
        return Vec::new();
    };
    let Ok(body) = res.text().await else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<DiscoveryResponse>(&body) else {
        return Vec::new();
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let docs: Vec<WebDocument> = parsed
        .results
        .into_iter()
        .filter(|r| r.url.starts_with("http"))
        .map(|r| WebDocument {
            favicon: favicon_url(&r.url),
            url: r.url,
            title: r.title,
            description: r.description,
            content: String::new(),
            image: String::new(),
            keywords: String::new(),
            safe_s: false,
            html: String::new(),
            lang: String::new(),
            loc: String::new(),
            impressions: 0,
            clicks: 0,
            confidence: 1.0,
            effort: 0.0,
            qna: 0.0,
            sts: 0.0,
            load: 0.0,
            date: now,
            has_500_words: false,
            intent: 5,
            is_mobile: false,
            search_score: 0.0,
            source: String::new(),
        })
        .collect();

    println!("Discovery found {} URLs for '{}'", docs.len(), q);

    if !docs.is_empty() {
        let links: Vec<String> = docs.iter().map(|d| d.url.clone()).collect();
        tokio::spawn(async move {
            let payload = serde_json::json!({
                "page_url": "discovery",
                "links": links
            });
            if let Err(e) = CLIENT
                .post("http://0.0.0.0:8090/user-submission")
                .json(&payload)
                .send()
                .await
            {
                println!("Failed to batch send discovery to crawler queue: {}", e);
            }
        });
    }

    docs
}
