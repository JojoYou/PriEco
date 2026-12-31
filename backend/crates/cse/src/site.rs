//! # Custom Search Engine
//!
//! Stores custom search engines in the `cse` keyspace under a random slug, edited with a secret link.
//!
//! ## Architecture
//!
//! 1. [**Save**:][run] Creates or updates the engine of the owner secret.
//!     * Empty owner creates a new engine with a new secret.
//!     * [**Check**:][apply] Checks the draft and takes its settings.
//!     * Returns homepages of new hosts for the crawler.
//! 2. [**Delete**:][delete] Deletes the engine of the owner.
//! 3. [**Search**:][search_query] Query, [pins][pinned] and [colors][theme_css] of the results page.
//! 4. [**Use**:][touch] Marks the engine as used, at most once a day.
//! 5. [**Cleanup**:][cleanup_loop] Deletes engines unused for [MAX_IDLE] seconds.
//!
//! Engines are read with [get] and [of_owner].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-21
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import system libraries
*/
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/*
  Import external libraries
*/
use fjall::{Keyspace, KeyspaceCreateOptions};
use once_cell::sync::Lazy;
use rand::RngExt;
use serde::{Deserialize, Serialize};
use url::Url;

/*
  Import own libraries
*/
use prieco_core::{PRIECO_META, colors, get_datetime};

/*
  Constants
*/
/// Seconds without use before the engine is deleted.
pub const MAX_IDLE: i64 = 30 * 86_400;
/// Hosts of one engine.
const MAX_HOSTS: usize = 50;
/// Pinned results of one engine.
const MAX_PINS: usize = 50;
/// Bytes of ranking rules.
const MAX_RULES: usize = 20_000;
/// Theme choices.
const THEMES: [&str; 3] = ["system", "light", "dark"];
/// Characters of a slug and of a secret.
const SLUG_CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// Slug -> JSON [Site].
static SITES: Lazy<Keyspace> = Lazy::new(|| {
    PRIECO_META
        .meta_db
        .keyspace("cse", KeyspaceCreateOptions::default)
        .expect("Failed to open CSE keyspace")
});

/*
  Structures
*/
/// One custom search engine, also the values of the edit form.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Site {
    pub slug: String,   // Random, '/cse/<slug>'
    pub owner: String,  // Secret of the edit link
    pub last_used: i64, // Unix time of last search or owner visit

    pub name: String,
    pub logo: String,       // https URL or empty
    pub hosts: Vec<String>, // Searched unless whole web
    pub web: bool,          // Whole web

    pub theme: String,  // One of THEMES
    pub accent: String, // '#rrggbb', empty is PriEco color
    pub background: String,
    pub text: String,

    pub lang: String, // Default when visitor has none
    pub loc: String,
    pub nsfw: bool, // Safe search off by default
    pub newtab: bool,
    pub per_page: usize, // 10 or 20

    #[serde(default = "default_on")]
    pub merge: bool, // Results of the same site as sitelinks
    #[serde(default = "default_on")]
    pub videos: bool,
    #[serde(default = "default_on")]
    pub news: bool,

    pub rules: String, // Goggle rules
    pub pins: String,  // 'keyword | URL | title' lines
}

/// Pinned result.
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Pin {
    pub title: String,
    pub url: String,
}

/// Saves the custom search engine of an owner, creates it on first save.
///
/// # Arguments
///
/// * `owner` - Secret of the edit link, empty for a new engine.
/// * `draft` - Settings from the edit form.
///
/// # Returns
///
/// Saved engine and homepages of hosts it didn't have before, for the crawler.
///
/// # Errors
///
/// * Draft fails [apply], with a message for the owner.
/// * Storage write fails.
///
/// # Panics
///
/// Only if system runs out of memory.
pub fn run(owner: &str, draft: Site) -> Result<(Site, Vec<String>), String> {
    // Engine of owner or a new one
    let found: Option<Site> = match owner.is_empty() {
        true => None,
        false => of_owner(owner),
    };
    let mut site: Site = match found {
        Some(site) => site,
        None => {
            // Random slug nobody has
            let mut rng = rand::rng();
            let mut slug = String::new();
            while slug.is_empty() || get(&slug).is_some() {
                slug = (0..10)
                    .map(|_| SLUG_CHARS[rng.random_range(0..SLUG_CHARS.len())] as char)
                    .collect();
            }

            // New secret without owner
            let owner: String = match owner.is_empty() {
                true => (0..32)
                    .map(|_| SLUG_CHARS[rng.random_range(0..SLUG_CHARS.len())] as char)
                    .collect(),
                false => owner.to_string(),
            };

            Site {
                slug,
                owner,
                last_used: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64),
                ..Default::default()
            }
        }
    };
    let old_hosts: Vec<String> = site.hosts.clone();

    // Check and take settings
    apply(&mut site, draft)?;

    // Store
    save(&site)?;

    // Homepages of new hosts
    // Only they go to the crawler
    let mut new_urls: Vec<String> = Vec::new();
    for host in &site.hosts {
        if !old_hosts.contains(host) {
            new_urls.push(format!("https://{}/", host));
        }
    }

    Ok((site, new_urls))
}

/// Checks a draft and takes its settings to a site.
///
/// Slug, owner and last use stay. Hosts are lowercased and stripped to the domain.
///
/// # Arguments
///
/// * `site` - Engine to change.
/// * `draft` - Settings from the edit form.
///
/// # Returns
///
/// Nothing, or a message for the owner. On error the site doesn't change.
///
/// # Panics
///
/// Only if system runs out of memory.
fn apply(site: &mut Site, draft: Site) -> Result<(), String> {
    // Check name
    let name: String = draft.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 60 || name.contains(['<', '>']) {
        return Err(String::from(
            "Name must have 1 to 60 characters, without < or >.",
        ));
    }

    // Check logo
    let logo: String = draft.logo.trim().to_string();
    if !logo.is_empty()
        && (logo.len() > 500 || !logo.starts_with("https://") || Url::parse(&logo).is_err())
    {
        return Err(String::from("Logo must be an https URL."));
    }

    // Domains of hosts
    let mut hosts: Vec<String> = Vec::new();
    for raw in &draft.hosts {
        if raw.trim().is_empty() {
            continue;
        }

        // Parse as URL
        // Bare domains get a scheme first
        let raw = raw.trim().to_lowercase();
        let url = match raw.contains("://") {
            true => Url::parse(&raw),
            false => Url::parse(&format!("https://{}", raw)),
        };

        // Domain with a dot, without 'www.'
        let host: String = match url.ok().as_ref().and_then(|u| u.domain()) {
            Some(domain) if domain.contains('.') => domain.trim_start_matches("www.").to_string(),
            _ => return Err(format!("{} is not a valid domain.", raw)),
        };

        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }

    // Check host count
    // Site mode needs at least one
    if hosts.len() > MAX_HOSTS || (!draft.web && hosts.is_empty()) {
        return Err(String::from(
            "Add 1 to 50 sites to search, or choose the whole web.",
        ));
    }

    // Check colors
    // They go straight to theme.css
    let accent: String = draft.accent.trim().to_lowercase();
    let background: String = draft.background.trim().to_lowercase();
    let text: String = draft.text.trim().to_lowercase();
    for color in [&accent, &background, &text] {
        let hex = color.len() == 7
            && color.starts_with('#')
            && color[1..].chars().all(|c| c.is_ascii_hexdigit());
        if !color.is_empty() && !hex {
            return Err(String::from("Colors must be like #1a73e8."));
        }
    }

    // Check choices
    if !THEMES.contains(&draft.theme.as_str()) || ![10, 20].contains(&draft.per_page) {
        return Err(String::from("Unknown theme or results per page."));
    }

    // Check language and location
    // 'all' or a 2 to 3 letter code
    for code in [&draft.lang, &draft.loc] {
        let letters = (2..=3).contains(&code.len()) && code.chars().all(|c| c.is_ascii_lowercase());
        if code != "all" && !letters {
            return Err(String::from("Unknown language or location."));
        }
    }

    // Check rules
    if draft.rules.len() > MAX_RULES {
        return Err(String::from("Ranking rules are too long."));
    }

    // Check pins
    let pins: Vec<&str> = draft
        .pins
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    if pins.len() > MAX_PINS || pins.iter().any(|l| parse_pin(l).is_none()) {
        return Err(String::from(
            "Pinned results must be keyword | https://URL | title, max 50.",
        ));
    }

    // Take settings
    // Slug, owner and last use stay
    *site = Site {
        slug: std::mem::take(&mut site.slug),
        owner: std::mem::take(&mut site.owner),
        last_used: site.last_used,
        name,
        logo,
        hosts,
        accent,
        background,
        text,
        pins: pins.join("\n"),
        ..draft
    };

    Ok(())
}

/// Deletes the engine of an owner.
pub fn delete(owner: &str) {
    if let Some(site) = of_owner(owner) {
        let _ = SITES.remove(site.slug.as_bytes());
    }
}

/// Query sent to PriEco, with `site:` of every host unless whole web.
pub fn search_query(site: &Site, q: &str) -> String {
    // Whole web
    if site.web {
        return q.trim().to_string();
    }

    // Only own hosts
    let mut query = String::new();
    for host in &site.hosts {
        query.push_str(&format!("site:{} ", host));
    }
    query.push_str(q.trim());

    query
}

/// Pins whose keyword is in the query, max 3.
pub fn pinned(site: &Site, q: &str) -> Vec<Pin> {
    let q = q.to_lowercase();

    // Find matching pins
    let mut pins: Vec<Pin> = Vec::new();
    for (keyword, pin) in site.pins.lines().filter_map(parse_pin) {
        if pins.len() < 3 && q.contains(&keyword) {
            pins.push(pin);
        }
    }

    pins
}

/// Stylesheet of the custom colors, empty colors stay PriEco's.
pub fn theme_css(site: &Site) -> String {
    // Color and its selectors
    let rules = [
        (&site.background, "body,.div_search_bar{background:"),
        (
            &site.text,
            ".output_text,.output_text p,.output_url,.spell_check,.cse_empty,.cse_footer{color:",
        ),
        (
            &site.accent,
            ".output_text h3,.sitelinks a,.link,.spell_check a,.cse_footer a{color:",
        ),
    ];

    // Rules of set colors
    let mut css = String::new();
    for (color, rule) in rules {
        if !color.is_empty() {
            css.push_str(&format!("{}{};}}\n", rule, color));
        }
    }

    css
}

/// Marks an engine as used now.
pub fn touch(slug: &str) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);

    // Save at most once a day
    // Saves a write on every search
    if let Some(mut site) = get(slug)
        && now - site.last_used >= 86_400
    {
        site.last_used = now;
        let _ = save(&site);
    }
}

/// Deletes engines unused for [MAX_IDLE] seconds, now and every 6 hours. Never returns.
pub async fn cleanup_loop() {
    loop {
        // Delete unused engines
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        for site in all() {
            if now - site.last_used > MAX_IDLE {
                let _ = SITES.remove(site.slug.as_bytes());
            }
        }

        // Wait
        tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
    }
}

/* Helper functions */

/// Engine of a slug.
pub fn get(slug: &str) -> Option<Site> {
    // Read
    let value = SITES.get(slug.as_bytes()).ok()??;

    serde_json::from_slice(&value).ok()
}

/// Engine of an owner.
pub fn of_owner(owner: &str) -> Option<Site> {
    all().into_iter().find(|site| site.owner == owner)
}

/// Stores an engine, prints the error.
fn save(site: &Site) -> Result<(), String> {
    let value = serde_json::to_vec(site).unwrap_or_default();

    // Write
    match SITES.insert(site.slug.as_bytes(), value) {
        Ok(_) => Ok(()),
        Err(e) => {
            eprintln!(
                "{} {}CSE save failed:{} {}",
                get_datetime(),
                colors::RED,
                colors::RESET,
                e
            );

            Err(String::from("Saving failed, try again."))
        }
    }
}

/// All engines.
fn all() -> Vec<Site> {
    // Read and decode all
    let mut sites: Vec<Site> = Vec::new();
    for item in SITES.iter() {
        if let Ok((_, value)) = item.into_inner()
            && let Ok(site) = serde_json::from_slice(&value)
        {
            sites.push(site);
        }
    }

    sites
}

/// Keyword and pin of a 'keyword | URL | title' line, `None` if invalid.
fn parse_pin(line: &str) -> Option<(String, Pin)> {
    // Split parts
    // Title defaults to the URL
    let mut parts = line.split('|').map(str::trim);
    let keyword = parts.next()?.to_lowercase();
    let url = parts.next()?.to_string();
    let title = match parts.next() {
        Some(title) if !title.is_empty() => title.to_string(),
        _ => url.clone(),
    };

    // Only http(s) links and plain titles
    if keyword.is_empty()
        || !url.starts_with("http")
        || Url::parse(&url).is_err()
        || title.contains(['<', '>'])
    {
        return None;
    }

    Some((keyword, Pin { title, url }))
}

/// Default of settings that are on for engines saved before they existed.
fn default_on() -> bool {
    true
}
