//! Tests for src/modules/settings.rs (language/location auto detection, page context)
//!
//! Locations come from the GeoLite2 database built into prieco_core, so expected
//! countries are read from the same reader instead of being hard-coded per IP.

use std::{collections::HashMap, net::IpAddr};

use maxminddb::geoip2::Country;
use prieco_core::GEOIP_READER;

use rocket::{
    get,
    http::{Cookie, CookieJar, uri::Host},
    routes,
    serde::json::Json,
};
use serde_json::Value;

use crate::support::{client, unique_u64};
use crate::web::modules::settings;
use prieco_core::search::ranking::goggles::{Goggle, put};

#[get("/probe?<ip>&<host>")]
fn probe(
    ip: Option<String>,
    host: Option<String>,
    jar: &CookieJar<'_>,
) -> Json<HashMap<String, Value>> {
    let mut ctx = HashMap::new();
    let ip: Option<IpAddr> = ip.and_then(|s| s.parse().ok());
    let host = host.unwrap_or_else(|| "prieco.net".to_string());
    let h = Host::parse(&host).unwrap();
    settings::run(&mut ctx, &ip, jar, &h);
    Json(ctx)
}

struct Probe {
    ctx: HashMap<String, Value>,
    set: HashMap<String, Cookie<'static>>,
}

fn run(query: &str, cookies: &[(&str, &str)]) -> Probe {
    let c = client(routes![probe]);
    let mut req = c.get(format!("/probe?{}", query));
    for (k, v) in cookies {
        req = req.cookie(Cookie::new(k.to_string(), v.to_string()));
    }
    let r = req.dispatch();
    let set = r
        .cookies()
        .iter()
        .map(|c| (c.name().to_string(), c.clone()))
        .collect();
    let ctx = r.into_json::<HashMap<String, Value>>().unwrap();
    Probe { ctx, set }
}

impl Probe {
    fn s(&self, k: &str) -> &str {
        self.ctx.get(k).and_then(|v| v.as_str()).unwrap_or_default()
    }
    fn cookie(&self, k: &str) -> Option<&str> {
        self.set.get(k).map(|c| c.value())
    }
}

/// Google DNS, stable US entry in GeoLite2
const US_IP: &str = "8.8.8.8";

/// Lowercased country GeoLite2 reports for `ip`
fn geo(ip: &str) -> Option<String> {
    let ip: IpAddr = ip.parse().unwrap();
    let record: Country = GEOIP_READER.lookup(ip).and_then(|r| r.decode()).ok()??;
    record.country.iso_code.map(|c| c.to_ascii_lowercase())
}

/* ───────────────────────────── defaults ───────────────────────────── */

#[test]
fn defaults_without_ip_or_cookies() {
    let p = run("", &[]);
    assert_eq!(p.s("selected_loc"), "all");
    assert_eq!(p.s("selected_lang"), "all");
    assert_eq!(p.s("selected_theme"), "system");
    assert_eq!(p.s("css_path"), "/static/css/desktop/");
    assert_eq!(p.s("css_theme"), "/static/css/system/");
    assert_eq!(p.s("goggles_ids"), "");
    assert!(p.ctx.get("goggles").unwrap().is_array());
    for k in [
        "osd_title",
        "check_newtab",
        "newtab",
        "check_js",
        "check_post",
        "check_dec",
        "check_safe_off",
    ] {
        assert!(!p.ctx.contains_key(k), "{}", k);
    }
    assert!(p.cookie("loc").is_none(), "no ip -> no location cookie");
    assert!(p.cookie("lang").is_none());
}

/* ───────────────────────────── location detection ───────────────────────────── */

#[test]
fn ip_location_is_detected_and_lowercased() {
    assert_eq!(
        geo(US_IP).as_deref(),
        Some("us"),
        "GeoLite2 changed, pick another US_IP"
    );
    let p = run(&format!("ip={}", US_IP), &[]);
    assert_eq!(p.cookie("loc"), Some("us"));

    // IPv6 goes through the same lookup
    let v6 = "2001:4860:4860::8888";
    let p = run(&format!("ip={}", v6), &[]);
    assert_eq!(p.cookie("loc"), Some(geo(v6).as_deref().unwrap_or("all")));
}

#[test]
fn unknown_or_empty_country_falls_back_to_all() {
    // Private, loopback, reserved and documentation ranges have no country
    for ip in [
        "10.0.0.1",
        "127.0.0.1",
        "192.168.1.1",
        "255.255.255.254",
        "::1",
        "2001:db8::1",
    ] {
        assert_eq!(geo(ip), None, "{} has a country in GeoLite2", ip);
        let p = run(&format!("ip={}", ip), &[]);
        assert_eq!(p.cookie("loc"), Some("all"), "{}", ip);
    }
}

#[test]
fn unspecified_ip_is_treated_as_missing() {
    let p = run("ip=0.0.0.0", &[]);
    assert!(p.cookie("loc").is_none());
}

#[test]
fn location_cookie_attributes() {
    let p = run(&format!("ip={}", US_IP), &[]);
    let c = &p.set["loc"];
    assert_eq!(c.max_age(), Some(rocket::time::Duration::days(7)));
    assert_eq!(c.secure(), Some(true));
    assert_ne!(c.http_only(), Some(true), "readable by JS");
}

#[test]
fn existing_location_cookie_is_respected() {
    let p = run(&format!("ip={}", US_IP), &[("loc", "de")]);
    assert!(
        p.cookie("loc").is_none(),
        "must not overwrite the user's choice"
    );
    assert_eq!(p.s("selected_loc"), "de");
}

#[test]
fn onion_host_never_geolocates() {
    let p = run(&format!("ip={}&host=abc.onion", US_IP), &[]);
    assert_eq!(p.cookie("loc"), Some("all"));
    assert_eq!(p.s("osd_title"), " (Onion)");
}

/* ───────────────────────────── language detection ───────────────────────────── */

#[test]
fn language_is_derived_from_location_cookie() {
    for (loc, lang) in [
        ("at", "de"),
        ("sk", "sk"),
        ("us", "en"),
        ("cn", "all"),
        ("zz", "all"),
        ("all", "all"),
    ] {
        let p = run("", &[("loc", loc)]);
        assert_eq!(p.cookie("lang"), Some(lang), "{}", loc);
    }
}

#[test]
fn onion_language_is_all() {
    let p = run("host=abc.onion", &[("loc", "sk")]);
    assert_eq!(p.cookie("lang"), Some("all"));
}

#[test]
fn existing_language_cookie_is_respected() {
    let p = run("", &[("loc", "at"), ("lang", "en")]);
    assert!(p.cookie("lang").is_none());
    assert_eq!(p.s("selected_lang"), "en");
    assert_eq!(p.s("selected_loc"), "at");
}

/// On the first visit the detected location is written and immediately used
/// to derive the language and render the page context.
#[test]
fn first_visit_applies_detected_location_and_language() {
    let p = run(&format!("ip={}", US_IP), &[]);
    assert_eq!(p.cookie("loc"), Some("us"));
    assert_eq!(
        p.s("selected_loc"),
        "us",
        "page rendered with stale location"
    );
    assert_eq!(
        p.cookie("lang"),
        Some("en"),
        "language not detected on first visit"
    );
}

/* ───────────────────────────── appearance flags ───────────────────────────── */

#[test]
fn newtab_js_post_flags() {
    let p = run("", &[("newtab", "1"), ("js", "1"), ("post", "1")]);
    assert_eq!(p.ctx["check_newtab"], 1);
    assert_eq!(p.s("newtab"), "target='_blank'");
    assert_eq!(p.ctx["check_js"], 1);
    assert_eq!(p.ctx["check_post"], 1);
}

#[test]
fn decentralization_flag_only_when_zero() {
    assert_eq!(run("", &[("dec", "0")]).ctx["check_dec"], 1);
    assert!(!run("", &[("dec", "1")]).ctx.contains_key("check_dec"));
    assert!(!run("", &[("dec", "")]).ctx.contains_key("check_dec"));
}

#[test]
fn safe_search_off_flag_only_when_zero() {
    assert_eq!(run("", &[("safe", "0")]).ctx["check_safe_off"], 1);
    assert!(!run("", &[]).ctx.contains_key("check_safe_off"));
    assert!(!run("", &[("safe", "1")]).ctx.contains_key("check_safe_off"));
    assert!(!run("", &[("safe", "")]).ctx.contains_key("check_safe_off"));
}

#[test]
fn themes() {
    for (theme, css) in [
        ("light", "/static/css/light/"),
        ("dark", "/static/css/dark/"),
        ("system", "/static/css/system/"),
        ("neon", "/static/css/system/"),
    ] {
        let p = run("", &[("theme", theme)]);
        assert_eq!(p.s("selected_theme"), theme);
        assert_eq!(p.s("css_theme"), css, "{}", theme);
    }
}

#[test]
fn screen_width_selects_mobile_or_desktop_css() {
    for (w, css) in [
        ("320", "/static/css/mobile/"),
        ("889", "/static/css/mobile/"),
        ("0", "/static/css/mobile/"),
        ("890", "/static/css/desktop/"),
        ("1920", "/static/css/desktop/"),
        ("abc", "/static/css/desktop/"),
        ("-5", "/static/css/desktop/"),
        ("99999999999", "/static/css/desktop/"),
    ] {
        let p = run("", &[("screen_width", w)]);
        assert_eq!(p.s("css_path"), css, "{}", w);
    }
}

/* ───────────────────────────── goggles ───────────────────────────── */

#[test]
fn active_goggle_ids_are_parsed() {
    let p = run("", &[("active_goggles", "3, 1,x,,2")]);
    let mut ids: Vec<&str> = p.s("goggles_ids").split(',').collect();
    ids.sort();
    assert_eq!(ids, vec!["1", "2", "3"]);
}

#[test]
fn public_goggles_are_listed_and_marked_checked() {
    let g = Goggle {
        id: unique_u64(),
        name: "Listed".into(),
        author: "Tester".into(),
        public: true,
        avatar: "#00ff00".into(),
        url: "https://example.com/x.goggle".into(),
        fetched_at: time::OffsetDateTime::now_utc().unix_timestamp(),
        ..Default::default()
    };
    put(&g);

    let hidden = Goggle {
        id: unique_u64(),
        public: false,
        ..Default::default()
    };
    put(&hidden);

    let p = run("", &[("active_goggles", &g.id.to_string())]);
    let list = p.ctx["goggles"].as_array().unwrap();
    let entry = list
        .iter()
        .find(|e| e["id"] == g.id)
        .expect("public goggle missing");
    assert_eq!(entry["name"], "Listed");
    assert_eq!(entry["author"], "Tester");
    assert_eq!(entry["source_url"], "https://example.com/x.goggle");
    assert_eq!(entry["avatar"], "00ff00");
    assert_eq!(entry["checked"], true);
    assert!(!list.iter().any(|e| e["id"] == hidden.id));

    let p = run("", &[]);
    let list = p.ctx["goggles"].as_array().unwrap();
    let entry = list.iter().find(|e| e["id"] == g.id).unwrap();
    assert_eq!(entry["checked"], false);
}
