//! # Custom Search Engine Routes
//!
//! Pages of custom search engines, see [prieco_cse].
//!
//! ## Architecture
//!
//! 1. [**Edit**:][cse_index] `/cse`, new engine form, `/cse?edit=<secret>` edits an engine. No sign in, no cookies.
//!     * [**Actions**:][cse_post] Save (first save creates the engine and its secret link) and delete.
//!     * New hosts are sent to the crawler.
//! 2. [**Results**:][cse_search] `/cse/<slug>?q=`, PriEco page with the engine's logo, colors, rules and pins.
//!     * Visitor cookies win over the engine's defaults.
//!     * `embed=1` for the iframe of 'cse_embed.js' on other sites, links open in the top page.
//! 3. [**Theme**:][cse_theme] `/cse/<slug>/theme.css`, custom colors.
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
use std::{collections::HashMap, net::IpAddr, sync::Arc};

/*
  Import external libraries
*/
use rocket::{
    FromForm, State,
    form::Form,
    get,
    http::{ContentType, CookieJar, uri::Host},
    post,
};
use rocket_dyn_templates::Template;
use serde_json::{Value, json};
use urlencoding::encode;

/*
  Import own libraries
*/
use crate::{
    functions::{
        general::get_goggle_ids,
        search_endpoint::{self, EndParams, get_user_qt_prefs},
    },
    modules::settings,
    routes::{
        apis::POLAR_URL,
        pages::{ClientIp, send_to_crawler},
    },
    server::UserAgent,
};
use prieco_core::{
    ANALYTICS, EmbeddingService,
    search::ranking::goggles::{load_goggles, parse_goggle},
};
use prieco_cse::Site;

/// Edit page, new engine form or the engine of a secret link.
#[get("/cse?<edit>")]
pub fn cse_index(edit: Option<&str>, cookie_jar: &CookieJar<'_>, host: &Host<'_>) -> Template {
    let mut context: HashMap<String, Value> = base_context(cookie_jar, host, None);

    // Engine of the link
    // Owner visit counts as use
    let site: Option<Site> = edit
        .filter(|e| !e.is_empty())
        .and_then(prieco_cse::of_owner);
    match &site {
        Some(site) => prieco_cse::touch(&site.slug),
        None if edit.is_some() => {
            context.insert(String::from("error"), json!("Unknown edit link."));
        }
        None => {}
    }

    // Engine or empty form
    // Empty form creates a new one
    let site: Site = site.unwrap_or(Site {
        theme: String::from("system"),
        lang: String::from("all"),
        loc: String::from("all"),
        per_page: 20,
        merge: true,
        videos: true,
        news: true,
        ..Default::default()
    });

    // Searches of last 30 days
    let searches = ANALYTICS.counter_series(&format!("cse:{}", site.slug), 30);
    context.insert(
        String::from("searches_today"),
        json!(searches.last().map_or(0, |d| d.1)),
    );
    context.insert(
        String::from("searches_month"),
        json!(searches.iter().map(|d| d.1).sum::<u64>()),
    );

    // Settings for the form
    context.insert(String::from("selected_lang"), json!(site.lang));
    context.insert(String::from("selected_loc"), json!(site.loc));
    context.insert(String::from("site"), json!(site));

    Template::render("web/cse/edit", context)
}

/*
  Structures
*/
/// Edit form. Colors left at PriEco's defaults are not saved.
#[derive(FromForm)]
pub struct CseForm<'r> {
    secret: &'r str, // Empty for a new engine
    action: &'r str, // 'save' or 'delete'

    name: Option<&'r str>,
    logo: Option<&'r str>,
    hosts: Option<&'r str>,
    mode: Option<&'r str>, // 'site' or 'web'

    theme: Option<&'r str>,
    accent: Option<&'r str>,
    background: Option<&'r str>,
    text: Option<&'r str>,

    lang: Option<&'r str>,
    loc: Option<&'r str>,
    nsfw: bool,
    newtab: bool,
    per_page: Option<usize>,

    merge: bool,
    videos: bool,
    news: bool,

    rules: Option<&'r str>,
    pins: Option<&'r str>,
}

/// Owner actions of the edit page.
///
/// Saves or deletes the engine of the secret and shows it. Saving without a secret creates an engine.
///
/// # Arguments
///
/// * `form` - [CseForm].
/// * `cookie_jar` - Cookies with the site settings.
/// * `host` - Host of the request.
///
/// # Returns
///
/// Edit page with the engine, or with an empty form.
///
/// # Panics
///
/// Only if system runs out of memory.
#[post("/cse", data = "<form>")]
pub async fn cse_post(
    form: Form<CseForm<'_>>,
    cookie_jar: &CookieJar<'_>,
    host: &Host<'_>,
) -> Template {
    let mut context: HashMap<String, Value> = base_context(cookie_jar, host, None);

    // Engine of the secret
    // The secret is sent with every form, there are no cookies
    let owner = form.secret.trim();
    let mut site: Option<Site> = match owner.is_empty() {
        true => None,
        false => prieco_cse::of_owner(owner),
    };
    if site.is_none() && !owner.is_empty() {
        context.insert(String::from("error"), json!("Unknown edit link."));

        return Template::render("web/cse/edit", context);
    }

    // Run action
    match form.action {
        "save" => {
            // Engine settings of the form
            let text = |value: Option<&str>| value.unwrap_or_default().trim().to_string();
            let color = |value: Option<&str>, default: &str| match text(value).to_lowercase() {
                value if value == default => String::new(),
                value => value,
            };
            let draft = Site {
                name: text(form.name),
                logo: text(form.logo),
                hosts: text(form.hosts)
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .map(String::from)
                    .collect(),
                web: form.mode == Some("web"),

                theme: text(form.theme),
                accent: color(form.accent, "#1a0dab"),
                background: color(form.background, "#f2f4f7"),
                text: color(form.text, "#4d5156"),

                lang: text(form.lang),
                loc: text(form.loc),
                nsfw: form.nsfw,
                newtab: form.newtab,
                per_page: form.per_page.unwrap_or(20),

                merge: form.merge,
                videos: form.videos,
                news: form.news,

                rules: text(form.rules),
                pins: text(form.pins),
                ..Default::default()
            };

            // Save
            match prieco_cse::run(owner, draft.clone()) {
                Ok((saved, new_urls)) => {
                    // Crawl new hosts
                    if !new_urls.is_empty() {
                        tokio::spawn(send_to_crawler(new_urls));
                    }

                    // New engine shows its link
                    let message = match site.is_none() {
                        true => "Created. Save the edit link below!",
                        false => "Saved.",
                    };
                    context.insert(String::from("message"), json!(message));
                    site = Some(saved);
                }
                Err(error) => {
                    // Show what the owner wrote
                    // Nothing is lost on a typo
                    context.insert(String::from("error"), json!(error));
                    site = Some(match site {
                        Some(s) => Site {
                            slug: s.slug,
                            owner: s.owner,
                            ..draft
                        },
                        None => draft,
                    });
                }
            }
        }
        "delete" => {
            // Delete
            prieco_cse::delete(owner);
            context.insert(String::from("message"), json!("Deleted."));
            site = None;
        }
        _ => {}
    }

    // Owner visit counts as use
    if let Some(site) = &site {
        prieco_cse::touch(&site.slug);
    }

    // Engine or empty form
    // Empty form creates a new one
    let site: Site = site.unwrap_or(Site {
        theme: String::from("system"),
        lang: String::from("all"),
        loc: String::from("all"),
        per_page: 20,
        merge: true,
        videos: true,
        news: true,
        ..Default::default()
    });

    // Searches of last 30 days
    let searches = ANALYTICS.counter_series(&format!("cse:{}", site.slug), 30);
    context.insert(
        String::from("searches_today"),
        json!(searches.last().map_or(0, |d| d.1)),
    );
    context.insert(
        String::from("searches_month"),
        json!(searches.iter().map(|d| d.1).sum::<u64>()),
    );

    // Settings for the form
    context.insert(String::from("selected_lang"), json!(site.lang));
    context.insert(String::from("selected_loc"), json!(site.loc));
    context.insert(String::from("site"), json!(site));

    Template::render("web/cse/edit", context)
}

/// Results page of an engine.
///
/// Searches PriEco with the engine's hosts, rules and defaults. Visitor cookies win over the defaults.
///
/// # Arguments
///
/// * `slug` - Engine.
/// * `q` - Query, page without results when empty.
/// * `embed` - Page is in an iframe on another site.
/// * `client_ip`, `user_agent` - For analytics.
/// * `cookie_jar` - Visitor settings.
/// * `host` - Host of the request.
/// * `embedding_service` - For search.
///
/// # Returns
///
/// Results page, `None` (404) for unknown slug.
///
/// # Panics
///
/// Only if system runs out of memory.
#[allow(clippy::too_many_arguments)]
#[get("/cse/<slug>?<q>&<embed>")]
pub async fn cse_search(
    slug: &str,
    q: Option<&str>,
    embed: Option<bool>,
    client_ip: ClientIp,
    user_agent: UserAgent<'_>,
    cookie_jar: &CookieJar<'_>,
    host: &Host<'_>,
    embedding_service: &State<EmbeddingService>,
) -> Option<Template> {
    // Engine and request values
    let site: Site = prieco_cse::get(slug)?;
    let query = q.unwrap_or_default().trim();
    let ip = client_ip.0.to_string();
    let cookie = |name: &str| cookie_jar.get(name).map(|c| c.value().to_string());

    // Page with engine's name and logo
    // Logo goes through the proxy, the CSP allows only own files
    let mut context: HashMap<String, Value> = base_context(cookie_jar, host, Some(client_ip.0));
    let logo: Option<String> = match site.logo.is_empty() {
        true => None,
        false => Some(format!("/proxy?u={}", encode(&site.logo))),
    };
    context.insert(String::from("query"), json!(query));
    context.insert(String::from("type"), json!("all"));
    context.insert(
        String::from("cse"),
        json!({ "slug": site.slug, "name": site.name, "logo": logo, "embed": embed.unwrap_or(false) }),
    );

    // Engine defaults
    // Visitor's own theme wins
    if cookie("theme").is_none() {
        context.insert(
            String::from("css_theme"),
            json!(format!("/static/css/{}/", site.theme)),
        );
    }
    if site.newtab {
        context.insert(String::from("newtab"), json!("target='_blank'"));
    }

    if !query.is_empty() {
        // Visitor goggles and engine rules
        let mut goggles = load_goggles(&get_goggle_ids(None, Some(cookie_jar)));
        if !site.rules.trim().is_empty() {
            goggles.push(Arc::new(parse_goggle(&site.rules).rules));
        }

        // Search
        let ua = user_agent.0.to_lowercase();
        let mut results = search_endpoint::run(EndParams {
            t: "all",
            q: &prieco_cse::search_query(&site, query),
            lang: &cookie("lang").unwrap_or(site.lang.clone()),
            loc: &cookie("loc").unwrap_or(site.loc.clone()),
            embedding_service,
            goggles,
            user_qt_prefs: &get_user_qt_prefs(cookie_jar),
            mobile: ua.contains("mobi") || ua.contains("android") || ua.contains("iphone"),
            decentralize: cookie("dec").as_deref() != Some("0"),
            safe_search: cookie("safe").map_or(!site.nsfw, |v| v != "0"),
            sitelinks: site.merge,
            videos: site.videos,
            news: site.news,
        })
        .await;

        // Trim results
        // Suggestions would lead out of the engine's sites
        results.remove("did_you_mean");
        if let Some(Value::Array(list)) = results.get_mut("results") {
            list.truncate(site.per_page);
            context.insert(String::from("no_results"), json!(list.is_empty()));
        }
        results.insert(
            String::from("css_path"),
            context.get("css_path").cloned().unwrap_or_default(),
        );

        // Results and pins
        context.insert(
            String::from("pins"),
            json!(prieco_cse::pinned(&site, query)),
        );
        context.insert(String::from("search_results"), json!(results));

        // Count search
        ANALYTICS.record_cse_query(&ip, user_agent.0);
        ANALYTICS.count(&format!("cse:{}", site.slug));
    }

    // Count visit
    ANALYTICS.record_cse_visitor(&ip, user_agent.0, &site.slug);
    prieco_cse::touch(&site.slug);

    Some(Template::render("web/cse/search", context))
}

/// Custom colors of an engine.
#[get("/cse/<slug>/theme.css")]
pub fn cse_theme(slug: &str) -> Option<(ContentType, String)> {
    prieco_cse::get(slug).map(|site| (ContentType::CSS, prieco_cse::theme_css(&site)))
}

/* Helper functions */

/// Context of every CSE page. No JS on the edit page, it's on '/cse' and scripts are relative.
fn base_context(
    cookie_jar: &CookieJar<'_>,
    host: &Host<'_>,
    ip: Option<IpAddr>,
) -> HashMap<String, Value> {
    // Values of every page
    let mut context: HashMap<String, Value> = HashMap::from([
        (
            String::from("title_query"),
            json!("Custom Search Engine | "),
        ),
        (String::from("buy"), json!(POLAR_URL)),
        (String::from("no_js"), json!(ip.is_none())),
        (String::from("origin"), json!(format!("https://{}", host))),
    ]);

    // Visitor settings
    settings::run(&mut context, &ip, cookie_jar, host);

    context
}
