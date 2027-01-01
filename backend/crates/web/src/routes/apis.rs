//! # APIs
//!
//! JSON and helper endpoints. Call them in browser, your app or curl.
//!
//! * [**Search API**:][api] `GET /api`, results from PriEco index.
//!     * Free: 25 searches a day per IP.
//!     * API key: 100 free searches a day, then credits bought on Polar, see [manage][crate::functions::api::manage].
//!     * `format=google`: Google Custom Search JSON API response, `cx` searches a CSE site.
//!     * `type=scholar` or `type=smallweb`: web search type, a [built-in goggle][BUILTIN_GOGGLE_FILES].
//!     * `mcp=true`: only results with high confidence, cut at the first score dip, counted and billed only then.
//! * [**Proxy**:][proxy_get] `GET`/`POST /proxy`, images and Search Expander files without leaking user IP.
//! * [**Suggestions**:][om_sug] `GET /api/om_sug`, browser omnibox suggestions.
//! * [**Feedback**:][send_signal] `POST /submit_msg`, roadmap message to Signal.
//! * [**Cache version**:][cache_ver] `GET /cache-ver`.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-01-31
//! * Last Modified: 2027-01-01
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import system libraries
*/
use std::{fs::read_to_string, path::Path, time::Instant};

/*
  Import external libraries
*/
use rocket::{
    FromForm, State,
    form::Form,
    get,
    http::{ContentType, Status},
    post,
    response::Redirect,
    serde::json::{Json, Value as RocketValue},
};
use serde::Deserialize;
use serde_json::json;
use url::Url;

/*
  Import own libraries
*/
use crate::{
    functions::{
        api::manage::{API_BILLING_QUEUE, Access, MAX_KEY_CALLS, free, keyed},
        general::{get_goggle_ids, is_valid_url},
    },
    routes::pages::ClientIp,
};
use prieco_core::{
    ANALYTICS, CACHE_VERSION_FILE, CLIENT, EmbeddingService, PRIECO_INDEX, PROXY_CLIENT,
    STATIC_DIR, colors, get_datetime, local_redirect, public_url,
    search::{
        ranking::goggles::{BUILTIN_GOGGLE_FILES, load_goggles, parse_goggle},
        search_db,
    },
    url_to_id,
};

/// Where API credits can be bought.
pub const POLAR_URL: &str =
    "https://buy.polar.sh/polar_cl_oj0yTj0z4isxyAzUEg33xBjerkhrJpIhclrHU484jSE";

/// Query of [api].
///
/// `key`, `cx`, `start`, `num`, `lr`, `gl`, `safe` and `siteSearch` work like in Google Custom Search JSON API.
#[derive(FromForm, Default)]
pub struct APIParams<'r> {
    /// API key. Missing or empty is a free request.
    pub a: Option<&'r str>,
    /// API key, same as `a`.
    pub key: Option<&'r str>,
    /// Language code or 'all', default 'all'.
    pub lang: Option<&'r str>,
    /// Country code or 'all', default 'all'.
    pub loc: Option<&'r str>,
    /// Query.
    pub q: &'r str,
    /// Goggle ids.
    pub goggles: Option<&'r str>,
    /// Web search type: 'web' (default), 'scholar' or 'smallweb'.
    #[field(name = "type")]
    pub web_type: Option<&'r str>,
    /// Ask other nodes too, default true.
    pub dec: Option<bool>,
    /// Add page content (first 500 characters), default false.
    pub content: Option<bool>,
    /// 'google' for Google Custom Search JSON API response.
    pub format: Option<&'r str>,
    /// CSE slug, searches like `/cse/<slug>`.
    pub cx: Option<&'r str>,
    /// First result, from 1. Google format only.
    pub start: Option<usize>,
    /// Results, 1 to 10, default 10. Google format only.
    pub num: Option<usize>,
    /// Language like 'lang_en'.
    pub lr: Option<&'r str>,
    /// Country code.
    pub gl: Option<&'r str>,
    /// 'off' turns safe search off.
    pub safe: Option<&'r str>,
    /// Only results of this site.
    #[field(name = "siteSearch")]
    pub site_search: Option<&'r str>,
    /// Only results with high confidence, counted and billed only then, default false.
    pub mcp: Option<bool>,
}

/// Results of one request, Google format pages through them.
const LIMIT: usize = 20;
/// Lowest `search_score` of an `mcp` result: reranked, logit 3 and all rare query words.
const MCP_MIN_SCORE: f64 = 1_007.0;
/// Biggest `search_score` drop between two `mcp` results, results after it are cut.
const MCP_MAX_DIP: f64 = 2.0;

/// Searches PriEco index and returns results in JSON. `GET /api?q=`
///
/// Every result has url, title, description, lang, loc, safe_s, image and optional content.
/// With `format=google` the response has the shape of Google Custom Search JSON API.
/// Paid requests are billed only when there are results.
/// With `mcp=true` low confidence returns no results and counts toward no limit.
///
/// # Arguments
///
/// * `params` - [APIParams].
///
/// # Returns
///
/// Max 20 results, Google format max 10 per page. Empty when API env keys are missing.
///
/// # Errors
///
/// * 429 when free limit is reached.
/// * 402 when API key is invalid, or its free requests are used and it has no credits.
/// * 404 for unknown `cx`.
/// * 400 for unknown `type`.
///
/// All with `buy` link.
#[get("/api?<params..>")]
pub async fn api(
    params: APIParams<'_>,
    client_ip: ClientIp,
    embedding_service: &State<EmbeddingService>,
) -> Result<Json<RocketValue>, (Status, Json<RocketValue>)> {
    let started = Instant::now();
    let google = params.format == Some("google");

    // Get env data
    let polar_api_key = match std::env::var("POLAR_API_KEY") {
        Ok(key) => key,
        Err(_) => {
            eprintln!("{} Warning: POLAR_API_KEY is missing!", get_datetime());
            return Ok(Json(json!([])));
        }
    };
    let resulti_api_key = match std::env::var("RESULTI_API_KEY") {
        Ok(key) => key,
        Err(_) => {
            eprintln!("{} Warning: RESULTI_API_KEY is missing!", get_datetime());
            return Ok(Json(json!([])));
        }
    };
    let uruky_api_key = match std::env::var("URUKY_API_KEY") {
        Ok(key) => key,
        Err(_) => {
            eprintln!("{} Warning: URUKY_API_KEY is missing!", get_datetime());
            return Ok(Json(json!([])));
        }
    };
    let uruky_id = match std::env::var("URUKY_ID") {
        Ok(key) => key,
        Err(_) => {
            eprintln!("{} Warning: URUKY_ID is missing!", get_datetime());
            return Ok(Json(json!([])));
        }
    };

    let api_key = params.a.filter(|k| !k.is_empty()).or(params.key);
    let mcp = params.mcp.unwrap_or(false);

    // CSE site
    let site = match params.cx.filter(|cx| !cx.is_empty()) {
        Some(cx) => match prieco_cse::get(cx) {
            Some(site) => {
                prieco_cse::touch(&site.slug);
                Some(site)
            }
            None => return Err(api_error(Status::NotFound, "Unknown cx", google)),
        },
        None => None,
    };

    // Web search type
    let type_goggle: Option<u64> = match params.web_type.filter(|t| !t.is_empty() && *t != "web") {
        Some(t) => match BUILTIN_GOGGLE_FILES
            .iter()
            .find(|(label, _, _)| label.to_lowercase().replace(' ', "") == t.to_lowercase())
        {
            Some((_, url, _)) => Some(url_to_id(url)),
            None => {
                return Err(api_error(
                    Status::BadRequest,
                    "Unknown type, use web, scholar or smallweb",
                    google,
                ));
            }
        },
        None => None,
    };

    // Check legibility of the request
    let mut polar_id: Option<String> = match api_key {
        // Resulti is unlimited AND Uruky is old (upcomming update)
        Some(key) if key == resulti_api_key || key == uruky_api_key => None,
        // Request doesn't have an API key, it's a free request
        // Check legibility
        None | Some("") => {
            if !free(client_ip.0, !mcp) {
                return Err(api_error(
                    Status::TooManyRequests,
                    &format!(
                        "Free limit of 25 searches a day reached. A free API key gives {} a day: {}",
                        MAX_KEY_CALLS, POLAR_URL
                    ),
                    google,
                ));
            }

            None
        }
        // Request has other API key
        Some(key) => match keyed(key, client_ip.0, !mcp).await {
            Access::Free => None,
            Access::Paid(id) => Some(id),
            Access::Denied => {
                return Err(api_error(
                    Status::PaymentRequired,
                    &format!(
                        "Invalid API key, or {} free searches of today used and no credits left. Buy credits: {}",
                        MAX_KEY_CALLS, POLAR_URL
                    ),
                    google,
                ));
            }
        },
    };

    ANALYTICS.record_api_request();

    let decentralized = params.dec.unwrap_or(true);

    let mut goggle_ids = get_goggle_ids(params.goggles, None);
    if let Some(id) = type_goggle.filter(|id| !goggle_ids.contains(id)) {
        goggle_ids.push(id);
    }

    let mut active_goggles = load_goggles(&goggle_ids);
    if let Some(site) = site.as_ref().filter(|s| !s.rules.trim().is_empty()) {
        active_goggles.push(std::sync::Arc::new(parse_goggle(&site.rules).rules));
    }

    let lang = params
        .lang
        .or_else(|| params.lr.and_then(|lr| lr.strip_prefix("lang_")))
        .or_else(|| site.as_ref().map(|s| s.lang.as_str()))
        .unwrap_or("all")
        .to_lowercase();
    let loc = params
        .loc
        .or(params.gl)
        .or_else(|| site.as_ref().map(|s| s.loc.as_str()))
        .unwrap_or("all")
        .to_lowercase();
    let safe_search = match params.safe {
        Some(safe) => safe != "off",
        None => !site.as_ref().is_some_and(|s| s.nsfw),
    };

    let mut query = match &site {
        Some(site) => prieco_cse::search_query(site, params.q),
        None => params.q.to_string(),
    };
    if let Some(host) = params
        .site_search
        .filter(|h| !h.is_empty() && !h.contains(char::is_whitespace))
    {
        query = format!("site:{} {}", host, query);
    }

    let mut full_results = search_db::run_json(
        &query,
        &lang,
        &loc,
        embedding_service,
        active_goggles,
        false,
        decentralized,
        safe_search,
        PRIECO_INDEX.clone(),
        None,
        LIMIT,
        None,
    )
    .await;

    // MCP confidence
    if mcp {
        let kept = (0..full_results.len())
            .take_while(|&i| {
                let score = full_results[i]["search_score"].as_f64().unwrap_or(0.0);
                score >= MCP_MIN_SCORE
                    && (i == 0
                        || full_results[i - 1]["search_score"].as_f64().unwrap_or(0.0) - score
                            <= MCP_MAX_DIP)
            })
            .count();
        full_results.truncate(kept);
    }

    let non_empty_results = !full_results.is_empty();

    // Count MCP request with high confidence
    if mcp && non_empty_results {
        polar_id = match api_key {
            Some(key) if key == resulti_api_key || key == uruky_api_key => None,
            None | Some("") => {
                free(client_ip.0, true);
                None
            }
            Some(key) => match keyed(key, client_ip.0, true).await {
                Access::Paid(id) => Some(id),
                _ => None,
            },
        };
    }

    let response = if google {
        let total = full_results.len();
        let start = params.start.unwrap_or(1).clamp(1, LIMIT);
        let num = params.num.unwrap_or(10).clamp(1, 10);

        let items: Vec<RocketValue> = full_results
            .iter()
            .skip(start - 1)
            .take(num)
            .map(|res| {
                let link = res["url"].as_str().unwrap_or_default();
                let title = res["title"].as_str().unwrap_or_default();
                let snippet = res["description"].as_str().unwrap_or_default();
                let display_link = Url::parse(link)
                    .ok()
                    .and_then(|u| u.host_str().map(String::from))
                    .unwrap_or_default();
                json!({
                    "kind": "customsearch#result",
                    "title": title,
                    "htmlTitle": escape_html(title),
                    "link": link,
                    "displayLink": display_link,
                    "snippet": snippet,
                    "htmlSnippet": escape_html(snippet),
                    "formattedUrl": link,
                    "htmlFormattedUrl": escape_html(link),
                })
            })
            .collect();

        let page = |start_index: usize, count: usize| {
            json!({
                "title": format!("PriEco Search - {}", params.q),
                "totalResults": total.to_string(),
                "searchTerms": params.q,
                "count": count,
                "startIndex": start_index,
                "inputEncoding": "utf8",
                "outputEncoding": "utf8",
                "safe": if safe_search { "active" } else { "off" },
                "cx": params.cx.unwrap_or_default(),
            })
        };

        let mut queries = json!({ "request": [page(start, items.len())] });
        if start - 1 + num < total {
            queries["nextPage"] = json!([page(start + num, num)]);
        }
        if start > 1 {
            let previous = start.saturating_sub(num).max(1);
            queries["previousPage"] = json!([page(previous, num)]);
        }

        let seconds = started.elapsed().as_secs_f64();
        let mut body = json!({
            "kind": "customsearch#search",
            "queries": queries,
            "context": {
                "title": site.as_ref().map_or("PriEco", |s| s.name.as_str())
            },
            "searchInformation": {
                "searchTime": seconds,
                "formattedSearchTime": format!("{:.2}", seconds),
                "totalResults": total.to_string(),
                "formattedTotalResults": total.to_string(),
            },
        });
        let promotions: Vec<RocketValue> = site
            .as_ref()
            .map(|s| prieco_cse::pinned(s, params.q))
            .unwrap_or_default()
            .into_iter()
            .map(|pin| json!({ "title": pin.title, "link": pin.url, "displayLink": Url::parse(&pin.url).ok().and_then(|u| u.host_str().map(String::from)) }))
            .collect();
        if !promotions.is_empty() {
            body["promotions"] = json!(promotions);
        }
        if !items.is_empty() {
            body["items"] = json!(items);
        }
        body
    } else {
        let content_bool = params.content.unwrap_or(false);
        let results: Vec<RocketValue> = full_results
            .into_iter()
            .map(|res| {
                let mut r = json!({
                    "url": res["url"],
                    "title": res["title"],
                    "description": res["description"],
                    "lang": res["lang"],
                    "loc": res["loc"],
                    "safe_s": res["safe_s"],
                    "image": res["image"]
                });
                if content_bool {
                    r["content"] = res["content"].clone();
                }
                r
            })
            .collect();
        json!(results)
    };

    if non_empty_results
        && api_key == Some(uruky_api_key.as_str())
        && let Err(e) = CLIENT
            .post("https://api.polar.sh/v1/events/ingest")
            .header("Polar-Version", "2026-10")
            .header("Authorization", format!("Bearer {}", polar_api_key))
            .header("Content-Type", "application/json")
            .json(&json!({
                "events": [
                    {
                        "name": "api_call",
                        "external_customer_id": uruky_id
                    }
                ]
            }))
            .send()
            .await
    {
        println!(
            "{} {}API charging failed!{} {}",
            get_datetime(),
            colors::RED,
            colors::RESET,
            e
        );
    }

    // Bill customer
    if let Some(id) = polar_id.filter(|_| non_empty_results) {
        API_BILLING_QUEUE.lock().push(id);
    }

    Ok(Json(response))
}

/// Proxies remote content, `GET /proxy?u=<URL encoded URL>`.
///
/// See [proxy_request].
///
/// # Errors
///
/// * 400 for invalid URL.
/// * 403 for [local addresses][bad_url].
/// * 415 for [not allowed type][allowed_type].
#[get("/proxy?<u>")]
pub async fn proxy_get(u: &str) -> Result<(ContentType, Vec<u8>), Status> {
    let decoded_url = match urlencoding::decode(u) {
        Ok(dec) => dec.into_owned(),
        Err(_) => return Err(Status::BadRequest),
    };

    let url = match Url::parse(&decoded_url) {
        Ok(ur) => ur,
        Err(_) => return Err(Status::BadRequest),
    };

    // URL check
    if bad_url(&url) {
        return Err(Status::Forbidden);
    }

    // File type
    let (content_type, body) = proxy_request(&url, None, "GET").await?;

    if allowed_type(&url, &content_type) {
        Ok((content_type, body))
    } else {
        Err(Status::UnsupportedMediaType)
    }
}

/// Proxies remote content with POST body, `POST /proxy?u=<URL encoded URL>`.
///
/// Same as [proxy_get].
#[post("/proxy?<u>", data = "<body>")]
pub async fn proxy_post(u: &str, body: Vec<u8>) -> Result<(ContentType, Vec<u8>), Status> {
    let decoded_url = match urlencoding::decode(u) {
        Ok(dec) => dec.into_owned(),
        Err(_) => return Err(Status::BadRequest),
    };

    let url = match Url::parse(&decoded_url) {
        Ok(ur) => ur,
        Err(_) => return Err(Status::BadRequest),
    };

    // URL check
    if bad_url(&url) {
        return Err(Status::Forbidden);
    }

    // File type
    let (content_type, body) = proxy_request(&url, Some(body), "POST").await?;

    if allowed_type(&url, &content_type) {
        Ok((content_type, body))
    } else {
        Err(Status::UnsupportedMediaType)
    }
}

/* Helper functions */
/// Checks if URL is unsafe to proxy, for security reasons.
///
/// Bad are: invalid URLs, URLs with user or password and URLs that aren't [public][public_url].
/// Resolved addresses are checked by [PROXY_CLIENT].
///
/// # Returns
///
/// True if URL must not be proxied.
fn bad_url(url: &Url) -> bool {
    !is_valid_url(url.as_str())
        || url.username() != ""
        || url.password().is_some()
        || !public_url(url)
}

/// Checks proxied content type.
///
/// All images are allowed. CSS, JS and JSON only from Search Expander and DuckDuckGo.
///
/// # Returns
///
/// True if allowed.
fn allowed_type(url: &Url, content_type: &ContentType) -> bool {
    let top = content_type.top().as_str(); // "image", "text", "application"
    let sub = content_type.sub().as_str(); // "png", "css", "javascript"

    let allowed_data = (top == "text" && sub == "css")
        || (top == "text" && sub == "javascript")
        || (top == "application" && sub == "javascript")
        || (top == "application" && sub == "x-javascript")
        || (top == "application" && sub == "json");

    let allowed_domain = match url.domain() {
        Some(d) => {
            d == "searchexpander.com"
                || d.ends_with(".searchexpander.com")
                || d == "duckduckgo.com"
                || d.ends_with(".duckduckgo.com")
        }
        None => false,
    };

    // Images are allowed
    // CSS and JS only Search Expander
    if top == "image" || (allowed_data && allowed_domain) {
        true
    }
    // Reject the rest
    else {
        false
    }
}

/// Downloads content for the proxy.
///
/// Follows max 2 redirects, each one is checked by [bad_url].
/// 'width' and 'height' are removed from Search Expander URLs.
/// Failed responses return the image placeholder SVG.
///
/// # Arguments
///
/// * `url` - Remote URL.
/// * `body` - JSON body for POST.
/// * `method` - 'GET' or 'POST'.
///
/// # Returns
///
/// (content type, body).
///
/// # Errors
///
/// * 502 on network error or too many redirects.
/// * 413 when over 10 MB.
async fn proxy_request(
    url: &Url,
    body: Option<Vec<u8>>,
    method: &str,
) -> Result<(ContentType, Vec<u8>), Status> {
    let mut target_url = url.clone();
    if target_url
        .domain()
        .is_some_and(|d| d.contains("searchexpander.com"))
    {
        target_url.query_pairs_mut().clear().extend_pairs(
            url.query_pairs()
                .filter(|(k, _)| k != "width" && k != "height"),
        );
    }

    let mut current_url = target_url;
    let mut current_method = method.to_string();
    let mut current_body = body.clone();
    let mut redirects_left = 2;

    let mut response;

    loop {
        let request_builder = match current_method.as_str() {
            "GET" => PROXY_CLIENT
                .get(current_url.as_str())
                .header("Referer", "https://dev.prieco.net/"),
            "POST" => {
                let mut req = PROXY_CLIENT
                    .post(current_url.as_str())
                    .header("Referer", "https://dev.prieco.net/");

                if let Some(ref body_data) = current_body {
                    req = req
                        .body(body_data.clone())
                        .header("Content-Type", "application/json");
                }
                req
            }
            _ => return Err(Status::MethodNotAllowed),
        };

        response = match request_builder.send().await {
            Ok(response) => response,
            Err(_) => {
                return Err(Status::BadGateway);
            }
        };

        if response.status().is_redirection() {
            if redirects_left == 0 {
                return Err(Status::BadGateway);
            }
            if let Some(loc) = response.headers().get("location")
                && let Ok(loc_str) = loc.to_str()
            {
                current_url = match current_url.join(loc_str) {
                    Ok(u) => u,
                    Err(_) => return Err(Status::BadGateway),
                };

                if bad_url(&current_url) {
                    return Err(Status::Forbidden);
                }

                if response.status().as_u16() == 303
                    || ((response.status().as_u16() == 301 || response.status().as_u16() == 302)
                        && current_method == "POST")
                {
                    current_method = "GET".to_string();
                    current_body = None;
                }

                redirects_left -= 1;
                continue;
            }

            // Broken redirect
            break;
        }

        // 200, 404...
        break;
    }

    if !response.status().is_success() {
        let fallback_svg =
            std::fs::read(format!("{}/img/icon/image.svg", STATIC_DIR)).unwrap_or_default();
        return Ok((ContentType::SVG, fallback_svg));
    }

    let content_type = if let Some(ct) = response.headers().get("content-type") {
        if let Ok(ct_str) = ct.to_str() {
            match ct_str {
                s if s.starts_with("text/javascript") => ContentType::JavaScript,
                s if s.starts_with("application/javascript") => ContentType::JavaScript,
                s if s.starts_with("text/css") => ContentType::CSS,
                s if s.starts_with("text/html") => ContentType::HTML,
                s if s.starts_with("application/json") => ContentType::JSON,
                s if s.starts_with("image/") => {
                    if s.contains("png") {
                        ContentType::PNG
                    } else if s.contains("jpeg") || s.contains("jpg") {
                        ContentType::JPEG
                    } else if s.contains("gif") {
                        ContentType::GIF
                    } else if s.contains("webp") {
                        ContentType::WEBP
                    } else if s.contains("svg") {
                        ContentType::SVG
                    } else if s.contains("icon") || s.contains("ico") {
                        ContentType::Icon
                    } else {
                        ContentType::Binary
                    }
                }
                _ => ContentType::Binary,
            }
        } else {
            detect_content_type_from_url(url)
        }
    } else {
        detect_content_type_from_url(url)
    };

    if response.content_length().unwrap_or(0) > 10 * 1024 * 1024 {
        return Err(Status::PayloadTooLarge);
    }

    let body = match response.bytes().await {
        Ok(bytes) => bytes.to_vec(),
        Err(_) => return Err(Status::InternalServerError),
    };

    Ok((content_type, body))
}

/// Content type from file extension, Binary when unknown.
fn detect_content_type_from_url(url: &Url) -> ContentType {
    let path = Path::new(url.as_str());
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("js") => ContentType::JavaScript,
        Some("css") => ContentType::CSS,
        Some("html") | Some("htm") => ContentType::HTML,
        Some("json") => ContentType::JSON,
        Some("png") => ContentType::PNG,
        Some("jpg") | Some("jpeg") => ContentType::JPEG,
        Some("gif") => ContentType::GIF,
        Some("webp") => ContentType::WEBP,
        Some("svg") => ContentType::SVG,
        Some("pdf") => ContentType::PDF,
        Some("txt") => ContentType::Text,
        _ => ContentType::Binary,
    }
}

/// Service worker cache version, `GET /cache-ver`. 'unknown' when file is missing.
#[get("/cache-ver")]
pub fn cache_ver() -> String {
    read_to_string(CACHE_VERSION_FILE)
        .map(|v| v.trim().to_string())
        .unwrap_or_else(|_| String::from("unknown"))
}

/// Roadmap feedback form.
#[derive(FromForm)]
pub struct RoadmapFeedback<'r> {
    /// Message.
    pub message: &'r str,
    /// Local page to go back to.
    pub return_path: &'r str,
}

/// Sends roadmap feedback to Roman Láncoš as a Signal message. `POST /submit_msg`
///
/// Uses signal-cli REST API on localhost:8071. Errors are only printed.
///
/// # Returns
///
/// Redirect to `return_path`, only [local][prieco_core::local_redirect].
#[post("/submit_msg", data = "<feedback>")]
pub async fn send_signal(feedback: Form<RoadmapFeedback<'_>>) -> Redirect {
    let signal_bot_number = match std::env::var("SIGNAL_BOT_NUMBER") {
        Ok(key) => key,
        Err(_) => {
            eprintln!("{} Warning: SIGNAL_BOT_NUMBER is missing!", get_datetime());

            return Redirect::to(local_redirect(feedback.return_path));
        }
    };

    let signal_recipient_number = match std::env::var("SIGNAL_RECIPIENT_NUMBER") {
        Ok(key) => key,
        Err(_) => {
            eprintln!(
                "{} Warning: SIGNAL_RECIPIENT_NUMBER is missing!",
                get_datetime()
            );

            return Redirect::to(local_redirect(feedback.return_path));
        }
    };

    let payload = serde_json::json!({
        "message": feedback.message,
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
        Ok(response) if response.status().is_success() => {
            println!("Message successfully forwarded to Signal!");
        }
        Ok(response) => {
            let status_code = response.status();
            let error_text = response.text().await.unwrap_or_default();
            println!(
                "{} Signal API Error ({}): {}",
                get_datetime(),
                status_code,
                error_text
            );
        }
        Err(e) => {
            println!(
                "{} Failed to send message to Signal (Timeout/Network): {}",
                get_datetime(),
                e
            );
        }
    }

    Redirect::to(local_redirect(feedback.return_path))
}

/// One suggestion from DuckDuckGo.
#[derive(Deserialize)]
struct DdgSuggestion {
    phrase: String,
}

/// Search suggestions for browser omnibox, `GET /api/om_sug?q=`.
///
/// From DuckDuckGo, empty on error.
///
/// # Returns
///
/// OpenSearch suggestions JSON: `[query, [suggestions]]`.
#[get("/api/om_sug?<q>")]
pub async fn om_sug(q: &str) -> Json<RocketValue> {
    if q.trim().is_empty() {
        return Json(json!([q, Vec::<String>::new()]));
    }

    let mut phrases: Vec<String> = Vec::new();

    if let Ok(response) = reqwest::get(&format!(
        "https://duckduckgo.com/ac/?q={}&kl=wt-wt",
        urlencoding::encode(q)
    ))
    .await
        && let Ok(ddg_results) = response.json::<Vec<DdgSuggestion>>().await
    {
        phrases = ddg_results.into_iter().map(|item| item.phrase).collect();
    }

    Json(json!([q, phrases]))
}

/// Error response, Google shaped for Google format.
fn api_error(status: Status, message: &str, google: bool) -> (Status, Json<RocketValue>) {
    if google {
        let reason = match status.code {
            429 => "RESOURCE_EXHAUSTED",
            402 | 403 => "PERMISSION_DENIED",
            _ => "INVALID_ARGUMENT",
        };
        return (
            status,
            Json(json!({
                "error": {
                    "code": status.code,
                    "message": message,
                    "status": reason,
                    "buy": POLAR_URL
                }
            })),
        );
    }

    (status, Json(json!({ "error": message, "buy": POLAR_URL })))
}

/// Text with HTML special characters escaped.
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
