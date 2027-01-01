//! # Goggle Fetch
//!
//! Downloads goggles and keeps them up to date.
//!
//! ## Architecture
//!
//! 1. [**Fetch**:][fetch_and_store] Text is [downloaded][download], [checked and stored][store_goggle].
//!     * Built-in goggle URL returns the built-in goggle.
//! 2. [**Refresh**:][refresh_stale_goggles] Goggles older than a day are downloaded and checked again.
//!     * Unsafe URL, internal address, 404, 410, too big or failed check removes the goggle.
//!     * Other errors keep it as it is, next try in a day.
//!
//! ## Check
//!
//! * At least one rule, `$discard` needs a boost or path rule to keep any result.
//! * Name 1 - 60 chars, description up to 300, author up to 60, none of them has '<' or '>'.
//! * Public goggle needs a name no other public or built-in goggle has.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-07-12
//! * Last Modified: 2027-01-01
//!
//! ## Planned Improvements
//!
//! - [ ] None

use crate::ranking::goggles::parse_goggle;

use super::storage::{
    BUILTIN_GOGGLE_FILES, BUILTIN_GOGGLES, delete, get, list_all, list_public, put,
    touch_fetched_at,
};
use super::types::Goggle;
use prieco_core_base::{CLIENT, colors, get_datetime, public_url, url_to_id};
use time::OffsetDateTime;

/*
  Constants
*/
const MAX_GOGGLE_BYTES: usize = 4 * 1024 * 1024;

/// Downloads goggle from `url` and stores it.
///
/// # Returns
///
/// Stored goggle. On error or failed check [Goggle::default], its id is 0.
pub async fn fetch_and_store(url: String) -> Goggle {
    // Built-in goggle
    if BUILTIN_GOGGLE_FILES
        .iter()
        .any(|(_, builtin_url, _)| *builtin_url == url)
    {
        return get(url_to_id(&url)).unwrap_or_default();
    }

    match download(&url).await {
        Ok(text) => store_goggle(text, url),
        Err(_) => Goggle::default(),
    }
}

/// Goggles are cached for 1 day, then downloaded and checked again.
pub async fn refresh_stale_goggles() {
    /// 1 day.
    const STALE_AFTER_SECS: i64 = 86_400;

    for stored in list_all() {
        if stored.url.is_empty() {
            continue;
        }

        // Time hasnt passed
        if OffsetDateTime::now_utc().unix_timestamp() - stored.fetched_at < STALE_AFTER_SECS {
            continue;
        }

        match download(&stored.url).await {
            Ok(text) => {
                store_goggle(text, stored.url);
            }
            Err(true) => {
                println!(
                    "{} Goggle {} is gone or unsafe, removing",
                    get_datetime(),
                    stored.id
                );
                delete(stored.id);
            }
            Err(false) => {
                println!(
                    "{} Goggle {} refresh failed (transient), leaving as-is",
                    get_datetime(),
                    stored.id
                );
                touch_fetched_at(stored.id);
            }
        }
    }
}

/* Helper functions */
/// Downloads goggle text with [CLIENT], at most [MAX_GOGGLE_BYTES].
///
/// # Arguments
///
/// * `url` - Goggle URL.
///
/// # Returns
///
/// Goggle text.
///
/// # Errors
///
/// * `true` - Goggle should be removed: URL isn't [public][public_url], leads to an internal address,
///   404, 410, too big, not UTF-8 or empty.
/// * `false` - Network or server error, can work later.
async fn download(url: &str) -> Result<String, bool> {
    // Check URL
    if !url::Url::parse(url).is_ok_and(|parsed| public_url(&parsed)) {
        println!(
            "{} {}We got passed unsafe goggle!{} {}",
            get_datetime(),
            colors::RED,
            colors::RESET,
            url
        );
        return Err(true);
    }

    // Fetch
    let mut response = match CLIENT.get(url).send().await {
        Ok(response) => response,
        Err(e) => {
            // CLIENT error is deeper in the chain
            let mut internal = false;
            let mut source: Option<&dyn std::error::Error> = Some(&e);
            while let Some(err) = source {
                internal |= err.to_string().contains("Internal address");
                source = err.source();
            }

            println!(
                "{} {}Network error fetching Goggle!{} {} {}",
                get_datetime(),
                colors::RED,
                colors::RESET,
                url,
                e
            );
            return Err(internal);
        }
    };

    // Status
    if matches!(response.status().as_u16(), 404 | 410) {
        return Err(true);
    }
    if !response.status().is_success() {
        println!(
            "{} {}Goggle server error!{} {} {}",
            get_datetime(),
            colors::RED,
            colors::RESET,
            url,
            response.status()
        );
        return Err(false);
    }

    // Read body up to limit
    let mut body: Vec<u8> = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                body.extend_from_slice(&chunk);
                if body.len() > MAX_GOGGLE_BYTES {
                    println!(
                        "{} {}Goggle is too big!{} {}",
                        get_datetime(),
                        colors::RED,
                        colors::RESET,
                        url
                    );
                    return Err(true);
                }
            }
            Ok(None) => break,
            Err(_) => return Err(false),
        }
    }

    let text = match String::from_utf8(body) {
        Ok(text) => text,
        Err(_) => return Err(true),
    };
    if text.trim().is_empty() {
        println!(
            "{} {}Goggle text is empty!{} {}",
            get_datetime(),
            colors::RED,
            colors::RESET,
            url
        );
        return Err(true);
    }

    Ok(text)
}

/// Parses goggle, [checks][self] and stores it, id is hash of `url`.
///
/// # Returns
///
/// Stored goggle. When the check fails, it's removed and [Goggle::default] is returned.
fn store_goggle(text: String, url: String) -> Goggle {
    let meta = parse_goggle(&text);
    let id = url_to_id(&url);

    // Check goggle
    let rules = &meta.rules;
    let non_empty_rules = !rules.boost.is_empty()
        || !rules.path.is_empty()
        || !rules.downrank.is_empty()
        || !rules.discard.is_empty();
    let keeps_results =
        !rules.discard_by_default || !rules.boost.is_empty() || !rules.path.is_empty();
    let bad_text =
        |value: &str, max: usize| value.chars().count() > max || value.contains(['<', '>']);
    let taken_name = meta.public
        && (BUILTIN_GOGGLES
            .iter()
            .any(|g| g.name.eq_ignore_ascii_case(&meta.name))
            || list_public()
                .iter()
                .any(|g| g.id != id && g.name.eq_ignore_ascii_case(&meta.name)));
    if !non_empty_rules
        || !keeps_results
        || meta.name.is_empty()
        || bad_text(&meta.name, 60)
        || bad_text(&meta.description, 300)
        || bad_text(&meta.author, 60)
        || taken_name
    {
        println!(
            "{} {}Goggle rejected!{} {}",
            get_datetime(),
            colors::RED,
            colors::RESET,
            url
        );
        delete(id);
        return Goggle::default();
    }

    let goggle = Goggle {
        id,
        name: meta.name,
        description: meta.description,
        author: meta.author,
        public: meta.public,
        avatar: meta.avatar,
        content_hash: url_to_id(&text),
        fetched_at: OffsetDateTime::now_utc().unix_timestamp(),
        url,
        rules: meta.rules,
    };
    put(&goggle);

    goggle
}
