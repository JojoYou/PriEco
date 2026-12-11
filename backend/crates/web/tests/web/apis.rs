//! Tests for src/routes/apis.rs: proxy SSRF guard, cache version, suggestions,
//! feedback redirect. Everything here is offline (rejections happen before any request).

use std::{fs, sync::Mutex};

use prieco_core::{ANALYTICS, CACHE_VERSION_FILE};
use rocket::http::{ContentType, Cookie, Header, Status};

use crate::support::{ProbeServer, WithHost, client, http, init, unique_u64};
use crate::web::routes::apis::{self, cache_ver, om_sug, proxy_get, proxy_post};

static CACHE_VER_LOCK: Mutex<()> = Mutex::new(());

async fn get_status(u: &str) -> Result<(ContentType, Vec<u8>), Status> {
    init();
    proxy_get(u).await
}

async fn post_status(u: &str) -> Result<(ContentType, Vec<u8>), Status> {
    init();
    proxy_post(u, b"{}".to_vec()).await
}

/* ───────────────────────────── proxy: malformed input ───────────────────────────── */

#[tokio::test]
async fn proxy_unparsable_urls_are_bad_request() {
    for u in [
        "",
        "not a url",
        "/relative.png",
        "//example.com/a.png",
        "http://",
        "http://exa mple.com/",
    ] {
        assert_eq!(
            get_status(u).await.unwrap_err(),
            Status::BadRequest,
            "{:?}",
            u
        );
        assert_eq!(
            post_status(u).await.unwrap_err(),
            Status::BadRequest,
            "{:?}",
            u
        );
    }
}

#[tokio::test]
async fn proxy_invalid_percent_encoding_is_bad_request() {
    // decodes to invalid UTF-8
    assert_eq!(get_status("%FF%FE").await.unwrap_err(), Status::BadRequest);
    assert_eq!(post_status("%FF%FE").await.unwrap_err(), Status::BadRequest);
}

#[tokio::test]
async fn proxy_accepts_percent_encoded_target() {
    // encoded loopback url is decoded first and then rejected by the SSRF guard
    assert_eq!(
        get_status("http%3A%2F%2F127.0.0.1%2Fa.png")
            .await
            .unwrap_err(),
        Status::Forbidden
    );
}

/* ───────────────────────────── proxy: SSRF guard ───────────────────────────── */

#[tokio::test]
async fn proxy_rejects_non_http_schemes() {
    for u in [
        "ftp://example.com/a.png",
        "file:///etc/passwd",
        "gopher://example.com/",
        "javascript:alert(1)",
        "data:image/png;base64,AAAA",
    ] {
        assert_eq!(get_status(u).await.unwrap_err(), Status::Forbidden, "{}", u);
        assert_eq!(
            post_status(u).await.unwrap_err(),
            Status::Forbidden,
            "{}",
            u
        );
    }
}

#[tokio::test]
async fn proxy_rejects_credentials_in_url() {
    for u in [
        "http://user:pw@example.com/a.png",
        "https://user@example.com/a.png",
        "https://:pw@example.com/",
    ] {
        assert_eq!(get_status(u).await.unwrap_err(), Status::Forbidden, "{}", u);
        assert_eq!(
            post_status(u).await.unwrap_err(),
            Status::Forbidden,
            "{}",
            u
        );
    }
}

#[tokio::test]
async fn proxy_rejects_internal_ipv4() {
    for u in [
        "http://127.0.0.1/a.png",
        "http://127.255.255.254/",
        "http://127.1/",
        "http://2130706433/",
        "http://0x7f000001/",
        "http://10.0.0.1/",
        "http://172.16.0.1/",
        "http://172.31.255.255/",
        "http://192.168.1.1/",
        "http://169.254.169.254/latest/meta-data/",
        "http://0.0.0.0/",
        "http://255.255.255.255/",
        "http://192.0.2.1/",
        "http://198.51.100.1/",
        "http://203.0.113.1/",
    ] {
        assert_eq!(get_status(u).await.unwrap_err(), Status::Forbidden, "{}", u);
        assert_eq!(
            post_status(u).await.unwrap_err(),
            Status::Forbidden,
            "{}",
            u
        );
    }
}

#[tokio::test]
async fn proxy_rejects_internal_ipv6() {
    for u in [
        "http://[::1]/",
        "http://[::]/",
        "http://[::ffff:127.0.0.1]/",
        "http://[::ffff:10.0.0.1]/",
        "http://[fc00::1]/",
        "http://[fd12:3456::1]/",
        "http://[fe80::1]/",
        "http://[febf::1]/",
    ] {
        assert_eq!(get_status(u).await.unwrap_err(), Status::Forbidden, "{}", u);
        assert_eq!(
            post_status(u).await.unwrap_err(),
            Status::Forbidden,
            "{}",
            u
        );
    }
}

#[tokio::test]
async fn proxy_rejects_localhost_names() {
    for u in [
        "http://localhost/",
        "http://LOCALHOST:8080/x.png",
        "http://localhost./",
    ] {
        assert_eq!(get_status(u).await.unwrap_err(), Status::Forbidden, "{}", u);
        assert_eq!(
            post_status(u).await.unwrap_err(),
            Status::Forbidden,
            "{}",
            u
        );
    }
}

#[tokio::test]
async fn proxy_rejects_explicit_port_on_internal_host() {
    assert_eq!(
        get_status("http://127.0.0.1:22/").await.unwrap_err(),
        Status::Forbidden
    );
    assert_eq!(
        get_status("https://10.0.0.5:8443/a.js").await.unwrap_err(),
        Status::Forbidden
    );
}

#[tokio::test]
async fn proxy_never_reaches_a_local_server() {
    let srv = ProbeServer::start(|_| http("200 OK", "image/png", b"\x89PNG\r\n\x1a\n"));
    let port = srv.port();
    for host in ["127.0.0.1", "localhost", "[::ffff:127.0.0.1]"] {
        let u = format!("http://{}:{}/a.png", host, port);
        assert_eq!(
            get_status(&u).await.unwrap_err(),
            Status::Forbidden,
            "{}",
            u
        );
        assert_eq!(
            post_status(&u).await.unwrap_err(),
            Status::Forbidden,
            "{}",
            u
        );
    }
    assert_eq!(srv.hits(), 0, "local server received unexpected connection");
}

#[test]
fn proxy_route_rejects_through_rocket() {
    let c = client(rocket::routes![apis::proxy_get, apis::proxy_post]);
    let r = c.get("/proxy?u=http%3A%2F%2F127.0.0.1%2Fx.png").dispatch();
    assert_eq!(r.status(), Status::Forbidden);
    let r = c
        .post("/proxy?u=http%3A%2F%2F10.0.0.1%2F")
        .body("{}")
        .dispatch();
    assert_eq!(r.status(), Status::Forbidden);
    let r = c.get("/proxy?u=nonsense").dispatch();
    assert_eq!(r.status(), Status::BadRequest);
    // `u` is mandatory -> query validation fails with 422
    let r = c.get("/proxy").dispatch();
    assert_eq!(r.status(), Status::UnprocessableEntity);
}

/* ───────────────────────────── cache-ver ───────────────────────────── */

struct CacheVerGuard {
    previous: Option<String>,
}

impl CacheVerGuard {
    fn lock() -> (std::sync::MutexGuard<'static, ()>, Self) {
        let guard = CACHE_VER_LOCK.lock().unwrap();
        let previous = fs::read_to_string(CACHE_VERSION_FILE).ok();
        (guard, Self { previous })
    }
}

impl Drop for CacheVerGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(prev) => {
                let _ = fs::write(CACHE_VERSION_FILE, prev);
            }
            None => {
                let _ = fs::remove_file(CACHE_VERSION_FILE);
            }
        }
    }
}

#[test]
fn cache_ver_unknown_then_trimmed_file_content() {
    init();
    let (_lock, _restore) = CacheVerGuard::lock();
    fs::create_dir_all(std::path::Path::new(CACHE_VERSION_FILE).parent().unwrap()).unwrap();
    let _ = fs::remove_file(CACHE_VERSION_FILE);
    assert_eq!(cache_ver(), "unknown");
    fs::write(CACHE_VERSION_FILE, "  1.2.3 \n").unwrap();
    assert_eq!(cache_ver(), "1.2.3");
    fs::write(CACHE_VERSION_FILE, "").unwrap();
    assert_eq!(cache_ver(), "");
    fs::remove_file(CACHE_VERSION_FILE).unwrap();
    assert_eq!(cache_ver(), "unknown");
}

#[test]
fn cache_ver_route_serves_trimmed_version() {
    init();
    let (_lock, _restore) = CacheVerGuard::lock();
    fs::create_dir_all(std::path::Path::new(CACHE_VERSION_FILE).parent().unwrap()).unwrap();
    let _ = fs::remove_file(CACHE_VERSION_FILE);

    let c = client(rocket::routes![apis::cache_ver]);
    let r = c.get("/cache-ver").dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.into_string().unwrap(), "unknown");

    fs::write(CACHE_VERSION_FILE, " 42.7 \n").unwrap();
    let r = c.get("/cache-ver").dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.into_string().unwrap(), "42.7");
}

/* ───────────────────────────── om_sug ───────────────────────────── */

#[tokio::test]
async fn suggestions_for_empty_query_are_empty_without_network() {
    init();
    for q in ["", "   ", "\t"] {
        let v = om_sug(q).await.into_inner();
        assert_eq!(v, serde_json::json!([q, []]), "{:?}", q);
    }
}

#[test]
fn om_sug_route_empty_query_returns_json() {
    let c = client(rocket::routes![apis::om_sug]);
    let r = c.get("/api/om_sug?q=").dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::JSON));
    assert_eq!(
        r.into_json::<serde_json::Value>().unwrap(),
        serde_json::json!(["", []])
    );
}

/* ───────────────────────────── pageview (/pv) ───────────────────────────── */

#[test]
fn pageview_records_analytics_and_returns_ok() {
    init();
    let c = client(rocket::routes![apis::pageview]);

    ANALYTICS.flush();
    let (visitors_before, _, pageviews_before, _) = ANALYTICS.visitor_stats();
    let unique_ip = format!("198.51.100.{}", (unique_u64() % 250) + 1);

    let r = c
        .get("/pv")
        .with_host("prieco.net")
        .header(Header::new("CF-Connecting-IP", unique_ip))
        .header(Header::new("User-Agent", "PriEcoTest/1.0"))
        .cookie(Cookie::new("loc", "sk"))
        .dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.into_string().unwrap(), "ok");

    ANALYTICS.flush();
    let (visitors_after, _, pageviews_after, _) = ANALYTICS.visitor_stats();
    assert!(
        pageviews_after > pageviews_before,
        "pageviews did not increment: {} -> {}",
        pageviews_before,
        pageviews_after
    );
    assert!(
        visitors_after > visitors_before,
        "visitors did not increment: {} -> {}",
        visitors_before,
        visitors_after
    );
}

#[test]
fn pageview_without_client_ip_is_bad_request() {
    let c = client(rocket::routes![apis::pageview]);
    let r = c.get("/pv").with_host("prieco.net").dispatch();
    assert_eq!(r.status(), Status::BadRequest);
}

/* ───────────────────────────── feedback (send_signal) ───────────────────────────── */

fn feedback(return_path: &str) -> (Status, String) {
    let c = client(rocket::routes![apis::send_signal]);
    let r = c
        .post("/submit_msg")
        .header(ContentType::Form)
        .body(format!(
            "message=hello&return_path={}",
            urlencoding::encode(return_path)
        ))
        .dispatch();
    (
        r.status(),
        r.headers()
            .get_one("Location")
            .unwrap_or_default()
            .to_string(),
    )
}

#[test]
fn feedback_without_signal_config_redirects_back() {
    let (s, loc) = feedback("/roadmap");
    assert_eq!(s, Status::SeeOther);
    assert_eq!(loc, "/roadmap");
}

#[test]
fn feedback_requires_both_fields() {
    let c = client(rocket::routes![apis::send_signal]);
    let r = c
        .post("/submit_msg")
        .header(ContentType::Form)
        .body("message=hi")
        .dispatch();
    assert_eq!(r.status(), Status::UnprocessableEntity);
}

#[test]
fn feedback_refuses_off_site_redirects() {
    for target in [
        "https://evil.example/phish",
        "//evil.example",
        "/\\evil.example",
        "/ok\r\nX-Injected: 1",
        "/ok\nbar",
    ] {
        let (status, loc) = feedback(target);
        assert_eq!(status, Status::SeeOther, "{:?}", target);
        assert_eq!(loc, "/", "redirected to {:?} for {:?}", loc, target);
    }
}
