//! Tests for src/server.rs: UserAgent request guard and GlobalHeaders fairing

use rocket::{
    get,
    http::{Cookie, Header, SameSite, Status},
    local::blocking::Client,
    routes,
    time::Duration,
};

use crate::support::{WithHost, client, init};
use crate::web::server::{GlobalHeaders, UserAgent};

#[get("/ua")]
fn ua_route(agent: UserAgent<'_>) -> String {
    agent.0.to_string()
}

fn ua_client() -> Client {
    client(routes![ua_route])
}

#[test]
fn user_agent_guard_reads_header() {
    let client = ua_client();
    let res = client
        .get("/ua")
        .header(Header::new("User-Agent", "Mozilla/5.0 Test"))
        .dispatch();
    assert_eq!(res.into_string().unwrap(), "Mozilla/5.0 Test");
}

#[test]
fn user_agent_guard_defaults_to_unknown() {
    let client = ua_client();
    let res = client.get("/ua").dispatch();
    assert_eq!(res.into_string().unwrap(), "unknown");
}

#[test]
fn user_agent_guard_keeps_empty_header_value() {
    let client = ua_client();
    let res = client
        .get("/ua")
        .header(Header::new("User-Agent", ""))
        .dispatch();
    assert_eq!(res.into_string().unwrap(), "");
}

/* ───────────────────────────── GlobalHeaders fairing ───────────────────────────── */

#[get("/")]
fn ok_root() -> &'static str {
    "ok"
}

#[get("/docs")]
fn ok_docs_root() -> &'static str {
    "docs"
}

#[get("/docs/guide")]
fn ok_docs_guide() -> &'static str {
    "guide"
}

fn headers_client() -> Client {
    init();
    Client::tracked(
        rocket::build()
            .attach(GlobalHeaders)
            .mount("/", routes![ok_root, ok_docs_root, ok_docs_guide]),
    )
    .unwrap()
}

#[test]
fn global_headers_sets_cors_and_security_headers_on_normal_path() {
    let c = headers_client();
    let res = c.get("/").dispatch();
    assert_eq!(res.status(), Status::Ok);

    let h = res.headers();
    assert_eq!(h.get_one("Access-Control-Allow-Origin"), Some("*"));
    assert_eq!(h.get_one("Access-Control-Allow-Methods"), Some("GET"));
    assert_eq!(
        h.get_one("Access-Control-Allow-Headers"),
        Some("Content-Type, Authorization")
    );
    assert_eq!(h.get_one("X-Frame-Options"), Some("SAMEORIGIN"));
    assert_eq!(h.get_one("X-Content-Type-Options"), Some("nosniff"));
    assert_eq!(h.get_one("Referrer-Policy"), Some("no-referrer"));
    assert_eq!(h.get_one("Cache-Control"), Some("no-store"));

    let csp = h
        .get_one("Content-Security-Policy")
        .expect("missing CSP header");
    assert!(csp.contains("default-src 'self';"), "{}", csp);
    assert!(
        csp.contains("script-src 'self' 'inline-speculation-rules';"),
        "{}",
        csp
    );
    assert!(csp.contains("style-src 'self';"), "{}", csp);
    assert!(
        csp.contains("img-src 'self' data: https://proxy.prieco.net;"),
        "{}",
        csp
    );
    assert!(csp.contains("connect-src 'self';"), "{}", csp);
    assert!(
        csp.contains("frame-src 'self' https://cartes.app;"),
        "{}",
        csp
    );
    assert!(csp.contains("frame-ancestors 'self';"), "{}", csp);
    assert!(csp.contains("form-action 'self' https:;"), "{}", csp);
    assert!(csp.contains("object-src 'none';"), "{}", csp);
    assert!(csp.contains("base-uri 'self';"), "{}", csp);
    assert!(!csp.contains("'unsafe-inline'"), "{}", csp);
}

#[test]
fn global_headers_relaxes_csp_for_docs_paths() {
    let c = headers_client();
    for path in ["/docs", "/docs/guide"] {
        let res = c.get(path).dispatch();
        assert_eq!(res.status(), Status::Ok, "{}", path);

        let h = res.headers();
        assert_eq!(h.get_one("Access-Control-Allow-Origin"), Some("*"));
        assert_eq!(h.get_one("X-Frame-Options"), Some("SAMEORIGIN"));
        assert_eq!(h.get_one("X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(h.get_one("Referrer-Policy"), Some("no-referrer"));
        assert_eq!(h.get_one("Cache-Control"), Some("no-store"));

        let csp = h
            .get_one("Content-Security-Policy")
            .expect("missing CSP header");
        assert!(csp.contains("default-src 'self';"), "{}", csp);
        assert!(
            csp.contains("script-src 'self' 'unsafe-inline';"),
            "{}",
            csp
        );
        assert!(csp.contains("style-src 'self' 'unsafe-inline';"), "{}", csp);
        assert!(csp.contains("img-src 'self' data:;"), "{}", csp);
        assert!(csp.contains("font-src 'self' data:;"), "{}", csp);
        assert!(csp.contains("frame-ancestors 'self';"), "{}", csp);
        assert!(csp.contains("object-src 'none';"), "{}", csp);
        assert!(csp.contains("base-uri 'self';"), "{}", csp);
    }
}

#[test]
fn global_headers_allows_only_inline_styles_on_benchmark() {
    let c = headers_client();
    let res = c.get("/benchmark").dispatch();
    let csp = res
        .headers()
        .get_one("Content-Security-Policy")
        .expect("missing CSP header")
        .to_string();
    assert!(csp.contains("default-src 'self';"), "{}", csp);
    assert!(csp.contains("style-src 'self' 'unsafe-inline';"), "{}", csp);
    assert!(!csp.contains("script-src"), "{}", csp);
    assert!(csp.contains("object-src 'none';"), "{}", csp);

    let sub = c.get("/benchmark/x").dispatch();
    let sub_csp = sub
        .headers()
        .get_one("Content-Security-Policy")
        .expect("missing CSP header")
        .to_string();
    assert!(sub_csp.contains("style-src 'self';"), "{}", sub_csp);
}

#[test]
fn global_headers_parses_accept_language_variants() {
    let cases: &[(&str, Option<&str>, Option<&str>)] = &[
        ("en-US,en;q=0.9", Some("en"), Some("us")),
        ("DE-AT;q=0.8", Some("de"), Some("at")),
        ("sk", Some("sk"), None),
        ("zz-US", None, Some("us")),
        ("zh-Hant", None, None),
    ];

    for &(header_val, expected_lang, expected_loc) in cases {
        let c = headers_client();
        let res = c
            .get("/")
            .with_host("prieco.net")
            .header(Header::new("Accept-Language", header_val))
            .dispatch();
        assert_eq!(res.status(), Status::Ok);

        let lang = res.cookies().get("lang").map(|ck| ck.value().to_string());
        let loc = res.cookies().get("loc").map(|ck| ck.value().to_string());
        assert_eq!(lang.as_deref(), expected_lang, "lang for {:?}", header_val);
        assert_eq!(loc.as_deref(), expected_loc, "loc for {:?}", header_val);
    }
}

#[test]
fn global_headers_accept_language_cookie_attributes() {
    let c = headers_client();
    let res = c
        .get("/")
        .with_host("prieco.net")
        .header(Header::new("Accept-Language", "en-US,en;q=0.9"))
        .dispatch();

    for name in ["lang", "loc"] {
        let ck = res
            .cookies()
            .get(name)
            .unwrap_or_else(|| panic!("missing {} cookie", name));
        assert_eq!(ck.max_age(), Some(Duration::days(7)), "{}", name);
        assert_eq!(ck.secure(), Some(true), "{}", name);
        assert_eq!(ck.same_site(), Some(SameSite::Lax), "{}", name);
        assert_ne!(
            ck.http_only(),
            Some(true),
            "{} must be readable by JS",
            name
        );
        assert_eq!(ck.path(), Some("/"), "{}", name);
    }
}

#[test]
fn global_headers_does_not_overwrite_existing_lang_or_loc_cookies() {
    let c = headers_client();
    let res = c
        .get("/")
        .with_host("prieco.net")
        .header(Header::new("Accept-Language", "en-US,en;q=0.9"))
        .cookie(Cookie::new("lang", "fr"))
        .cookie(Cookie::new("loc", "fr"))
        .dispatch();
    assert!(res.cookies().get("lang").is_none());
    assert!(res.cookies().get("loc").is_none());
}

#[test]
fn global_headers_skips_accept_language_cookies_on_onion_host() {
    let c = headers_client();
    let res = c
        .get("/")
        .with_host("priecovk7jsuh3tvkh62c6j4oep3l5bldigpzmay26rdpqz357t5dmad.onion")
        .header(Header::new("Accept-Language", "en-US,en;q=0.9"))
        .dispatch();
    assert_eq!(res.status(), Status::Ok);
    assert!(res.cookies().get("lang").is_none());
    assert!(res.cookies().get("loc").is_none());
}
