//! # Search Index Tier List
//!
//! Survey, visitors rank web indexes into tiers and see the global ranking.
//! Every answer is stored in the `tier_answers` keyspace: unix nanoseconds -> JSON engine id -> tier.
//!
//! ## Architecture
//!
//! 1. [**Board**:][tier_index] `/tier/index`, empty board to rank.
//! 2. [**Submit**:][tier_index_post] Stores the answer, one per IP a day, redirects to the global ranking.
//!     * IPs are kept only as salted hashes in memory, never stored.
//! 3. [**Global**:][tier_global] `/tier/index/global`, average tier of every engine from all answers.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-25
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import system libraries
*/
use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasher, RandomState},
    time::{SystemTime, UNIX_EPOCH},
};

/*
  Import external libraries
*/
use fjall::{Keyspace, KeyspaceCreateOptions};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rocket::{
    FromForm,
    form::Form,
    get,
    http::{CookieJar, uri::Host},
    post,
    response::Redirect,
};
use rocket_dyn_templates::Template;
use serde::Serialize;
use serde_json::{Value, json};
use urlencoding::encode;

/*
  Import own libraries
*/
use crate::{modules::settings, routes::pages::ClientIp};
use prieco_core::{PRIECO_META, colors, favicon_url, get_datetime};

/*
  Constants
*/
/// Tiers, best first.
const TIERS: [&str; 5] = ["S", "A", "B", "C", "D"];
/// Ranked web indexes: id, name, URL.
const ENGINES: [(&str, &str, &str); 8] = [
    ("google", "Google", "https://www.google.com/"),
    ("bing", "Bing", "https://www.bing.com/"),
    ("brave", "Brave Search", "https://search.brave.com/"),
    ("staan", "Staan", "https://www.xprivo.com/search"),
    ("yep", "Yep", "https://yep.com/"),
    ("mojeek", "Mojeek", "https://www.mojeek.com/"),
    ("mwmbl", "Mwmbl", "https://mwmbl.org/"),
    ("prieco", "PriEco", "https://prieco.net/"),
];

/// Unix nanoseconds -> JSON engine id -> tier.
static ANSWERS: Lazy<Keyspace> = Lazy::new(|| {
    PRIECO_META
        .meta_db
        .keyspace("tier_answers", KeyspaceCreateOptions::default)
        .expect("Failed to open tier answers keyspace")
});
/// Day and hashed IPs that answered on it.
static SEEN: Lazy<Mutex<(u64, HashSet<u64>)>> = Lazy::new(|| Mutex::new((0, HashSet::new())));
/// Random salt of IP hashes, new on every start.
static IP_SALT: Lazy<RandomState> = Lazy::new(RandomState::new);

/*
  Structures
*/
/// Engine logo on a board.
#[derive(Serialize, Clone)]
pub struct TierCard {
    pub id: String,
    pub name: String,
    pub url: String,
    pub logo: String,
}

/// One tier row of a board.
#[derive(Serialize)]
pub struct TierRow {
    pub label: String,
    pub engines: Vec<TierCard>,
}

/// Answer, engine id -> tier.
#[derive(FromForm)]
pub struct TierForm {
    pub t: HashMap<String, String>,
}

/// Empty board to rank, `GET /tier/index`.
#[get("/tier/index")]
pub fn tier_index(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    let mut context: HashMap<String, Value> = HashMap::from([
        (
            String::from("title_query"),
            json!("Search Index Tier List | "),
        ),
        (String::from("tiers"), json!(TIERS)),
        (String::from("engines"), json!(cards())),
        (String::from("no_js"), json!(cookie_jar.get("js").is_some())),
    ]);

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("web/tier", context)
}

/// Stores the answer, `POST /tier/index`.
///
/// Engines left in "Haven't tried" aren't stored. One answer per IP a day.
///
/// # Returns
///
/// Redirect to [tier_global] with the answer.
///
/// # Errors
///
/// Empty answer shows the board again with an error.
#[post("/tier/index", data = "<form>")]
pub fn tier_index_post(
    form: Form<TierForm>,
    client_ip: ClientIp,
    cookie_jar: &CookieJar<'_>,
    host: &Host,
) -> Result<Redirect, Template> {
    // Placed engines
    let answer: HashMap<String, String> = form
        .into_inner()
        .t
        .into_iter()
        .filter(|(id, tier)| ENGINES.iter().any(|e| e.0 == id) && TIERS.contains(&tier.as_str()))
        .collect();
    if answer.is_empty() {
        let mut context: HashMap<String, Value> = HashMap::from([
            (
                String::from("title_query"),
                json!("Search Index Tier List | "),
            ),
            (String::from("tiers"), json!(TIERS)),
            (String::from("engines"), json!(cards())),
            (String::from("no_js"), json!(cookie_jar.get("js").is_some())),
            (
                String::from("error"),
                json!("Place at least one engine into a tier."),
            ),
        ]);
        settings::run(&mut context, &None, cookie_jar, host);

        return Err(Template::render("web/tier", context));
    }

    // One answer per IP a day
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let counted = {
        let mut seen = SEEN.lock();
        let day = now.as_secs() / 86_400;
        if seen.0 != day {
            *seen = (day, HashSet::new());
        }

        seen.1.insert(IP_SALT.hash_one(client_ip.0))
    };

    // Store
    if counted
        && let Err(e) = ANSWERS.insert(
            now.as_nanos().to_be_bytes(),
            serde_json::to_vec(&answer).unwrap_or_default(),
        )
    {
        eprintln!(
            "{} {}Tier answer save failed:{} {}",
            get_datetime(),
            colors::RED,
            colors::RESET,
            e
        );
    }

    // Answer goes with the redirect
    let mut url = format!("/tier/index/global?counted={counted}");
    for (id, tier) in &answer {
        url.push_str(&format!("&t.{}={}", encode(id), encode(tier)));
    }

    Ok(Redirect::to(url))
}

/// Global ranking, `GET /tier/index/global`.
///
/// The tier of an engine is its average score (S = 5 … D = 1) rounded,
/// only from answers that placed it. Best average first inside a tier.
///
/// # Arguments
///
/// * `t` - Engine id -> tier of the visitor, shown as their own ranking.
/// * `counted` - Whether their answer was stored, no message when missing.
#[get("/tier/index/global?<t>&<counted>")]
pub fn tier_global(
    t: Option<HashMap<String, String>>,
    counted: Option<bool>,
    cookie_jar: &CookieJar<'_>,
    host: &Host,
) -> Template {
    // Sum scores of all answers
    let mut voters: u64 = 0;
    let mut scores: HashMap<String, (f64, f64)> = HashMap::with_capacity(ENGINES.len());
    for item in ANSWERS.iter() {
        let Ok((_, value)) = item.into_inner() else {
            continue;
        };
        let Ok(answer) = serde_json::from_slice::<HashMap<String, String>>(&value) else {
            continue;
        };

        voters += 1;
        for (id, tier) in answer {
            if let Some(position) = TIERS.iter().position(|t| *t == tier) {
                let score = scores.entry(id).or_default();
                score.0 += (5 - position) as f64;
                score.1 += 1.0;
            }
        }
    }

    // Engines into tiers by average
    let mut ranked: Vec<(f64, TierCard)> = Vec::with_capacity(ENGINES.len());
    let mut unranked: Vec<TierCard> = Vec::new();
    for card in cards() {
        match scores.get(&card.id) {
            Some((sum, votes)) => ranked.push((sum / votes, card)),
            None => unranked.push(card),
        }
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));

    let mut global: Vec<TierRow> = Vec::with_capacity(TIERS.len());
    let mut mine: Vec<TierRow> = Vec::with_capacity(TIERS.len());
    let own = t.unwrap_or_default();
    for (position, label) in TIERS.iter().enumerate() {
        global.push(TierRow {
            label: label.to_string(),
            engines: ranked
                .iter()
                .filter(|(average, _)| (5.0 - average).round() as usize == position)
                .map(|(_, card)| card.clone())
                .collect(),
        });
        mine.push(TierRow {
            label: label.to_string(),
            engines: cards()
                .into_iter()
                .filter(|card| own.get(&card.id).map(String::as_str) == Some(*label))
                .collect(),
        });
    }
    if mine.iter().all(|row| row.engines.is_empty()) {
        mine.clear();
    }

    let mut context: HashMap<String, Value> = HashMap::from([
        (
            String::from("title_query"),
            json!("Search Index Tier List | "),
        ),
        (
            String::from("results"),
            json!({ "voters": voters, "global": global, "unranked": unranked, "mine": mine }),
        ),
        (String::from("no_js"), json!(cookie_jar.get("js").is_some())),
    ]);

    // Result of the submit
    match counted {
        Some(true) => {
            context.insert(
                String::from("message"),
                json!("Thanks! Your ranking was added."),
            );
        }
        Some(false) => {
            context.insert(
                String::from("message"),
                json!("You already ranked today, so this one wasn't counted."),
            );
        }
        None => {}
    }

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("web/tier", context)
}

/* Helper functions */

/// Logos of all ranked engines.
fn cards() -> Vec<TierCard> {
    ENGINES
        .iter()
        .map(|(id, name, url)| TierCard {
            id: id.to_string(),
            name: name.to_string(),
            url: url.to_string(),
            logo: match *id {
                "prieco" => String::from("/static/img/prieco.webp"),
                _ => favicon_url(url),
            },
        })
        .collect()
}
