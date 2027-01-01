//! # Pages
//!
//! PriEco web pages, visit them in a browser.
//!
//! ## Pages
//!
//! * [**Home**:][index] `/`, with [shortcuts][handle_shortcuts].
//! * [**Search**:][search] `/search`, static parts. Results are loaded by JS from [results_htmls].
//!     * Without JS results are rendered right away, bangs redirect on server.
//! * [**Settings**:][settings_htmls] `/settings_html`, without JS [settings_update], from extension [set_preferences].
//! * [**Goggles**:][goggles] `/goggles` store, [load][load_goggle], [apply][apply_goggles].
//! * [**Quick tune**:][update_qt] Boost, downrank or discard domains, [export][export_quick_tune] as goggle.
//! * [**Stats**:][stats] `/stats`, index size and anonymous analytics.
//! * [**Blog**:][blog] `/blog`, [posts][blog_post], [RSS][rss_feed].
//! * [**API**:][api_page] `/api`, offer and pricing of the search API.
//! * [**MCP**:][mcp_page] `/mcp` in browser, offer of the MCP server.
//! * **Other:** [privacy], [ext_privacy], [submit], [IndexNow][indexnow_post], [roadmap], [thanks], [archive][view_blob].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-01-31
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import system libraries
*/
use std::{
    collections::HashMap,
    fs::{read_dir, read_to_string},
    io::Cursor,
    net::IpAddr,
    path::PathBuf,
    time::Duration as STD_DURATION,
};

/*
  Import external libraries
*/
use prieco_core::decode::decode_blob_to_html_rendered;
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd, html};
use rocket::{
    Request, Response, State,
    form::{Form, FromForm},
    get, head,
    http::{
        ContentType, Cookie, CookieJar, Header, SameSite, Status,
        uri::{Host, Origin},
    },
    post,
    request::{FromRequest, Outcome},
    response::{Redirect, Responder, Result as RocketResult, content::RawHtml, status::NotFound},
    serde::json::{Json, Value as RocketValue},
    time::Duration,
    uri,
};
use rocket_dyn_templates::Template;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{
    Date, OffsetDateTime, format_description::well_known::Rfc2822, macros::format_description,
};
use urlencoding::{decode, encode};

/*
  Import own libraries
*/
use crate::{
    functions::{
        additional::ip_widget::get_ip_widget,
        general::{get_goggle_ids, set_cookie},
        search_endpoint::{self, EndParams, UserQtPrefs, get_user_qt_prefs},
    },
    modules::settings,
    routes::apis::POLAR_URL,
    server::UserAgent,
};
use prieco_core::{
    ANALYTICS, BANGS, BLOG_POSTS_DIR, CLIENT, EmbeddingService, LatencySummary, PRIECO_BLOBS,
    SEARCH_WORK, Stage, TANTIVY_INDEX, get_datetime, get_domain, local_redirect,
    search::{
        decentralized::PROFILE_CACHE,
        ranking::goggles::{
            BUILTIN_GOGGLE_FILES, fetch_and_store, load_goggles, refresh_stale_goggles,
        },
    },
    url_to_id,
    work::Work,
};

/// User IP, used for location and language auto detection.
///
/// Order: CF-Connecting-IP, first X-Forwarded-For, X-Real-IP, socket address.
pub struct ClientIp(pub IpAddr);
#[rocket::async_trait]
impl<'r> FromRequest<'r> for ClientIp {
    type Error = ();
    async fn from_request(req: &'r Request<'_>) -> Outcome<Self, Self::Error> {
        if let Some(cf_ip) = req.headers().get_one("CF-Connecting-IP")
            && let Ok(ip) = cf_ip.parse::<IpAddr>()
        {
            return Outcome::Success(ClientIp(ip));
        }
        if let Some(xff) = req.headers().get_one("X-Forwarded-For")
            && let Some(ip_str) = xff.split(',').next()
            && let Ok(ip) = ip_str.trim().parse::<IpAddr>()
        {
            return Outcome::Success(ClientIp(ip));
        }
        if let Some(real_ip) = req.headers().get_one("X-Real-IP")
            && let Ok(ip) = real_ip.parse::<IpAddr>()
        {
            return Outcome::Success(ClientIp(ip));
        }
        if let Some(socket_addr) = req.remote() {
            return Outcome::Success(ClientIp(socket_addr.ip()));
        }
        Outcome::Error((rocket::http::Status::BadRequest, ()))
    }
}

/// `HEAD /`, responds if PriEco is alive.
#[head("/")]
pub fn index_head() -> &'static str {
    ""
}

/// PriEco home page, `GET /`.
///
/// Shortcuts come from 'shortcuts' cookie, icons go through the proxy.
#[get("/")]
pub fn index(
    client_ip: ClientIp,
    user_agent: UserAgent<'_>,
    cookie_jar: &CookieJar<'_>,
    host: &Host,
) -> Template {
    let ip_addr = client_ip.0;

    ANALYTICS.record_visitor(
        &ip_addr.to_string(),
        user_agent.0,
        &host.to_string(),
        cookie_jar.get("loc").map(|c| c.value()),
    );

    let mut context: HashMap<String, RocketValue> = HashMap::new();

    let no_js = cookie_jar.get("js").is_some();
    let mut settings_ctx: HashMap<String, Value> =
        HashMap::from([(String::from("no_js"), json!(no_js))]);
    settings::run(&mut settings_ctx, &Some(ip_addr), cookie_jar, host);

    if no_js {
        context.insert(String::from("settings"), json!(settings_ctx));
    }

    context.extend(settings_ctx);

    // Shortcuts
    let mut shortcuts = Vec::new();
    if let Some(cookie) = cookie_jar.get("shortcuts") {
        let decoded = decode(cookie.value()).unwrap_or_default().into_owned();
        let items: Vec<&str> = decoded.split(',').collect();

        for (i, item) in items.iter().enumerate() {
            if i == 0 {
                continue;
            }

            let parts: Vec<&str> = item.splitn(2, '=').collect();
            if parts.len() == 2 {
                let dec = |s: &str| {
                    decode(s)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| s.to_string())
                };
                let name = dec(parts[0]);
                let url = dec(parts[1]);

                let icon = format!(
                    "/proxy?u={}",
                    urlencoding::encode(&format!(
                        "https://fav.prieco.net/icon?url={}&size=32",
                        urlencoding::encode(&get_domain(&url, false))
                    ))
                );

                let display_name = if name.chars().count() > 10 {
                    format!("{}...", name.chars().take(7).collect::<String>())
                } else {
                    name.clone()
                };

                shortcuts.push(ShortcutView {
                    id: i,
                    name,
                    display_name,
                    url,
                    icon,
                });
            }
        }
    }
    context.insert(String::from("shortcuts"), json!(shortcuts));

    Template::render("home", &context)
}

/// Home page shortcut for the template.
#[derive(Serialize)]
pub struct ShortcutView {
    /// Position in 'shortcuts' cookie.
    pub id: usize,
    pub name: String,
    /// Name cut to 10 characters.
    pub display_name: String,
    pub url: String,
    /// Proxied favicon URL.
    pub icon: String,
}

/// Shortcut form.
#[derive(FromForm)]
pub struct ShortcutAction<'r> {
    /// 'add', 'edit' or 'delete'.
    action: &'r str,
    /// Shortcut to edit or delete.
    shortcut_id: Option<usize>,
    shortcut_name: Option<&'r str>,
    shortcut_url: Option<&'r str>,
}
/// Adds, edits or deletes a home page shortcut, `POST /`.
///
/// URLs without scheme get 'https://'.
///
/// # Returns
///
/// Redirect to home page.
#[post("/", data = "<form>")]
pub fn handle_shortcuts(form: Form<ShortcutAction<'_>>, cookie_jar: &CookieJar<'_>) -> Redirect {
    let mut items: Vec<String> = Vec::new();

    if let Some(cookie) = cookie_jar.get("shortcuts") {
        let decoded = decode(cookie.value()).unwrap_or_default().into_owned();
        items = decoded.split(',').map(|s| s.to_string()).collect();
    }

    match form.action {
        "add" => {
            if let (Some(name), Some(url)) = (form.shortcut_name, form.shortcut_url) {
                if items.is_empty() {
                    items.push("dummy=dummy".to_string());
                }

                let final_url = if url.starts_with("http://") || url.starts_with("https://") {
                    url.to_string()
                } else {
                    format!("https://{}", url)
                };

                items.push(format!("{}={}", encode(name), encode(&final_url)));
            }
        }
        "edit" => {
            if let (Some(id), Some(name), Some(url)) =
                (form.shortcut_id, form.shortcut_name, form.shortcut_url)
                && id < items.len()
            {
                let final_url = if url.starts_with("http://") || url.starts_with("https://") {
                    url.to_string()
                } else {
                    format!("https://{}", url)
                };

                items[id] = format!("{}={}", encode(name), encode(&final_url));
            }
        }
        "delete" => {
            if let Some(id) = form.shortcut_id
                && id < items.len()
            {
                items.remove(id);
            }
        }
        _ => {}
    }

    set_cookie(
        cookie_jar,
        String::from("shortcuts"),
        encode(&items.join(",")).into_owned(),
        true,
        true,
        true,
    );
    Redirect::to(uri!(index))
}

/// Search form sent by POST.
#[derive(FromForm)]
pub struct SearchForm<'r> {
    t: &'r str,
    q: &'r str,
    sxprmedia: Option<&'r str>,
    sxprsearchsugg: Option<&'r str>,
}
/// `POST /search`, same as [search]. Used when user turned on POST in settings.
#[allow(clippy::result_large_err)]
#[post("/search", data = "<form>")]
pub async fn search_post(
    form: Form<SearchForm<'_>>,
    client_ip: ClientIp,
    user_agent: UserAgent<'_>,
    cookie_jar: &CookieJar<'_>,
    host: &Host<'_>,
    uri: &Origin<'_>,
    embedding_service: &State<EmbeddingService>,
) -> Result<(ContentType, Template), Redirect> {
    search(
        SearchParams {
            t: form.t,
            q: form.q,
            sxprmedia: form.sxprmedia,
            sxprsearchsugg: form.sxprsearchsugg,
        },
        client_ip,
        user_agent,
        cookie_jar,
        host,
        uri,
        embedding_service,
    )
    .await
}

/// Query of [search].
#[derive(FromForm)]
pub struct SearchParams<'r> {
    /// Search type: all, img, vid, new, shop, map.
    pub t: &'r str,
    /// Query.
    pub q: &'r str,
    /// Search Expander data, route needs to accept it.
    #[allow(unused_variables)]
    pub sxprmedia: Option<&'r str>,
    /// Search Expander data, route needs to accept it.
    #[allow(unused_variables)]
    pub sxprsearchsugg: Option<&'r str>,
}
/// PriEco results page, `GET /search?t=&q=`.
///
/// With JS only static parts and placeholders are rendered, JS loads [results_htmls].
/// Without JS ('js' cookie) results are searched here, bangs redirect right away
/// and more bangs show the multibang page.
///
/// # Returns
///
/// Search page.
///
/// # Errors
///
/// Redirect for a single bang without JS.
#[allow(clippy::result_large_err)]
#[get("/search?<params..>")]
pub async fn search(
    params: SearchParams<'_>,
    client_ip: ClientIp,
    user_agent: UserAgent<'_>,
    cookie_jar: &CookieJar<'_>,
    host: &Host<'_>,
    uri: &Origin<'_>,
    embedding_service: &State<EmbeddingService>,
) -> Result<(ContentType, Template), Redirect> {
    let raw_qt_cookie = cookie_jar
        .get("prieco_qt_prefs")
        .map(|c| c.value())
        .unwrap_or("{}");

    let active_goggle_ids = get_goggle_ids(None, Some(cookie_jar));
    let decentralize = cookie_jar.get("dec").map(|c| c.value()) != Some("0");
    let safe_search = cookie_jar.get("safe").map(|c| c.value()) != Some("0");

    let mut context: HashMap<String, Value> = HashMap::from([
        // Page title
        (
            String::from("title_query"),
            json!(format!("{} | ", params.q)),
        ),
        // Search data
        (String::from("query"), json!(params.q)),
        (
            String::from("query_enc"),
            json!(encode(params.q).into_owned()),
        ),
        (String::from("type"), json!(params.t)),
        (
            String::from("current_path"),
            json!(encode(&uri.to_string()).into_owned()),
        ),
        // Data from cookies
        (
            String::from("lang"),
            json!(cookie_jar.get("lang").map_or("all", |c| c.value())),
        ),
        (
            String::from("loc"),
            json!(cookie_jar.get("loc").map_or("all", |c| c.value())),
        ),
        // Count of result placeholders while loading
        (
            String::from("placeholder_number"),
            json!(vec![json!(()); 10]),
        ),
        (
            String::from("qt_prefs_enc"),
            json!(encode(raw_qt_cookie).into_owned()),
        ),
        (String::from("dec"), json!(decentralize)),
    ]);

    // Web search types, built-in goggles
    let mut web_types: Vec<Value> = vec![json!({"name": "General", "id": 0, "active": true})];
    let mut user_goggle_count = active_goggle_ids.len();
    for (label, url, _) in BUILTIN_GOGGLE_FILES.iter() {
        let id = url_to_id(url);

        let active = active_goggle_ids.contains(&id);
        if active {
            web_types[0]["active"] = json!(false);
            user_goggle_count -= 1;
        }

        web_types.push(json!({"name": label, "id": id, "active": active}));
    }

    context.insert(String::from("web_types"), json!(web_types));
    context.insert(
        String::from("active_goggle_count"),
        json!(user_goggle_count),
    );

    // Search type
    if let Some(key) = match params.t {
        "all" => Some("all_active"),
        "img" => Some("img_active"),
        "vid" => Some("vid_active"),
        "new" => Some("new_active"),
        "shop" => Some("shop_active"),
        "map" => Some("map_active"),
        _ => None,
    } {
        context.insert(String::from(key), json!("type_active"));
    }

    // Detect bang query
    context.insert("bang".to_string(), json!(params.q.contains('!')));

    // No JS enabled
    let no_js = cookie_jar.get("js").is_some();
    context.insert(String::from("no_js"), json!(no_js));

    // Settings
    let mut settings_ctx: HashMap<String, Value> =
        HashMap::from([(String::from("no_js"), json!(no_js))]);
    settings::run(&mut settings_ctx, &Some(client_ip.0), cookie_jar, host);

    if no_js {
        if let Some((_clean_query, redirects)) = multibangs(params.q) {
            if redirects.len() == 1 {
                return Err(Redirect::to(redirects[0].url.clone()));
            } else if redirects.len() > 1 {
                let mut multibang_ctx = HashMap::new();
                multibang_ctx.insert("query", json!(params.q));
                multibang_ctx.insert("redirects", json!(redirects));

                return Ok((
                    ContentType::HTML,
                    Template::render("shared/multibang", &multibang_ctx),
                ));
            }
        }

        let lang = cookie_jar.get("lang").map_or("all", |c| c.value());
        let loc = cookie_jar.get("loc").map_or("all", |c| c.value());
        let active_goggles = load_goggles(&get_goggle_ids(None, Some(cookie_jar)));

        let user_qt_prefs: UserQtPrefs = serde_json::from_str(raw_qt_cookie).unwrap_or_default();

        // Is user mobile
        let ua = user_agent.0.to_lowercase();
        let mobile = ua.contains("mobi") || ua.contains("android") || ua.contains("iphone");

        // Results
        let mut results_ctx = search_endpoint::run(EndParams {
            t: params.t,
            q: params.q,
            lang,
            loc,
            embedding_service,
            goggles: active_goggles,
            user_qt_prefs: &user_qt_prefs,
            mobile,
            decentralize,
            safe_search,
            sitelinks: true,
            videos: true,
            news: true,
        })
        .await;

        if let Some(ip_widget) = get_ip_widget(params.q, client_ip.0) {
            results_ctx.insert(String::from("ip_widget"), ip_widget);
        }

        context.insert(String::from("search_results"), json!(results_ctx));
        ANALYTICS.record_query();
        ANALYTICS.record_searcher(&client_ip.0.to_string(), user_agent.0);

        // Settings
        context.insert(String::from("settings"), json!(settings_ctx));
    }

    context.extend(settings_ctx);

    // Analytics
    ANALYTICS.record_visitor(
        &client_ip.0.to_string(),
        user_agent.0,
        &host.to_string(),
        cookie_jar.get("loc").map(|c| c.value()),
    );

    Ok((ContentType::HTML, Template::render("search", &context)))
}

/// One bang target.
#[derive(Serialize, Clone)]
pub struct BangRedirect {
    /// Bang trigger.
    pub title: String,
    /// Bang domain.
    pub domain: String,
    /// Target URL with query.
    pub url: String,
}

/// Finds all known bangs in query.
///
/// Query without bangs is URL encoded into every bang URL.
/// Bang without query goes to the bang domain.
///
/// # Returns
///
/// (query without bangs, redirects). `None` when there is no known bang.
fn multibangs(query: &str) -> Option<(String, Vec<BangRedirect>)> {
    let words: Vec<&str> = query.split_whitespace().collect();
    let bang_candidates: Vec<&str> = words
        .iter()
        .filter(|w| w.starts_with('!'))
        .cloned()
        .collect();

    if bang_candidates.is_empty() {
        return None;
    }

    let mut bangs = Vec::new();
    for token in &bang_candidates {
        let candidate = token[1..].to_lowercase();
        if let Some(bang) = BANGS.get(&candidate) {
            bangs.push(bang);
        }
    }

    if bangs.is_empty() {
        return None;
    }

    let clean_query = words
        .into_iter()
        .filter(|w| !bang_candidates.contains(w))
        .collect::<Vec<_>>()
        .join(" ");

    let encoded_query = urlencoding::encode(&clean_query)
        .into_owned()
        .replace("%2F", "/");

    let mut redirects = Vec::new();
    for bang in bangs {
        let target_url = if clean_query.is_empty() {
            format!("https://{}", bang.d)
        } else {
            bang.u.replace("{{{s}}}", &encoded_query)
        };

        redirects.push(BangRedirect {
            title: bang.t.clone(),
            domain: bang.d.clone(),
            url: target_url,
        });
    }

    Some((clean_query, redirects))
}

/// Counts a search answered from the service worker cache, `POST /count-query`.
#[post("/count-query")]
pub fn count_query(client_ip: ClientIp, user_agent: UserAgent<'_>) -> Status {
    ANALYTICS.record_query();
    ANALYTICS.record_searcher(&client_ip.0.to_string(), user_agent.0);

    Status::NoContent
}

/// Query of [results_htmls].
#[derive(FromForm)]
pub struct ResultsParams<'r> {
    pub t: &'r str,
    pub q: &'r str,
    pub lang: &'r str,
    pub loc: &'r str,
    /// Ask other nodes too.
    pub dec: bool,
}
/// Results as html, `GET /results_html`. Called by search page JS.
///
/// Goggles, quick tune and safe search come from cookies.
#[get("/results_html?<params..>")]
pub async fn results_htmls(
    params: ResultsParams<'_>,
    embedding_service: &State<EmbeddingService>,
    cookie_jar: &CookieJar<'_>,
    user_agent: UserAgent<'_>,
    client_ip: ClientIp,
) -> Template {
    ANALYTICS.record_query();
    ANALYTICS.record_searcher(&client_ip.0.to_string(), user_agent.0);

    let active_goggle_ids = get_goggle_ids(None, Some(cookie_jar));
    let active_goggles = load_goggles(&active_goggle_ids);
    let user_qt_prefs = get_user_qt_prefs(cookie_jar);

    // Is user mobile
    let ua = user_agent.0.to_lowercase();
    let mobile = ua.contains("mobi") || ua.contains("android") || ua.contains("iphone");

    let mut ctx = search_endpoint::run(EndParams {
        t: params.t,
        q: params.q,
        lang: params.lang,
        loc: params.loc,
        embedding_service,
        goggles: active_goggles,
        user_qt_prefs: &user_qt_prefs,
        mobile,
        decentralize: params.dec,
        safe_search: cookie_jar.get("safe").map(|c| c.value()) != Some("0"),
        sitelinks: true,
        videos: true,
        news: true,
    })
    .await;

    // Goggles without built-in goggles
    let user_goggle_count = active_goggle_ids
        .iter()
        .filter(|id| {
            !BUILTIN_GOGGLE_FILES
                .iter()
                .any(|(_, url, _)| url_to_id(url) == **id)
        })
        .count();
    ctx.insert(
        String::from("active_goggle_count"),
        json!(user_goggle_count),
    );
    ctx.insert(
        String::from("query_enc"),
        json!(urlencoding::encode(params.q).into_owned()),
    );
    ctx.insert(String::from("type"), json!(params.t));
    ctx.insert(String::from("lang"), json!(params.lang));
    ctx.insert(String::from("loc"), json!(params.loc));
    ctx.insert(String::from("no_js"), json!(false));
    if cookie_jar.get("newtab").is_some() {
        ctx.insert(String::from("newtab"), json!("target='_blank'"));
    }

    if let Some(ip_widget) = get_ip_widget(params.q, client_ip.0) {
        ctx.insert(String::from("ip_widget"), ip_widget);
    }

    Template::render("search/results", ctx)
}

/// Stored copy of a page, `GET /archive/<id>`.
///
/// Images go through the proxy. `None` (404) when blob doesn't exist.
#[get("/archive/<id>")]
pub async fn view_blob(id: u64) -> Option<RawHtml<String>> {
    let raw_blob = match PRIECO_BLOBS.blobs_ks.get(id.to_le_bytes()) {
        Ok(Some(blob)) => blob,
        _ => return None,
    };

    let proxy_prefix = "/proxy?u=";
    let body_html = decode_blob_to_html_rendered(&raw_blob, proxy_prefix);

    let full_page = format!(
        r#"<!DOCTYPE html>
        <html lang="en">
        <head>
            <meta charset="UTF-8">
            <meta name="viewport" content="width=device-width, initial-scale=1.0">
            <title>PriEco Document: {}</title>
        </head>
        <body>
            {}
        </body>
        </html>"#,
        id, body_html
    );

    Some(RawHtml(full_page))
}

/*
    Analytics (only PriEco purely vibe coded part)
    They don't matter enough, and AI can do a good job in this
*/
/// Number with thousands separators.
fn fmt_num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// Milliseconds for showing, '–' for 0.
fn fmt_ms(ms: f64) -> String {
    if ms <= 0.0 {
        "–".to_string()
    } else if ms < 1.0 {
        "<1 ms".to_string()
    } else if ms < 100.0 {
        format!("{:.1} ms", ms)
    } else if ms < 1000.0 {
        format!("{:.0} ms", ms)
    } else {
        format!("{:.2} s", ms / 1000.0)
    }
}

/// Bytes in B, KB, MB, GB or TB.
fn fmt_bytes(b: u64) -> String {
    /// Byte units.
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} B", b)
    } else {
        format!("{:.1} {}", v, UNITS[i])
    }
}

/// (today, yesterday) from a series that ends with today
fn today_yesterday(series: &[(String, u64)]) -> (u64, u64) {
    let n = series.len();
    let today = series.last().map(|(_, c)| *c).unwrap_or(0);
    let yesterday = if n >= 2 { series[n - 2].1 } else { 0 };
    (today, yesterday)
}

/// SVG bars of daily counts, 300 × 100 view box.
fn bar_series(data: &[(String, u64)]) -> Vec<Value> {
    let n = data.len().max(1) as f64;
    let max = data.iter().map(|(_, c)| *c).max().unwrap_or(0).max(1) as f64;
    let slot = 300.0 / n;

    data.iter()
        .enumerate()
        .map(|(i, (label, c))| {
            let h = (*c as f64 / max * 96.0).max(if *c > 0 { 2.0 } else { 0.6 });
            json!({
                "label": label,
                "count": fmt_num(*c),
                "x": format!("{:.2}", i as f64 * slot + slot * 0.15),
                "w": format!("{:.2}", slot * 0.70),
                "y": format!("{:.2}", 100.0 - h),
                "h": format!("{:.2}", h),
                "last": i + 1 == data.len(),
            })
        })
        .collect()
}

/// About 5 'MM-DD' axis labels, the last one always.
fn x_labels(dates: &[String]) -> Vec<String> {
    let len = dates.len();
    let step = (len / 5).max(1);
    dates
        .iter()
        .enumerate()
        .filter_map(|(i, date)| {
            if i % step == 0 || i == len - 1 {
                Some(date.get(5..).unwrap_or(date).to_string())
            } else {
                None
            }
        })
        .collect()
}

/// Dates of a series.
fn dates_of(data: &[(String, u64)]) -> Vec<String> {
    data.iter().map(|(d, _)| d.clone()).collect()
}

/// SVG polyline points of a latency percentile picked by `pick`. Days without samples are skipped.
fn line_points(
    daily: &[(String, LatencySummary)],
    max: f64,
    pick: impl Fn(&LatencySummary) -> f64,
) -> String {
    let n = daily.len();
    let step = if n > 1 { 300.0 / (n as f64 - 1.0) } else { 0.0 };

    daily
        .iter()
        .enumerate()
        .filter(|(_, d)| d.1.count > 0)
        .map(|(i, d)| {
            let y = 96.0 - pick(&d.1) / max * 92.0;
            format!("{:.1},{:.1}", i as f64 * step, y)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `part` of `whole` in percent, '–' when `whole` is 0.
fn pct(part: u64, whole: u64) -> String {
    if whole == 0 {
        "–".to_string()
    } else {
        format!("{:.1}%", (part as f64 / whole as f64 * 100.0).min(100.0))
    }
}

/// `a` divided by `b` with one decimal, '–' when `b` is 0.
fn ratio(a: u64, b: u64) -> String {
    if b == 0 {
        "–".to_string()
    } else {
        format!("{:.1}", a as f64 / b as f64)
    }
}

/// Today's value of a counter.
fn today_count(name: &str) -> u64 {
    today_yesterday(&ANALYTICS.counter_series(name, 1)).0
}

/// Analytics page, `GET /stats`.
///
/// Index size, then analytics (reach, impressions, engagement, API) and telemetry (latency, federation, mini crawler).
#[get("/stats")]
pub async fn stats(client_ip: ClientIp, cookie_jar: &CookieJar<'_>, host: &Host<'_>) -> Template {
    ANALYTICS.flush();

    // Index
    let index_size_raw: u64 = match TANTIVY_INDEX.reader() {
        Ok(reader) => reader
            .searcher()
            .segment_readers()
            .iter()
            .map(|s| s.num_docs() as u64)
            .sum(),
        Err(_) => 0,
    };

    let index_display = if index_size_raw >= 1_000_000_000 {
        (
            format!("{:.2}", index_size_raw as f64 / 1_000_000_000.0),
            "B",
        )
    } else if index_size_raw >= 1_000_000 {
        (format!("{:.2}", index_size_raw as f64 / 1_000_000.0), "M")
    } else if index_size_raw >= 1_000 {
        (format!("{:.1}", index_size_raw as f64 / 1_000.0), "K")
    } else {
        (index_size_raw.to_string(), "")
    };

    // Reach and impressions
    let (visitors_today, _, pageviews_today, _) = ANALYTICS.visitor_stats();
    let visitor_days = ANALYTICS.daily_visitors(30);

    let countries: Vec<Value> = ANALYTICS
        .top_countries()
        .into_iter()
        .take(10)
        .map(|(cc, count)| {
            let (name, flag) = country_info(&cc);
            json!({ "flag": flag, "name": name, "pct": pct(count, visitors_today) })
        })
        .collect();

    // Engagement
    let search_days = ANALYTICS.daily_queries(30);
    let search_today = today_yesterday(&search_days).0;
    let searchers_today = ANALYTICS.unique_series("searchers", 1)[0].1;
    let engaged = searchers_today.min(visitors_today);

    // API
    let (api_today, _) = ANALYTICS.api_stats_today_yesterday();
    let api_days = ANALYTICS.daily_api_requests(30);

    // CSE
    let cse_days = ANALYTICS.counter_series("cse_queries", 30);
    let cse_searchers = ANALYTICS.unique_series("cse_searchers", 1)[0].1;
    let cse = json!({
        "searches_today": fmt_num(today_yesterday(&cse_days).0),
        "searchers_today": fmt_num(cse_searchers),
        "visitors_today": fmt_num(ANALYTICS.unique_series("cse_visitors", 1)[0].1),
        "pageviews_today": fmt_num(ANALYTICS.counter_series("cse_pageviews", 1)[0].1),
        "sites_today": fmt_num(ANALYTICS.unique_series("cse_sites", 1)[0].1),
        "per_searcher": ratio(today_yesterday(&cse_days).0, cse_searchers),
        "bars": bar_series(&cse_days),
        "x_labels": x_labels(&dates_of(&cse_days)),
    });

    // Latency
    let lat_core = ANALYTICS.latency_summary(Stage::Core, 7);

    let lat_rows: Vec<Value> = Stage::ALL
        .iter()
        .map(|s| (*s, ANALYTICS.latency_summary(*s, 7)))
        .filter(|(_, sum)| sum.count > 0)
        .map(|(stage, s)| {
            json!({
                "name": stage.label(),
                "p50": fmt_ms(s.p50),
                "p95": fmt_ms(s.p95),
                "p99": fmt_ms(s.p99),
            })
        })
        .collect();

    let work_rows: Vec<Value> = SEARCH_WORK
        .iter()
        .map(|kind| (*kind, ANALYTICS.work_summary(*kind, 7)))
        .filter(|(_, w)| w.count > 0)
        .map(|(kind, w)| {
            let (name, fmt): (&str, fn(f64) -> String) = match kind {
                Work::CpuNs => ("CPU time", |v| fmt_ms(v / 1e6)),
                Work::GpuNs => ("GPU time", |v| fmt_ms(v / 1e6)),
                Work::ReadBytes => ("Read from disk", |v| fmt_bytes(v.round() as u64)),
                Work::AllocBytes => ("Memory allocated", |v| fmt_bytes(v.round() as u64)),
                Work::EmbedTokens => ("Embedder tokens", |v| fmt_num(v.round() as u64)),
                Work::RerankTokens => ("Reranker tokens", |v| fmt_num(v.round() as u64)),
                _ => ("Vectors scored", |v| fmt_num(v.round() as u64)),
            };
            json!({
                "name": name,
                "avg": fmt(w.avg),
                "p50": fmt(w.p50),
                "p95": fmt(w.p95),
                "p99": fmt(w.p99),
            })
        })
        .collect();

    let lat_daily = ANALYTICS.latency_daily(Stage::Core, 30);
    let lat_trend_max = lat_daily
        .iter()
        .map(|(_, s)| s.p99)
        .fold(0.0_f64, f64::max)
        .max(0.001);
    let lat_trend = json!({
        "p50": line_points(&lat_daily, lat_trend_max, |s| s.p50),
        "p95": line_points(&lat_daily, lat_trend_max, |s| s.p95),
        "p99": line_points(&lat_daily, lat_trend_max, |s| s.p99),
        "max": fmt_ms(lat_trend_max),
    });

    // Federation
    let (peers_online, avg_fill) = {
        let cache = PROFILE_CACHE.read();
        let fill_sum: f64 = cache
            .values()
            .map(|profile| {
                let ones: u32 = profile.keyword.bits.iter().map(|b| b.count_ones()).sum();
                ones as f64 / (profile.keyword.bits.len().max(1) * 8) as f64 * 100.0
            })
            .sum();
        let n = cache.len();
        (n, if n == 0 { 0.0 } else { fill_sum / n as f64 })
    };

    let served = ANALYTICS.counter_series("p2p_served", 30);
    let sent_today = today_count("p2p_sent");
    let peer_rtt = ANALYTICS.latency_summary(Stage::PeerRtt, 7);

    let p2p = json!({
        "peers_online": peers_online,
        "bloom_saturated": peers_online > 0 && avg_fill > 90.0,
        "served_today": fmt_num(today_yesterday(&served).0),
        "sent_today": fmt_num(sent_today),
        "success": pct(today_count("p2p_sent_ok"), sent_today),
        "joined_today": today_count("p2p_peer_joined"),
        "left_today": today_count("p2p_peer_left"),
        "rtt_p95": fmt_ms(peer_rtt.p95),
        "bars": bar_series(&served),
        "x_labels": x_labels(&dates_of(&served)),
    });

    // Mini crawler
    let w_pages = ANALYTICS.counter_series("worker_pages", 30);
    let w_pages_today = today_yesterday(&w_pages).0;
    let w_issued_today = today_count("worker_urls_issued");

    let crawler = json!({
        "pages_today": fmt_num(w_pages_today),
        "workers_today": fmt_num(ANALYTICS.unique_series("workers", 1)[0].1),
        "batches_today": fmt_num(today_count("worker_batches")),
        "issued_today": fmt_num(w_issued_today),
        "yield": pct(w_pages_today, w_issued_today),
        "data_today": fmt_bytes(today_count("worker_bytes")),
        "bars": bar_series(&w_pages),
        "x_labels": x_labels(&dates_of(&w_pages)),
    });

    let mut context: HashMap<String, Value> = HashMap::from([
        (String::from("index_size"), json!(index_display.0)),
        (String::from("index_unit"), json!(index_display.1)),
        (
            String::from("tree"),
            crate::routes::stats_tree::scene(index_size_raw),
        ),
        // reach, impressions
        (
            String::from("visitors_today"),
            json!(fmt_num(visitors_today)),
        ),
        (
            String::from("visitor_bars"),
            json!(bar_series(&visitor_days)),
        ),
        (
            String::from("visitor_x_labels"),
            json!(x_labels(&dates_of(&visitor_days))),
        ),
        (String::from("countries"), json!(countries)),
        (
            String::from("pageviews_today"),
            json!(fmt_num(pageviews_today)),
        ),
        (
            String::from("pages_per_visitor"),
            json!(ratio(pageviews_today, visitors_today)),
        ),
        // engagement
        (String::from("search_today"), json!(fmt_num(search_today))),
        (String::from("search_bars"), json!(bar_series(&search_days))),
        (
            String::from("search_x_labels"),
            json!(x_labels(&dates_of(&search_days))),
        ),
        (
            String::from("searchers_today"),
            json!(fmt_num(searchers_today)),
        ),
        (
            String::from("engagement"),
            json!(pct(engaged, visitors_today)),
        ),
        (
            String::from("bounce"),
            json!(pct(visitors_today - engaged, visitors_today)),
        ),
        (
            String::from("searches_per_searcher"),
            json!(ratio(search_today, searchers_today)),
        ),
        // api
        (String::from("api_today"), json!(fmt_num(api_today))),
        (String::from("api_bars"), json!(bar_series(&api_days))),
        // cse
        (String::from("cse"), cse),
        // latency
        (String::from("lat_has_data"), json!(lat_core.count > 0)),
        (String::from("lat_p50"), json!(fmt_ms(lat_core.p50))),
        (String::from("lat_p95"), json!(fmt_ms(lat_core.p95))),
        (String::from("lat_p99"), json!(fmt_ms(lat_core.p99))),
        (String::from("lat_rows"), json!(lat_rows)),
        (String::from("work_rows"), json!(work_rows)),
        (String::from("lat_trend"), lat_trend),
        (
            String::from("lat_x_labels"),
            json!(x_labels(
                &lat_daily
                    .iter()
                    .map(|(d, _)| d.clone())
                    .collect::<Vec<String>>()
            )),
        ),
        // federation, mini crawler
        (String::from("p2p"), p2p),
        (String::from("crawler"), crawler),
    ]);

    settings::run(&mut context, &Some(client_ip.0), cookie_jar, host);
    Template::render("web/analytics", context)
}

/// Settings html, `GET /settings_html`.
///
/// Shows how many searches were done on PriEco, from 'prieco_searches' and 'all_searches' cookies.
#[get("/settings_html")]
pub fn settings_htmls(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    let mut context: HashMap<String, RocketValue> = HashMap::new();

    if !cookie_jar.get("index").is_some() {
        context.insert(
            String::from("prieco_user_stats"),
            json!(
                (format!(
                    "{:.2}",
                    cookie_jar
                        .get("prieco_searches")
                        .and_then(|c| c.value().parse::<u64>().ok())
                        .unwrap_or(1) as f64
                        / cookie_jar
                            .get("all_searches")
                            .and_then(|c| c.value().parse::<u64>().ok())
                            .unwrap_or(1) as f64
                        * 100.0
                ))
            ),
        );
    } else {
        context.insert(String::from("prieco_user_stats"), json!(100.0));
    }

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("shared/settings", &context)
}

/// Settings form without JS. Missing checkbox means off.
#[derive(FromForm)]
pub struct SettingsForm<'r> {
    newtab: Option<&'r str>,
    index: Option<&'r str>,
    theme: Option<&'r str>,
    lang: Option<&'r str>,
    loc: Option<&'r str>,
    js: Option<&'r str>,
    post: Option<&'r str>,
    safe: Option<&'r str>,
}
/// Saves settings without JS, `POST /settings_update`.
///
/// # Returns
///
/// Redirect to home page.
#[post("/settings_update", data = "<form>")]
pub fn settings_update(form: Form<SettingsForm<'_>>, cookie_jar: &CookieJar<'_>) -> Redirect {
    // Helpers
    let remove_cookie = |name: &str| {
        let mut cookie = Cookie::from(name.to_string());
        cookie.set_path("/");
        cookie_jar.remove(cookie);
    };

    let add_cookie = |name: &str, value: &str| {
        set_cookie(
            cookie_jar,
            name.to_string(),
            value.to_string(),
            true,
            true,
            true,
        );
    };

    if form.newtab.is_some() {
        add_cookie("newtab", "1");
    } else {
        remove_cookie("newtab");
    }

    if form.index.is_some() {
        add_cookie("index", "1");
    } else {
        remove_cookie("index");
    }

    if let Some(theme) = form.theme {
        if theme == "system" {
            remove_cookie("theme");
        } else {
            add_cookie("theme", theme);
        }
    }

    if let Some(lang) = form.lang {
        add_cookie("lang", lang);
    }

    if let Some(loc) = form.loc {
        add_cookie("loc", loc);
    }

    if form.js.is_some() {
        add_cookie("js", "1");
    } else {
        remove_cookie("js");
    }

    if form.post.is_some() {
        add_cookie("post", "1");
    } else {
        remove_cookie("post");
    }

    if form.safe.is_some() {
        remove_cookie("safe");
    } else {
        add_cookie("safe", "0");
    }

    Redirect::to(uri!("/"))
}

/// Query of [set_preferences]. 1 turns option on, other numbers off.
#[derive(FromForm)]
pub struct SetPrefParams {
    pub lang: Option<String>,
    pub loc: Option<String>,
    pub theme: Option<String>,
    pub newtab: Option<u8>,
    pub js: Option<u8>,
    pub index: Option<u8>,
    pub post: Option<u8>,
    /// Local page to go back to.
    pub return_to: Option<String>,
}
/// Saves settings from URL, `GET /set`. Used by browser extension.
///
/// # Returns
///
/// Redirect to `return_to`, only [local][local_redirect], or home page.
#[get("/set?<params..>")]
pub fn set_preferences(params: SetPrefParams, cookie_jar: &CookieJar<'_>) -> Redirect {
    let apply_cookie = |name: &str, value: String| {
        cookie_jar.add(
            Cookie::build((name.to_string(), value))
                .path("/")
                .same_site(SameSite::Strict)
                .secure(true)
                .max_age(Duration::days(365))
                .build(),
        );
    };
    let remove_cookie = |name: &str| {
        let mut cookie = Cookie::from(name.to_string());
        cookie.set_path("/");
        cookie_jar.remove(cookie);
    };

    if let Some(v) = params.lang {
        apply_cookie("lang", v);
    }
    if let Some(v) = params.loc {
        apply_cookie("loc", v);
    }
    if let Some(v) = params.theme {
        apply_cookie("theme", v);
    }

    if let Some(v) = params.newtab {
        if v == 1 {
            apply_cookie("newtab", "1".to_string());
        } else {
            remove_cookie("newtab");
        }
    }

    if let Some(v) = params.js {
        if v == 1 {
            apply_cookie("js", "1".to_string());
        } else {
            remove_cookie("js");
        }
    }

    if let Some(v) = params.index {
        if v == 1 {
            apply_cookie("index", "1".to_string());
        } else {
            remove_cookie("index");
        }
    }

    if let Some(v) = params.post {
        if v == 1 {
            apply_cookie("post", "1".to_string());
        } else {
            remove_cookie("post");
        }
    }

    let redirect_url = match params.return_to {
        Some(url) => local_redirect(&url),
        None => String::from("/"),
    };

    Redirect::to(redirect_url)
}

/// PriEco privacy policy, `GET /privacy`.
#[get("/privacy")]
pub fn privacy(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    let mut context: HashMap<String, RocketValue> =
        HashMap::from([(String::from("title_query"), json!("Privacy Policy | "))]);

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("legal/privacy", context)
}

/// PriEco Web Discovery privacy policy, `GET /privacy-ext`.
#[get("/privacy-ext")]
pub fn ext_privacy(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    let mut context: HashMap<String, RocketValue> =
        HashMap::from([(String::from("title_query"), json!("Privacy Policy | "))]);

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("ext/privacy", context)
}

/// URL submit page, `GET /submit`.
#[get("/submit")]
pub fn submit(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    let mut context: HashMap<String, RocketValue> =
        HashMap::from([(String::from("title_query"), json!("Submit | "))]);

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("search/submit", context)
}

/// Submitted URLs, one per line.
#[derive(FromForm)]
pub struct SubmitForm {
    message: String,
}

/// Payload for the crawler.
#[derive(Serialize)]
struct PageDataPayload {
    page_url: String,
    links: Vec<String>,
}

/// Sends URLs to the crawler on port 8090.
pub async fn send_to_crawler(links: Vec<String>) -> Result<(), String> {
    let payload = PageDataPayload {
        page_url: "user-submission".to_string(),
        links,
    };

    let client = reqwest::Client::new();
    let res = client
        .post("http://0.0.0.0:8090/user-submission")
        .json(&payload)
        .send()
        .await;

    match res {
        Ok(response) if response.status().is_success() => Ok(()),
        Ok(response) => Err(format!(
            "Crawler rejected the payload: {}",
            response.status()
        )),
        Err(e) => Err(format!("Failed to reach crawler: {}", e)),
    }
}

/// Sends submitted URLs to the crawler on port 8090, `POST /submit`.
///
/// # Returns
///
/// Text saying if crawler accepted them.
#[post("/submit", data = "<form>")]
pub async fn submit_post(form: Form<SubmitForm>) -> String {
    let links: Vec<String> = form
        .message
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();

    match send_to_crawler(links).await {
        Ok(()) => "Successfully sent to crawler!".to_string(),
        Err(e) => e,
    }
}

/// IndexNow submission.
#[derive(Deserialize)]
#[serde(crate = "rocket::serde", rename_all = "camelCase")]
pub struct IndexNow {
    host: String,
    key: String,
    key_location: Option<String>,
    url_list: Vec<String>,
}

/// IndexNow bulk, `POST /indexnow`. URLs go to own crawler only.
///
/// # Returns
///
/// 200 accepted, 400 bad URL count, 403 key mismatch, 422 bad key format or URL outside host or key folder, 503 crawler down.
#[post("/indexnow", data = "<batch>")]
pub async fn indexnow_post(batch: Json<IndexNow>) -> Status {
    let IndexNow {
        host,
        key,
        key_location,
        url_list,
    } = batch.into_inner();
    let host = host.to_lowercase();

    // Key file
    let key_url = key_location.unwrap_or_else(|| format!("https://{host}/{key}.txt"));

    // Key format and URL count
    let key_check = key.len() >= 8
        && key.len() <= 128
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let count_check = !url_list.is_empty() && url_list.len() <= 10_000;

    if !key_check {
        return Status::UnprocessableEntity;
    }

    if !count_check {
        return Status::BadRequest;
    }

    // Key file and all URLs must be on the host
    if !host.trim_matches('.').contains('.') {
        return Status::UnprocessableEntity;
    }

    // Key is valid only for URLs in its folder
    let Ok(key_folder) = url::Url::parse(&key_url).and_then(|url| url.join(".")) else {
        return Status::UnprocessableEntity;
    };

    for link in url_list.iter().chain([&key_url]) {
        let Ok(link) = url::Url::parse(link) else {
            return Status::UnprocessableEntity;
        };

        let http = link.scheme() == "http" || link.scheme() == "https";
        let folder = link.path().starts_with(key_folder.path());
        if !http || !folder || link.domain() != Some(host.as_str()) {
            return Status::UnprocessableEntity;
        }
    }

    // Download key file
    let key_file = CLIENT
        .get(key_url)
        .timeout(STD_DURATION::from_secs(10))
        .send()
        .await
        .and_then(|res| res.error_for_status());

    let Ok(mut key_file) = key_file else {
        return Status::Forbidden;
    };

    // Same key inside proves the sender owns the site
    let Ok(Some(content)) = key_file.chunk().await else {
        return Status::Forbidden;
    };

    if content.trim_ascii() != key.as_bytes() {
        return Status::Forbidden;
    }

    match send_to_crawler(url_list).await {
        Ok(()) => Status::Ok,
        Err(_) => Status::ServiceUnavailable,
    }
}

/// IndexNow single URL, `GET /indexnow?url=..&key=..`, same as [indexnow_post].
#[allow(non_snake_case)]
#[get("/indexnow?<url>&<key>&<keyLocation>")]
pub async fn indexnow_get(url: String, key: String, keyLocation: Option<String>) -> Status {
    let host = url::Url::parse(&url)
        .ok()
        .and_then(|u| u.domain().map(String::from))
        .unwrap_or_default();

    indexnow_post(Json(IndexNow {
        host,
        key,
        key_location: keyLocation,
        url_list: vec![url],
    }))
    .await
}

/// Search API offer, `GET /api` without `q`.
#[get("/api", rank = 2)]
pub fn api_page(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    let pages: u64 = match TANTIVY_INDEX.reader() {
        Ok(reader) => reader.searcher().num_docs(),
        Err(_) => 0,
    };
    let pages_display = if pages >= 1_000_000_000 {
        format!("{:.1} billion", pages as f64 / 1_000_000_000.0)
    } else if pages >= 1_000_000 {
        format!("{} million", pages / 1_000_000)
    } else if pages > 0 {
        pages.to_string()
    } else {
        String::new()
    };

    let mut context: HashMap<String, RocketValue> = HashMap::from([
        (String::from("title_query"), json!("Search API | ")),
        (String::from("pages"), json!(pages_display)),
        (String::from("polar_url"), json!(POLAR_URL)),
        (String::from("no_js"), json!(cookie_jar.get("js").is_some())),
    ]);

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("b2b/api", context)
}

/// MCP server offer, `GET /mcp` that accepts HTML. MCP clients get [crate::routes::mcp::mcp_get].
#[get("/mcp", format = "text/html")]
pub fn mcp_page(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    let mut context: HashMap<String, RocketValue> = HashMap::from([
        (String::from("title_query"), json!("MCP | ")),
        (String::from("polar_url"), json!(POLAR_URL)),
        (String::from("no_js"), json!(cookie_jar.get("js").is_some())),
    ]);

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("b2b/mcp", context)
}

/// PriEco roadmap, `GET /roadmap`.
#[get("/roadmap")]
pub fn roadmap(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    let mut context: HashMap<String, RocketValue> =
        HashMap::from([(String::from("title_query"), json!("Roadmap | "))]);

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("web/roadmap", context)
}

/// Like or dislike of a roadmap feature.
#[derive(Deserialize)]
#[serde(crate = "rocket::serde")]
pub struct RoadmapVote {
    pub feature: String,
    pub is_like: bool,
}
/// Sends roadmap vote as a Signal message, `POST /roadmap/vote`.
///
/// # Returns
///
/// 200 when sent, 500 when Signal env is missing or sending failed.
#[post("/roadmap/vote", format = "json", data = "<vote>")]
pub async fn submit_roadmap_vote(vote: Json<RoadmapVote>) -> Status {
    let signal_bot_number = match std::env::var("SIGNAL_BOT_NUMBER") {
        Ok(key) => key,
        Err(_) => {
            eprintln!("{} Warning: SIGNAL_BOT_NUMBER is missing!", get_datetime());

            return Status::InternalServerError;
        }
    };

    let signal_recipient_number = match std::env::var("SIGNAL_RECIPIENT_NUMBER") {
        Ok(key) => key,
        Err(_) => {
            eprintln!(
                "{} Warning: SIGNAL_RECIPIENT_NUMBER is missing!",
                get_datetime()
            );

            return Status::InternalServerError;
        }
    };

    let vote_emoji = if vote.is_like { "👍" } else { "👎" };
    let signal_message = format!(
        "**PriEco Roadmap Vote**\n**Feature:** {}\n**Vote:** {}",
        vote.feature, vote_emoji
    );

    let payload = serde_json::json!({
        "message": signal_message,
        "number": signal_bot_number,
        "recipients": [signal_recipient_number],
        "text_mode": "styled",
    });

    match reqwest::Client::new()
        .post("http://localhost:8071/v2/send")
        .json(&payload)
        .send()
        .await
    {
        Ok(response) => {
            let status = response.status();
            if status.is_success() {
                println!("Vote for '{}' successfully sent to Signal!", vote.feature);
                Status::Ok
            } else {
                let error_text = response.text().await.unwrap_or_default();
                println!(
                    "{} Signal API Error ({}): {}",
                    get_datetime(),
                    status,
                    error_text
                );
                Status::InternalServerError
            }
        }
        Err(e) => {
            println!(
                "{} Failed to send vote to Signal (Timeout/Network): {}",
                get_datetime(),
                e
            );
            Status::InternalServerError
        }
    }
}

/// Goggles store, `GET /goggles`. Starts refresh of stale goggles in background.
#[get("/goggles")]
pub fn goggles(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    tokio::spawn(async {
        refresh_stale_goggles().await;
    });

    let mut context: HashMap<String, RocketValue> =
        HashMap::from([(String::from("title_query"), json!("Goggles | "))]);

    context.insert(String::from("no_js"), json!(cookie_jar.get("js").is_some()));

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("search/goggles", context)
}

/// Downloads a goggle and turns it on, `GET /goggles/load?url=`.
///
/// # Returns
///
/// Redirect to goggles store.
#[get("/goggles/load?<url>")]
pub async fn load_goggle(url: String, cookie_jar: &CookieJar<'_>) -> Redirect {
    let goggle = fetch_and_store(url).await;

    if goggle.id != 0 {
        let mut ids: Vec<u64> = cookie_jar
            .get("active_goggles")
            .map(|c| {
                c.value()
                    .split(',')
                    .filter_map(|p| p.trim().parse().ok())
                    .collect()
            })
            .unwrap_or_default();

        if !ids.contains(&goggle.id) {
            ids.push(goggle.id);
        }

        let joined = ids
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");

        set_cookie(
            cookie_jar,
            String::from("active_goggles"),
            joined,
            true,
            true,
            true,
        );
    }

    Redirect::to("/goggles")
}

/// Sets active goggles, `GET /goggles/apply?ids=`. No ids turns all off.
///
/// # Returns
///
/// Redirect to goggles store.
#[get("/goggles/apply?<ids>")]
pub fn apply_goggles(ids: Option<Vec<u64>>, cookie_jar: &CookieJar<'_>) -> Redirect {
    let ids = ids.unwrap_or_default();

    if ids.is_empty() {
        let mut cookie = Cookie::from("active_goggles");
        cookie.set_path("/");
        cookie_jar.remove(cookie);
    } else {
        let joined = ids
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");

        set_cookie(
            cookie_jar,
            String::from("active_goggles"),
            joined,
            true,
            true,
            true,
        );
    }

    Redirect::to("/goggles")
}

/// Switches web search type, `GET /goggles/type?id=&q=`.
///
/// Web search types are [built-in goggles][BUILTIN_GOGGLE_FILES], only one of them is on.
/// Swaps the active built-in goggle for `id`, 0 is General (none).
/// Goggles from the store aren't touched, they combine with every type.
/// Saved for a year, so new searches keep the type.
///
/// # Returns
///
/// Redirect to web search of `q`.
#[get("/goggles/type?<id>&<q>")]
pub fn web_type(id: u64, q: &str, cookie_jar: &CookieJar<'_>) -> Redirect {
    let builtin_ids: Vec<u64> = BUILTIN_GOGGLE_FILES
        .iter()
        .map(|(_, url, _)| url_to_id(url))
        .collect();

    // Active goggles without built-in
    let mut ids: Vec<u64> = get_goggle_ids(None, Some(cookie_jar));
    ids.retain(|i| !builtin_ids.contains(i));

    if builtin_ids.contains(&id) {
        ids.push(id);
    }

    // Save
    if ids.is_empty() {
        let mut cookie = Cookie::from("active_goggles");
        cookie.set_path("/");
        cookie_jar.remove(cookie);
    } else {
        let joined = ids
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");

        set_cookie(
            cookie_jar,
            String::from("active_goggles"),
            joined,
            true,
            true,
            true,
        );
    }

    Redirect::to(format!("/search?t=all&q={}", encode(q)))
}

/// Text of a built-in goggle, `GET /goggles/<file>`. 404 for others.
#[get("/goggles/<file>")]
pub fn builtin_goggle(file: &str) -> Option<(ContentType, &'static str)> {
    BUILTIN_GOGGLE_FILES
        .iter()
        .find(|(_, url, _)| url.ends_with(&format!("/goggles/{}", file)))
        .map(|(_, _, text)| (ContentType::Plain, *text))
}

/// CSS that tints results of a goggle, `GET /static/css/goggles_tint.css.hbs`.
///
/// Invalid color is '14141E', class name keeps only letters, digits, '-' and '_'.
#[get("/static/css/goggles_tint.css.hbs?<tint>&<target>")]
pub fn goggles_tint(tint: Option<&str>, target: Option<&str>) -> (ContentType, String) {
    let hex = validate_hex(tint.unwrap_or("14141E")).unwrap_or_else(|| String::from("14141E"));
    let target: String = target
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let css = format!(".{target} {{ background-color: #{hex}66; }}");

    (ContentType::CSS, css)
}

/// 6 digit hex color without '#', `None` if invalid.
fn validate_hex(hex: &str) -> Option<String> {
    let hex = hex.trim_start_matches('#');
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hex.to_string())
    } else {
        None
    }
}

/// Quick tune form.
#[derive(FromForm)]
pub struct QtUpdateForm {
    /// Local page to go back to.
    return_url: String,
    /// Domain → 'boost', 'downrank', 'discard' or anything else to reset.
    prefs: HashMap<String, String>,
}

/// Saves quick tune choices to 'prieco_qt_prefs' cookie, `POST /quick_tune_update`.
///
/// # Returns
///
/// Redirect to `return_url`, only local.
#[post("/quick_tune_update", data = "<form>")]
pub fn update_qt(form: Form<QtUpdateForm>, cookie_jar: &CookieJar<'_>) -> Redirect {
    let mut user_prefs = cookie_jar
        .get("prieco_qt_prefs")
        .and_then(|c| serde_json::from_str::<UserQtPrefs>(c.value()).ok())
        .unwrap_or_default();

    for (domain, action) in form.prefs.iter() {
        user_prefs.boost.retain(|d| d != domain);
        user_prefs.downrank.retain(|d| d != domain);
        user_prefs.discard.retain(|d| d != domain);

        match action.as_str() {
            "boost" => user_prefs.boost.push(domain.clone()),
            "downrank" => user_prefs.downrank.push(domain.clone()),
            "discard" => user_prefs.discard.push(domain.clone()),
            _ => {}
        }
    }

    let cookie_str = serde_json::to_string(&user_prefs).unwrap();
    let mut cookie = Cookie::new("prieco_qt_prefs", cookie_str);
    cookie.set_path("/");
    cookie.set_max_age(rocket::time::Duration::days(365));
    cookie_jar.add(cookie);

    Redirect::to(local_redirect(&form.return_url))
}

/// Goggle file download.
pub struct QuickTuneExport(String);

impl<'r, 'o: 'r> Responder<'r, 'o> for QuickTuneExport {
    fn respond_to(self, _: &'r Request<'_>) -> RocketResult<'o> {
        Response::build()
            .header(ContentType::Plain)
            .header(Header::new(
                "Content-Disposition",
                "attachment; filename=\"my_prieco.goggle\"",
            ))
            .sized_body(self.0.len(), Cursor::new(self.0))
            .ok()
    }
}

/// Quick tune as goggle file 'my_prieco.goggle', `GET /quick_tune/export`.
#[get("/quick_tune/export")]
pub fn export_quick_tune(cookie_jar: &CookieJar<'_>) -> QuickTuneExport {
    let user_qt_prefs = get_user_qt_prefs(cookie_jar);

    let mut out = String::new();
    out.push_str("! name: My PriEco Goggle\n");
    out.push_str("! description: Exported Goggle\n");
    out.push_str("! public: false\n\n");

    for domain in &user_qt_prefs.boost {
        out.push_str(&format!("$boost=3,site={}\n", domain));
    }
    for domain in &user_qt_prefs.downrank {
        out.push_str(&format!("$downrank=3,site={}\n", domain));
    }
    for domain in &user_qt_prefs.discard {
        out.push_str(&format!("$discard,site={}\n", domain));
    }

    QuickTuneExport(out)
}

/// Big thank you for money transfer, usually donation. `GET /thanks`
#[get("/thanks")]
pub fn thanks(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    let mut context: HashMap<String, RocketValue> =
        HashMap::from([(String::from("title_query"), json!("Thank You! | "))]);

    settings::run(&mut context, &None, cookie_jar, host);

    Template::render("legal/thanks", context)
}

/* Helper functions */
/// Country name and flag of a country code. Case insensitive.
///
/// # Returns
///
/// ('Unknown', '🏳') for unknown codes.
pub fn country_info(code: &str) -> (&'static str, &'static str) {
    match code.to_lowercase().as_str() {
        "af" => ("Afghanistan", "🇦🇫"),
        "za" => ("South Africa", "🇿🇦"),
        "al" => ("Albania", "🇦🇱"),
        "dz" => ("Algeria", "🇩🇿"),
        "ad" => ("Andorra", "🇦🇩"),
        "ao" => ("Angola", "🇦🇴"),
        "ai" => ("Anguilla", "🇦🇮"),
        "aq" => ("Antarctica", "🇦🇶"),
        "ag" => ("Antigua and Barbuda", "🇦🇬"),
        "ar" => ("Argentina", "🇦🇷"),
        "am" => ("Armenia", "🇦🇲"),
        "aw" => ("Aruba", "🇦🇼"),
        "au" => ("Australia", "🇦🇺"),
        "az" => ("Azerbaijan", "🇦🇿"),
        "bs" => ("Bahamas", "🇧🇸"),
        "bh" => ("Bahrain", "🇧🇭"),
        "bd" => ("Bangladesh", "🇧🇩"),
        "bb" => ("Barbados", "🇧🇧"),
        "by" => ("Belarus", "🇧🇾"),
        "be" => ("Belgium", "🇧🇪"),
        "bz" => ("Belize", "🇧🇿"),
        "bj" => ("Benin", "🇧🇯"),
        "bm" => ("Bermuda", "🇧🇲"),
        "bt" => ("Bhutan", "🇧🇹"),
        "bo" => ("Bolivia", "🇧🇴"),
        "ba" => ("Bosnia and Herzegovina", "🇧🇦"),
        "bw" => ("Botswana", "🇧🇼"),
        "bv" => ("Bouvet Island", "🇧🇻"),
        "br" => ("Brazil", "🇧🇷"),
        "io" => ("British Indian Ocean Territory", "🇮🇴"),
        "bn" => ("Brunei", "🇧🇳"),
        "bg" => ("Bulgaria", "🇧🇬"),
        "bf" => ("Burkina Faso", "🇧🇫"),
        "bi" => ("Burundi", "🇧🇮"),
        "kh" => ("Cambodia", "🇰🇭"),
        "cm" => ("Cameroon", "🇨🇲"),
        "ca" => ("Canada", "🇨🇦"),
        "cv" => ("Cape Verde", "🇨🇻"),
        "ky" => ("Cayman Islands", "🇰🇾"),
        "cf" => ("Central African Republic", "🇨🇫"),
        "td" => ("Chad", "🇹🇩"),
        "cl" => ("Chile", "🇨🇱"),
        "cn" => ("China", "🇨🇳"),
        "cx" => ("Christmas Island", "🇨🇽"),
        "cc" => ("Cocos (Keeling) Islands", "🇨🇨"),
        "co" => ("Colombia", "🇨🇴"),
        "km" => ("Comoros", "🇰🇲"),
        "cg" => ("Republic of the Congo", "🇨🇬"),
        "cd" => ("Democratic Republic of the Congo", "🇨🇩"),
        "ck" => ("Cook Islands", "🇨🇰"),
        "cr" => ("Costa Rica", "🇨🇷"),
        "ci" => ("Ivory Coast", "🇨🇮"),
        "hr" => ("Croatia", "🇭🇷"),
        "cu" => ("Cuba", "🇨🇺"),
        "cy" => ("Cyprus", "🇨🇾"),
        "cz" => ("Czech Republic", "🇨🇿"),
        "dk" => ("Denmark", "🇩🇰"),
        "at" => ("Austria", "🇦🇹"),
        "de" => ("Germany", "🇩🇪"),
        "dj" => ("Djibouti", "🇩🇯"),
        "dm" => ("Dominica", "🇩🇲"),
        "do" => ("Dominican Republic", "🇩🇴"),
        "ec" => ("Ecuador", "🇪🇨"),
        "eg" => ("Egypt", "🇪🇬"),
        "sv" => ("El Salvador", "🇸🇻"),
        "gq" => ("Equatorial Guinea", "🇬🇶"),
        "er" => ("Eritrea", "🇪🇷"),
        "ee" => ("Estonia", "🇪🇪"),
        "et" => ("Ethiopia", "🇪🇹"),
        "fk" => ("Falkland Islands", "🇫🇰"),
        "fo" => ("Faroe Islands", "🇫🇴"),
        "fj" => ("Fiji", "🇫🇯"),
        "fi" => ("Finland", "🇫🇮"),
        "fr" => ("France", "🇫🇷"),
        "gb" => ("United Kingdom", "🇬🇧"),
        "gf" => ("French Guiana", "🇬🇫"),
        "pf" => ("French Polynesia", "🇵🇫"),
        "tf" => ("French Southern Territories", "🇹🇫"),
        "ga" => ("Gabon", "🇬🇦"),
        "gm" => ("Gambia", "🇬🇲"),
        "ge" => ("Georgia", "🇬🇪"),
        "gh" => ("Ghana", "🇬🇭"),
        "gi" => ("Gibraltar", "🇬🇮"),
        "gr" => ("Greece", "🇬🇷"),
        "gl" => ("Greenland", "🇬🇱"),
        "gd" => ("Grenada", "🇬🇩"),
        "gp" => ("Guadeloupe", "🇬🇵"),
        "gu" => ("Guam", "🇬🇺"),
        "gt" => ("Guatemala", "🇬🇹"),
        "gn" => ("Guinea", "🇬🇳"),
        "gw" => ("Guinea-Bissau", "🇬🇼"),
        "gy" => ("Guyana", "🇬🇾"),
        "ht" => ("Haiti", "🇭🇹"),
        "hm" => ("Heard Island and McDonald Islands", "🇭🇲"),
        "hn" => ("Honduras", "🇭🇳"),
        "hk" => ("Hong Kong", "🇭🇰"),
        "hu" => ("Hungary", "🇭🇺"),
        "is" => ("Iceland", "🇮🇸"),
        "in" => ("India", "🇮🇳"),
        "id" => ("Indonesia", "🇮🇩"),
        "ir" => ("Iran", "🇮🇷"),
        "iq" => ("Iraq", "🇮🇶"),
        "ie" => ("Ireland", "🇮🇪"),
        "il" => ("Israel", "🇮🇱"),
        "it" => ("Italy", "🇮🇹"),
        "jm" => ("Jamaica", "🇯🇲"),
        "jp" => ("Japan", "🇯🇵"),
        "jo" => ("Jordan", "🇯🇴"),
        "kz" => ("Kazakhstan", "🇰🇿"),
        "ke" => ("Kenya", "🇰🇪"),
        "ki" => ("Kiribati", "🇰🇮"),
        "kp" => ("North Korea", "🇰🇵"),
        "kr" => ("South Korea", "🇰🇷"),
        "kw" => ("Kuwait", "🇰🇼"),
        "kg" => ("Kyrgyzstan", "🇰🇬"),
        "la" => ("Laos", "🇱🇦"),
        "lv" => ("Latvia", "🇱🇻"),
        "lb" => ("Lebanon", "🇱🇧"),
        "ls" => ("Lesotho", "🇱🇸"),
        "lr" => ("Liberia", "🇱🇷"),
        "ly" => ("Libya", "🇱🇾"),
        "li" => ("Liechtenstein", "🇱🇮"),
        "lt" => ("Lithuania", "🇱🇹"),
        "lu" => ("Luxembourg", "🇱🇺"),
        "mo" => ("Macau", "🇲🇴"),
        "mk" => ("North Macedonia", "🇲🇰"),
        "mg" => ("Madagascar", "🇲🇬"),
        "mw" => ("Malawi", "🇲🇼"),
        "my" => ("Malaysia", "🇲🇾"),
        "mv" => ("Maldives", "🇲🇻"),
        "ml" => ("Mali", "🇲🇱"),
        "mt" => ("Malta", "🇲🇹"),
        "mh" => ("Marshall Islands", "🇲🇭"),
        "mq" => ("Martinique", "🇲🇶"),
        "mr" => ("Mauritania", "🇲🇷"),
        "mu" => ("Mauritius", "🇲🇺"),
        "yt" => ("Mayotte", "🇾🇹"),
        "mx" => ("Mexico", "🇲🇽"),
        "fm" => ("Micronesia", "🇫🇲"),
        "md" => ("Moldova", "🇲🇩"),
        "mc" => ("Monaco", "🇲🇨"),
        "mn" => ("Mongolia", "🇲🇳"),
        "ms" => ("Montserrat", "🇲🇸"),
        "ma" => ("Morocco", "🇲🇦"),
        "mz" => ("Mozambique", "🇲🇿"),
        "mm" => ("Myanmar", "🇲🇲"),
        "na" => ("Namibia", "🇳🇦"),
        "nr" => ("Nauru", "🇳🇷"),
        "np" => ("Nepal", "🇳🇵"),
        "nl" => ("Netherlands", "🇳🇱"),
        "an" => ("Netherlands Antilles", "🇧🇶"),
        "nc" => ("New Caledonia", "🇳🇨"),
        "nz" => ("New Zealand", "🇳🇿"),
        "ni" => ("Nicaragua", "🇳🇮"),
        "ne" => ("Niger", "🇳🇪"),
        "ng" => ("Nigeria", "🇳🇬"),
        "nu" => ("Niue", "🇳🇺"),
        "nf" => ("Norfolk Island", "🇳🇫"),
        "mp" => ("Northern Mariana Islands", "🇲🇵"),
        "no" => ("Norway", "🇳🇴"),
        "om" => ("Oman", "🇴🇲"),
        "pk" => ("Pakistan", "🇵🇰"),
        "pw" => ("Palau", "🇵🇼"),
        "ps" => ("Palestine", "🇵🇸"),
        "pa" => ("Panama", "🇵🇦"),
        "pg" => ("Papua New Guinea", "🇵🇬"),
        "py" => ("Paraguay", "🇵🇾"),
        "pe" => ("Peru", "🇵🇪"),
        "ph" => ("Philippines", "🇵🇭"),
        "pn" => ("Pitcairn Islands", "🇵🇳"),
        "pl" => ("Poland", "🇵🇱"),
        "pt" => ("Portugal", "🇵🇹"),
        "pr" => ("Puerto Rico", "🇵🇷"),
        "qa" => ("Qatar", "🇶🇦"),
        "re" => ("Reunion", "🇷🇪"),
        "ro" => ("Romania", "🇷🇴"),
        "ru" => ("Russia", "🇷🇺"),
        "rw" => ("Rwanda", "🇷🇼"),
        "rs" => ("Serbia", "🇷🇸"),
        "sh" => ("Saint Helena", "🇸🇭"),
        "kn" => ("Saint Kitts and Nevis", "🇰🇳"),
        "lc" => ("Saint Lucia", "🇱🇨"),
        "pm" => ("Saint Pierre and Miquelon", "🇵🇲"),
        "vc" => ("Saint Vincent and the Grenadines", "🇻🇨"),
        "ws" => ("Samoa", "🇼🇸"),
        "sm" => ("San Marino", "🇸🇲"),
        "st" => ("Sao Tome and Principe", "🇸🇹"),
        "sa" => ("Saudi Arabia", "🇸🇦"),
        "sn" => ("Senegal", "🇸🇳"),
        "cs" => ("Serbia and Montenegro", "🇷🇸"),
        "sc" => ("Seychelles", "🇸🇨"),
        "sl" => ("Sierra Leone", "🇸🇱"),
        "sg" => ("Singapore", "🇸🇬"),
        "sk" => ("Slovakia", "🇸🇰"),
        "si" => ("Slovenia", "🇸🇮"),
        "sb" => ("Solomon Islands", "🇸🇧"),
        "so" => ("Somalia", "🇸🇴"),
        "gs" => ("South Georgia and the South Sandwich Islands", "🇬🇸"),
        "es" => ("Spain", "🇪🇸"),
        "lk" => ("Sri Lanka", "🇱🇰"),
        "sd" => ("Sudan", "🇸🇩"),
        "sr" => ("Suriname", "🇸🇷"),
        "sj" => ("Svalbard and Jan Mayen", "🇸🇯"),
        "sz" => ("Eswatini", "🇸🇿"),
        "se" => ("Sweden", "🇸🇪"),
        "ch" => ("Switzerland", "🇨🇭"),
        "sy" => ("Syria", "🇸🇾"),
        "tw" => ("Taiwan", "🇹🇼"),
        "tj" => ("Tajikistan", "🇹🇯"),
        "tz" => ("Tanzania", "🇹🇿"),
        "th" => ("Thailand", "🇹🇭"),
        "tl" => ("Timor-Leste", "🇹🇱"),
        "tg" => ("Togo", "🇹🇬"),
        "tk" => ("Tokelau", "🇹🇰"),
        "to" => ("Tonga", "🇹🇴"),
        "tt" => ("Trinidad and Tobago", "🇹🇹"),
        "tn" => ("Tunisia", "🇹🇳"),
        "tr" => ("Turkey", "🇹🇷"),
        "tm" => ("Turkmenistan", "🇹🇲"),
        "tc" => ("Turks and Caicos Islands", "🇹🇨"),
        "tv" => ("Tuvalu", "🇹🇻"),
        "ug" => ("Uganda", "🇺🇬"),
        "ua" => ("Ukraine", "🇺🇦"),
        "ae" => ("United Arab Emirates", "🇦🇪"),
        "uk" => ("United Kingdom", "🇬🇧"),
        "us" => ("United States", "🇺🇸"),
        "um" => ("U.S. Minor Outlying Islands", "🇺🇲"),
        "uy" => ("Uruguay", "🇺🇾"),
        "uz" => ("Uzbekistan", "🇺🇿"),
        "vu" => ("Vanuatu", "🇻🇺"),
        "va" => ("Vatican City", "🇻🇦"),
        "ve" => ("Venezuela", "🇻🇪"),
        "vn" => ("Vietnam", "🇻🇳"),
        "vg" => ("British Virgin Islands", "🇻🇬"),
        "vi" => ("U.S. Virgin Islands", "🇻🇮"),
        "wf" => ("Wallis and Futuna", "🇼🇫"),
        "eh" => ("Western Sahara", "🇪🇭"),
        "ye" => ("Yemen", "🇾🇪"),
        "zm" => ("Zambia", "🇿🇲"),
        "zw" => ("Zimbabwe", "🇿🇼"),
        _ => ("Unknown", "🏳"),
    }
}

/*
  Blog
*/
/// Section of a blog post, from its `##` heading.
#[derive(Serialize)]
pub struct BlogSection {
    /// Heading anchor.
    pub id: String,
    pub title: String,
}

/// Blog post from a Markdown file in [BLOG_POSTS_DIR].
#[derive(Serialize)]
pub struct BlogPost {
    pub title: String,
    /// Description.
    pub desc: String,
    /// Path in [BLOG_POSTS_DIR] without '.md'.
    pub slug: String,
    /// 'YYYY-M-D'.
    pub date: String,
    /// Hero image url, empty for none.
    pub image: String,
    /// JPEG copy of a '.webp' hero image, else same as `image`.
    pub image_jpg: String,
    /// Rendered Markdown.
    pub html: String,
    /// Sidebar sections.
    pub sections: Vec<BlogSection>,
}

/// Blog, `GET /blog`. Newest posts first.
#[get("/blog")]
pub fn blog(cookie_jar: &CookieJar<'_>, host: &Host) -> Template {
    let mut posts: Vec<BlogPost> = Vec::new();
    let mut dirs = vec![PathBuf::from(BLOG_POSTS_DIR)];
    while let Some(dir) = dirs.pop() {
        for path in read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
        {
            if path.is_dir() {
                dirs.push(path);
            } else if let Some(post) = path
                .strip_prefix(BLOG_POSTS_DIR)
                .ok()
                .and_then(|path| path.to_str()?.strip_suffix(".md"))
                .and_then(read_post)
            {
                posts.push(post);
            }
        }
    }

    posts.sort_by(|a, b| b.date.cmp(&a.date));

    let mut context: HashMap<String, RocketValue> = HashMap::from([
        (String::from("title_query"), json!("Blog | ")),
        (String::from("posts"), json!(posts)),
    ]);

    settings::run(&mut context, &None, cookie_jar, host);
    Template::render("web/blog/index", context)
}

/// Blog post, `GET /blog/<subdirs>/<slug>`.
///
/// # Errors
///
/// 404 when post doesn't exist.
#[get("/blog/<slug..>")]
pub fn blog_post(
    slug: PathBuf,
    cookie_jar: &CookieJar<'_>,
    host: &Host,
) -> Result<Template, NotFound<String>> {
    let post = slug
        .to_str()
        .and_then(read_post)
        .ok_or_else(|| NotFound("Blog post not found".to_string()))?;

    let mut context: HashMap<String, RocketValue> = HashMap::from([
        (
            String::from("title_query"),
            json!(format!("{} | ", post.title)),
        ),
        (String::from("post"), json!(post)),
    ]);

    settings::run(&mut context, &None, cookie_jar, host);

    Ok(Template::render("web/blog/post", context))
}

/// Blog RSS with full posts, `GET /blog/rss.xml`. Skips drafts, posts with '_draft' in their path.
#[get("/blog/rss.xml")]
pub fn rss_feed() -> (ContentType, String) {
    let mut posts: Vec<BlogPost> = Vec::new();
    let mut dirs = vec![PathBuf::from(BLOG_POSTS_DIR)];
    while let Some(dir) = dirs.pop() {
        for path in read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
        {
            if path.is_dir() {
                dirs.push(path);
            } else if let Some(post) = path
                .strip_prefix(BLOG_POSTS_DIR)
                .ok()
                .and_then(|path| path.to_str()?.strip_suffix(".md"))
                .and_then(read_post)
            {
                posts.push(post);
            }
        }
    }

    posts.retain(|post| !post.slug.contains("_draft"));
    posts.sort_by(|a, b| b.date.cmp(&a.date));

    let mut items = String::new();
    for post in posts {
        let parsed_date = Date::parse(
            &post.date,
            format_description!("[year]-[month padding:none]-[day padding:none]"),
        )
        .unwrap_or_else(|_| OffsetDateTime::UNIX_EPOCH.date());

        let datetime = parsed_date.midnight().assume_utc();

        items.push_str(&format!(
            r#"
        <item>
            <title><![CDATA[{title}]]></title>
            <link>https://prieco.net/blog/{slug}</link>
            <guid>https://prieco.net/blog/{slug}</guid>
            <description><![CDATA[{desc}]]></description>
            <pubDate>{date}</pubDate>
            <content:encoded><![CDATA[{full_html}]]></content:encoded>
        </item>"#,
            title = post.title,
            slug = post.slug,
            desc = post.desc,
            date = datetime.format(&Rfc2822).unwrap_or_default(),
            full_html = post.html
        ));
    }

    let rss_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/" xmlns:atom="http://www.w3.org/2005/Atom">
    <channel>
        <title>PriEco Blog</title>
        <link>https://prieco.net/blog</link>
        <atom:link href="https://prieco.net/blog/rss.xml" rel="self" type="application/rss+xml"/>
        <description>News and updates from the PriEco search engine.</description>
        {items}
    </channel>
</rss>"#,
        items = items
    );

    (ContentType::XML, rss_xml)
}

/// Sitemap of public pages and blog posts without drafts, `GET /sitemap.xml`.
#[get("/sitemap.xml")]
pub fn sitemap() -> (ContentType, String) {
    let mut urls = String::new();
    for page in [
        "",
        "blog",
        "goggles",
        "roadmap",
        "tier/index",
        "stats",
        "architecture",
        "cse",
        "api",
        "mcp",
        "submit",
        "thanks",
        "privacy",
        "privacy-ext",
        "docs/",
    ] {
        urls.push_str(&format!(
            "\n    <url><loc>https://prieco.net/{page}</loc></url>"
        ));
    }

    let mut posts: Vec<BlogPost> = Vec::new();
    let mut dirs = vec![PathBuf::from(BLOG_POSTS_DIR)];
    while let Some(dir) = dirs.pop() {
        for path in read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
        {
            if path.is_dir() {
                dirs.push(path);
            } else if let Some(post) = path
                .strip_prefix(BLOG_POSTS_DIR)
                .ok()
                .and_then(|path| path.to_str()?.strip_suffix(".md"))
                .and_then(read_post)
            {
                posts.push(post);
            }
        }
    }

    posts.retain(|post| !post.slug.contains("_draft"));

    for post in posts {
        let lastmod = Date::parse(
            &post.date,
            format_description!("[year]-[month padding:none]-[day padding:none]"),
        )
        .ok()
        .and_then(|date| {
            date.format(format_description!("[year]-[month]-[day]"))
                .ok()
        })
        .map(|date| format!("<lastmod>{date}</lastmod>"))
        .unwrap_or_default();

        urls.push_str(&format!(
            "\n    <url><loc>https://prieco.net/blog/{slug}</loc>{lastmod}</url>",
            slug = post.slug
        ));
    }

    (
        ContentType::XML,
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">{urls}\n</urlset>"
        ),
    )
}

/// Reads `<slug>.md` from [BLOG_POSTS_DIR] or its subdirectories: the `---` front matter (title, date, desc, image)
/// and the Markdown, with an anchor and a sidebar section for every `##` heading.
///
/// # Returns
///
/// None for a missing post or a slug with an empty '/'-separated part or other than ASCII letters, digits, '-', '_' and '/'.
fn read_post(slug: &str) -> Option<BlogPost> {
    if !slug.split('/').all(|part| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }) {
        return None;
    }

    let content = read_to_string(format!("{}/{}.md", BLOG_POSTS_DIR, slug))
        .ok()?
        .replace("\r\n", "\n");

    let mut post = BlogPost {
        title: String::from("Untitled"),
        desc: String::from("Empty description"),
        slug: slug.to_string(),
        date: String::from("No date"),
        image: String::new(),
        image_jpg: String::new(),
        html: String::new(),
        sections: Vec::new(),
    };

    let mut markdown = content.as_str();
    if let Some(rest) = content.strip_prefix("---\n")
        && let Some((front_matter, body)) = rest.split_once("\n---\n")
    {
        markdown = body;
        for line in front_matter.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim().to_string();
            match key.trim() {
                "title" => post.title = value,
                "date" => post.date = value,
                "desc" => post.desc = value,
                "image" => post.image = value,
                _ => {}
            }
        }
    }

    post.image_jpg = match post.image.strip_suffix(".webp") {
        Some(path) => format!("{path}.jpg"),
        None => post.image.clone(),
    };

    let mut events: Vec<Event> = Parser::new_ext(
        markdown,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_HEADING_ATTRIBUTES,
    )
    .collect();

    for i in 0..events.len() {
        let Event::Start(Tag::Heading {
            level: HeadingLevel::H2,
            id,
            ..
        }) = &events[i]
        else {
            continue;
        };
        let custom_id = id.as_ref().map(|id| id.to_string());

        let title = events[i + 1..]
            .iter()
            .take_while(|event| !matches!(event, Event::End(TagEnd::Heading(_))))
            .filter_map(|event| match event {
                Event::Text(text) | Event::Code(text) => Some(text.as_ref()),
                _ => None,
            })
            .collect::<String>()
            .trim()
            .to_string();

        let id = custom_id.unwrap_or_else(|| {
            title
                .to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .collect::<Vec<&str>>()
                .join("-")
        });

        if let Event::Start(Tag::Heading { id: heading_id, .. }) = &mut events[i] {
            *heading_id = Some(id.clone().into());
        }
        post.sections.push(BlogSection { id, title });
    }

    let mut rendered: Vec<Event> = Vec::with_capacity(events.len());
    let mut in_video = false;
    let mut picture: Option<(String, String)> = None;
    for event in events {
        match event {
            Event::Start(Tag::Image { ref dest_url, .. })
                if [".mp4", ".webm"].iter().any(|ext| {
                    dest_url
                        .split(['?', '#'])
                        .next()
                        .unwrap_or_default()
                        .to_lowercase()
                        .ends_with(ext)
                }) =>
            {
                let src = dest_url
                    .replace('&', "&amp;")
                    .replace('"', "&quot;")
                    .replace('<', "&lt;");
                rendered.push(Event::InlineHtml(
                    format!(r#"<video controls preload="metadata" src="{src}"></video>"#).into(),
                ));
                in_video = true;
            }
            Event::Start(Tag::Image { ref dest_url, .. })
                if dest_url
                    .split(['?', '#'])
                    .next()
                    .unwrap_or_default()
                    .to_lowercase()
                    .ends_with(".webp") =>
            {
                picture = Some((dest_url.to_string(), String::new()));
            }
            Event::End(TagEnd::Image) if in_video => in_video = false,
            Event::End(TagEnd::Image) if picture.is_some() => {
                let (src, alt) = picture.take().unwrap_or_default();
                let (path, suffix) = src.split_at(src.find(['?', '#']).unwrap_or(src.len()));
                let jpg = format!("{}.jpg{}", &path[..path.len() - 5], suffix);
                let [src, jpg, alt] = [src.as_str(), jpg.as_str(), alt.as_str()].map(|value| {
                    value
                        .replace('&', "&amp;")
                        .replace('"', "&quot;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                });
                rendered.push(Event::InlineHtml(
                    format!(
                        r#"<picture><source srcset="{src}" type="image/webp"><img src="{jpg}" alt="{alt}"></picture>"#
                    )
                    .into(),
                ));
            }
            Event::Text(text) | Event::Code(text) if picture.is_some() => {
                if let Some((_, alt)) = &mut picture {
                    alt.push_str(&text);
                }
            }
            _ if in_video || picture.is_some() => {}
            event => rendered.push(event),
        }
    }

    html::push_html(&mut post.html, rendered.into_iter());

    Some(post)
}

/// PriEco architecture & workflow visualizer
#[get("/architecture")]
pub fn architecture(_cookie_jar: &CookieJar<'_>, _host: &Host) -> Template {
    let context: HashMap<String, Value> = HashMap::new();
    Template::render("web/architecture", &context)
}
