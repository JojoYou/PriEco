//! # Server
//!
//! Rocket web server: [GlobalHeaders], [UserAgent], routes, '/static' assets, '/docs' MkDocs and API docs.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-31

/*
  Import external libraries
*/
use rocket::{
    Build, Data, Request, Response, Rocket,
    data::{Limits, ToByteUnit},
    fairing::{Fairing, Info, Kind},
    fs::{FileServer, Options},
    http::Header,
    request::{FromRequest, Outcome},
    routes,
};
use rocket_dyn_templates::Template;

/*
  Import own libraries
*/
use crate::{
    functions::general::set_cookie,
    routes::{
        apis::*,
        assets::*,
        benchmark_r::benchmark_r,
        cse::{cse_index, cse_post, cse_search, cse_theme},
        mcp::{mcp, mcp_get},
        pages::*,
        tier::{tier_global, tier_index, tier_index_post},
    },
};
use prieco_core::{
    COUNTRY_TO_LANG, DOCS_DIR, EmbeddingService, PRIECO_CONFIG, STATIC_DIR, TEMPLATES_DIR,
};

/// Request guard with the User-Agent header, 'unknown' when missing.
pub struct UserAgent<'r>(pub &'r str);
#[rocket::async_trait]
impl<'r> FromRequest<'r> for UserAgent<'r> {
    type Error = ();
    async fn from_request(req: &'r Request<'_>) -> Outcome<Self, ()> {
        Outcome::Success(UserAgent(
            req.headers().get_one("User-Agent").unwrap_or("unknown"),
        ))
    }
}

/*
  Set PriEco web server headers
*/
/// Fairing for every request and response.
///
/// * **Request:** Sets 'lang' and 'loc' cookies from Accept-Language when they are missing. Not on '.onion'.
/// * **Response:** CORS, CSP, no referrer, no cache. '/docs' gets a CSP that allows inline scripts for MkDocs.
///   '/cse/' pages can be framed by any site.
pub struct GlobalHeaders;
#[rocket::async_trait]
impl Fairing for GlobalHeaders {
    fn info(&self) -> Info {
        Info {
            name: "CORS + Security Headers + Block Bots + Browser Locale",
            kind: Kind::Response | Kind::Request,
        }
    }

    async fn on_request(&self, req: &mut Request<'_>, _: &mut Data<'_>) {
        if req
            .host()
            .is_some_and(|h| h.domain().as_str().ends_with(".onion"))
        {
            return;
        }

        let jar = req.cookies();
        let Some(tag) = req
            .headers()
            .get_one("Accept-Language")
            .and_then(|h| h.split([',', ';']).next())
        else {
            return;
        };

        let mut p = tag.split('-');
        let lang = p.next().unwrap_or("").to_ascii_lowercase();

        if jar.get("lang").is_none() && COUNTRY_TO_LANG.values().any(|l| *l == lang) {
            set_cookie(jar, "lang".into(), lang, false, true, true);
        }
        if jar.get("loc").is_none()
            && let Some(r) = p.next().filter(|r| r.len() == 2)
        {
            set_cookie(jar, "loc".into(), r.to_ascii_lowercase(), false, true, true);
        }
    }

    async fn on_response<'r>(&self, req: &'r Request<'_>, res: &mut Response<'r>) {
        // --- CORS headers ---
        res.set_header(Header::new("Access-Control-Allow-Origin", "*"));
        res.set_header(Header::new("Access-Control-Allow-Methods", "GET"));
        res.set_header(Header::new(
            "Access-Control-Allow-Headers",
            "Content-Type, Authorization",
        ));
        // --- Security headers ---
        let csp = if req.uri().path().as_str().starts_with("/docs") {
            "default-src 'self'; \
             script-src 'self' 'unsafe-inline'; \
             style-src 'self' 'unsafe-inline'; \
             img-src 'self' data:; \
             font-src 'self' data:; \
             frame-ancestors 'self'; \
             object-src 'none'; \
             base-uri 'self';"
        } else if req.uri().path().as_str() == "/benchmark" {
            "default-src 'self'; \
             style-src 'self' 'unsafe-inline'; \
             frame-ancestors 'self'; \
             object-src 'none'; \
             base-uri 'self';"
        } else if req.uri().path().as_str().starts_with("/cse/") {
            "default-src 'self'; \
             script-src 'self' 'inline-speculation-rules'; \
             style-src 'self'; \
             img-src 'self' data: https://proxy.prieco.net; \
             connect-src 'self'; \
             frame-src 'self' https://cartes.app; \
             frame-ancestors *; \
             form-action 'self' https:; \
             object-src 'none'; \
             base-uri 'self';"
        } else {
            "default-src 'self'; \
             script-src 'self' 'inline-speculation-rules'; \
             style-src 'self'; \
             img-src 'self' data: https://proxy.prieco.net; \
             connect-src 'self'; \
             frame-src 'self' https://cartes.app; \
             frame-ancestors 'self'; \
             form-action 'self' https:; \
             object-src 'none'; \
             base-uri 'self';"
        };
        res.set_header(Header::new("Content-Security-Policy", csp));

        if !req.uri().path().as_str().starts_with("/cse/") {
            res.set_header(Header::new("X-Frame-Options", "SAMEORIGIN"));
        }
        res.set_header(Header::new("X-Content-Type-Options", "nosniff"));
        res.set_header(Header::new("Referrer-Policy", "no-referrer"));
        res.set_header(Header::new("Cache-Control", "no-store"));
    }
}

/// Builds the Rocket web server, ready to launch.
///
/// # Arguments
///
/// * `embedding_service` - Query embedding, managed state of search routes.
///
/// # Returns
///
/// Rocket with config, [GlobalHeaders], templates and all routes mounted.
pub fn build(embedding_service: EmbeddingService) -> Rocket<Build> {
    rocket::build()
        .configure(
            rocket::Config::figment()
                .merge(("address", &PRIECO_CONFIG.ip))
                .merge(("port", PRIECO_CONFIG.port))
                .merge(("workers", num_cpus::get() * 2))
                .merge(("template_dir", TEMPLATES_DIR))
                .merge(("limits", Limits::default().limit("json", 10.mebibytes()))),
        )
        .manage(embedding_service)
        .attach(GlobalHeaders)
        .attach(Template::fairing())
        .mount(
            "/",
            routes![
                // Assets
                set_preferences, // Set cookie preferences
                sw_js,           // Service worker (Browser cache + unduck)
                unduck_js,
                security,     // Security.txt
                robots,       // Robots.txt
                indexnow_key, // IndexNow key file
                osd,
                script,
                privacy, // Privacy Policy
                // Landing page
                index,
                index_head,
                handle_shortcuts,
                // Search
                search,
                search_post,
                results_htmls,
                count_query,
                api,
                api_page,
                mcp_page,
                stats,
                cache_ver,
                om_sug, // Omnibox suggestions
                // MCP
                mcp,
                mcp_get,
                // CSE
                cse_index,
                cse_post,
                cse_search,
                cse_theme,
                // Settings
                settings_htmls,
                settings_update,
                // Proxy
                proxy_get,
                proxy_post,
                // Benchmark
                benchmark_r,
                // Extension
                ext_privacy,
                // Roadmap
                roadmap,
                submit_roadmap_vote,
                // Tier list
                tier_index,
                tier_index_post,
                tier_global,
                // Goggles
                goggles,
                load_goggle,
                apply_goggles,
                web_type,
                builtin_goggle,
                goggles_tint,
                update_qt,
                export_quick_tune,
                // Thanks page
                thanks,
                submit,
                submit_post,
                indexnow_get,
                indexnow_post,
                send_signal,
                architecture,
                // Blob storage
                view_blob,
                // Blog
                blog,
                blog_post,
                rss_feed,
                sitemap
            ],
        )
        .mount("/static", FileServer::from(STATIC_DIR)) // Assets
        .mount(
            "/docs",
            FileServer::new(
                DOCS_DIR,
                Options::Index | Options::Missing | Options::NormalizeDirs,
            ),
        ) // Documentation + API docs
}
