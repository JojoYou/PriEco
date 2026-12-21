//! Tests for src/routes/pages.rs (pure helpers, guards, form/cookie/API routes).
//! Template-rendered pages, archive blobs, and blog/RSS live in `pages_render.rs`.

use std::collections::HashMap;

use rocket::{
    get,
    http::{ContentType, Cookie, Header, SameSite, Status},
    local::blocking::{Client, LocalResponse},
    routes,
};

use crate::support::client;
use crate::web::routes::pages::{
    self, ClientIp, apply_goggles, country_info, export_quick_tune, goggles_tint, handle_shortcuts,
    index_head, indexnow_get, indexnow_post, load_goggle, set_preferences, settings_update,
    submit_post, submit_roadmap_vote, update_qt,
};
use prieco_core::search::ranking::goggles::{domain_str_to_id, parse_goggle};

struct Resp {
    status: Status,
    location: String,
    cookies: HashMap<String, Cookie<'static>>,
}

impl Resp {
    fn from_local(r: LocalResponse<'_>) -> Self {
        let status = r.status();
        let location = r
            .headers()
            .get_one("Location")
            .unwrap_or_default()
            .to_string();
        let cookies = r
            .cookies()
            .iter()
            .map(|c| (c.name().to_string(), c.clone()))
            .collect();
        Self {
            status,
            location,
            cookies,
        }
    }

    fn cookie(&self, name: &str) -> Option<&Cookie<'static>> {
        self.cookies.get(name)
    }
}

fn location(r: &LocalResponse<'_>) -> String {
    r.headers()
        .get_one("Location")
        .unwrap_or_default()
        .to_string()
}

fn cookie(r: &LocalResponse<'_>, name: &str) -> Option<Cookie<'static>> {
    r.cookies().get(name).cloned()
}

fn is_removal(c: &Cookie<'_>) -> bool {
    c.value().is_empty() && c.max_age().is_none_or(|a| a.is_zero() || a.is_negative())
}

/* ───────────────────────────── country_info ───────────────────────────── */

#[test]
fn country_info_known_codes() {
    assert_eq!(country_info("sk"), ("Slovakia", "🇸🇰"));
    assert_eq!(country_info("de"), ("Germany", "🇩🇪"));
    assert_eq!(country_info("us").1, "🇺🇸");
    assert_eq!(country_info("ar"), ("Argentina", "🇦🇷"));
    assert_eq!(country_info("zw"), ("Zimbabwe", "🇿🇼"));
}

#[test]
fn country_info_is_case_insensitive() {
    assert_eq!(country_info("SK"), country_info("sk"));
    assert_eq!(country_info("Sk"), country_info("sk"));
}

#[test]
fn country_info_unknown_codes() {
    for c in ["", "zz", "xx", "all", "slovakia", "s", "sk ", "🇸🇰"] {
        assert_eq!(country_info(c), ("Unknown", "🏳"), "{:?}", c);
    }
}

/// Codes without a flag of their own: Netherlands Antilles -> Bonaire,
/// Serbia and Montenegro -> Serbia, uk -> alias of gb
const LEGACY_COUNTRY_FLAGS: &[(&str, &str)] = &[("an", "🇧🇶"), ("cs", "🇷🇸"), ("uk", "🇬🇧")];

/// Every arm of the big match is parsed from the source and checked for consistency:
/// unique codes, non-empty names, and the flag must be the regional indicator pair
/// of its own code (except LEGACY_COUNTRY_FLAGS).
#[test]
fn country_info_table_is_consistent() {
    let src = include_str!("../../src/routes/pages.rs");
    let start = src.find("pub fn country_info").unwrap();
    let body = &src[start..];
    let body = &body[..body.find("_ => (\"Unknown\"").unwrap()];

    let mut seen = std::collections::HashSet::new();
    let mut bad_flags = Vec::new();
    let mut count = 0;
    for line in body.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('"') else {
            continue;
        };
        let Some((code, _)) = rest.split_once('"') else {
            continue;
        };
        count += 1;
        assert!(seen.insert(code.to_string()), "duplicate code {}", code);
        let (name, flag) = country_info(code);
        // Retired or alias codes intentionally show the flag of today's country
        if LEGACY_COUNTRY_FLAGS.contains(&(code, flag)) {
            continue;
        }
        assert_ne!(name, "Unknown", "{}", code);
        assert!(!name.trim().is_empty());
        let expected: String = code
            .chars()
            .map(|c| char::from_u32(0x1F1E6 + (c as u32 - 'a' as u32)).unwrap())
            .collect();
        if flag != expected {
            bad_flags.push(format!("{} -> {}", code, flag));
        }
    }
    assert!(count > 200, "parsed only {} entries", count);
    assert!(
        bad_flags.is_empty(),
        "flags not matching their code: {:?}",
        bad_flags
    );
}

/// Every country that the language auto detection knows has a display name.
#[test]
fn country_info_covers_language_detection_countries() {
    let missing: Vec<&str> = prieco_core::COUNTRY_TO_LANG
        .keys()
        .copied()
        .filter(|c| country_info(c).0 == "Unknown")
        .collect();
    assert!(missing.is_empty(), "codes without a country: {:?}", missing);
}

#[test]
fn country_info_uk_and_gb_are_the_same_country() {
    assert_eq!(country_info("gb"), country_info("uk"));
    assert_eq!(country_info("gb").0, "United Kingdom");
}

/* ───────────────────────────── goggles_tint ───────────────────────────── */

#[test]
fn tint_defaults() {
    let (ct, css) = goggles_tint(None, None);
    assert_eq!(ct, ContentType::CSS);
    assert_eq!(css, ". { background-color: #14141E66; }");
}

#[test]
fn tint_valid_hex_with_and_without_hash() {
    assert_eq!(
        goggles_tint(Some("ff00AA"), Some("card")).1,
        ".card { background-color: #ff00AA66; }"
    );
    assert_eq!(
        goggles_tint(Some("#123456"), Some("x")).1,
        ".x { background-color: #12345666; }"
    );
    assert_eq!(
        goggles_tint(Some("##123456"), Some("x")).1,
        ".x { background-color: #12345666; }"
    );
}

#[test]
fn tint_invalid_hex_falls_back() {
    for t in [
        "", "fff", "1234567", "gggggg", "12345z", "#12 456", "ŽŽŽ", "red",
    ] {
        assert!(
            goggles_tint(Some(t), Some("x")).1.contains("#14141E66"),
            "{:?}",
            t
        );
    }
}

/// `target` strips non-identifier characters so it cannot inject CSS rules.
#[test]
fn tint_target_cannot_inject_css() {
    let (_, css) = goggles_tint(Some("ffffff"), Some("x{} body{display:none} .y"));
    assert_eq!(css, ".xbodydisplaynoney { background-color: #ffffff66; }");

    let (_, css_ident) = goggles_tint(Some("abcdef"), Some("my_card-1"));
    assert_eq!(css_ident, ".my_card-1 { background-color: #abcdef66; }");
}

#[test]
fn tint_route_serves_css() {
    let c = client(routes![goggles_tint]);
    let r = c
        .get("/static/css/goggles_tint.css.hbs?tint=00ff00&target=g1")
        .dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::CSS));
    assert_eq!(
        r.into_string().unwrap(),
        ".g1 { background-color: #00ff0066; }"
    );
}

/* ───────────────────────────── index_head ───────────────────────────── */

#[test]
fn index_head_is_empty_body() {
    assert_eq!(index_head(), "");
}

#[test]
fn index_head_route_answers_head() {
    let c = client(routes![pages::index_head]);
    let r = c.head("/").dispatch();
    assert_eq!(r.status(), Status::Ok);
}

/* ───────────────────────────── ClientIp ───────────────────────────── */

#[get("/ip")]
fn ip_route(ip: ClientIp) -> String {
    ip.0.to_string()
}

fn ip_client() -> Client {
    client(routes![ip_route])
}

#[test]
fn client_ip_prefers_cloudflare_header() {
    let c = ip_client();
    let r = c
        .get("/ip")
        .header(Header::new("CF-Connecting-IP", "1.2.3.4"))
        .header(Header::new("X-Forwarded-For", "5.6.7.8"))
        .header(Header::new("X-Real-IP", "9.9.9.9"))
        .dispatch();
    assert_eq!(r.into_string().unwrap(), "1.2.3.4");
}

#[test]
fn client_ip_uses_first_forwarded_for_entry() {
    let c = ip_client();
    let r = c
        .get("/ip")
        .header(Header::new("X-Forwarded-For", " 5.6.7.8 , 10.0.0.1"))
        .dispatch();
    assert_eq!(r.into_string().unwrap(), "5.6.7.8");
}

#[test]
fn client_ip_real_ip_header() {
    let c = ip_client();
    let r = c
        .get("/ip")
        .header(Header::new("X-Real-IP", "9.9.9.9"))
        .dispatch();
    assert_eq!(r.into_string().unwrap(), "9.9.9.9");
}

#[test]
fn client_ip_ipv6() {
    let c = ip_client();
    let r = c
        .get("/ip")
        .header(Header::new("CF-Connecting-IP", "2001:db8::1"))
        .dispatch();
    assert_eq!(r.into_string().unwrap(), "2001:db8::1");
}

#[test]
fn client_ip_invalid_headers_fall_through() {
    let c = ip_client();
    let r = c
        .get("/ip")
        .header(Header::new("CF-Connecting-IP", "not-an-ip"))
        .header(Header::new("X-Forwarded-For", "garbage, 1.1.1.1"))
        .header(Header::new("X-Real-IP", "8.8.4.4"))
        .dispatch();
    assert_eq!(r.into_string().unwrap(), "8.8.4.4");
}

#[test]
fn client_ip_falls_back_to_socket_address() {
    let c = ip_client();
    let r = c
        .get("/ip")
        .remote("7.7.7.7:1234".parse().unwrap())
        .dispatch();
    assert_eq!(r.into_string().unwrap(), "7.7.7.7");
}

#[test]
fn client_ip_without_any_source_is_bad_request() {
    let c = ip_client();
    let r = c.get("/ip").dispatch();
    assert_eq!(r.status(), Status::BadRequest);
}

/* ───────────────────────────── shortcuts ───────────────────────────── */

fn shortcuts_client() -> Client {
    client(routes![handle_shortcuts])
}

fn post_shortcut(c: &Client, form: &str, existing: Option<&str>) -> (Status, String, Vec<String>) {
    let mut req = c.post("/").header(ContentType::Form).body(form);
    if let Some(v) = existing {
        req = req.cookie(Cookie::new(
            "shortcuts",
            urlencoding::encode(v).into_owned(),
        ));
    }
    let r = req.dispatch();
    let status = r.status();
    let loc = location(&r);
    let items = cookie(&r, "shortcuts")
        .map(|c| {
            urlencoding::decode(c.value())
                .unwrap()
                .split(',')
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    (status, loc, items)
}

/// Names and urls are stored percent encoded (so "," in a name stays one shortcut);
/// decode each part to compare what the user typed.
fn decoded(items: &[String]) -> Vec<String> {
    let dec = |s: &str| urlencoding::decode(s).unwrap().into_owned();
    items
        .iter()
        .map(|i| match i.split_once('=') {
            Some((n, u)) => format!("{}={}", dec(n), dec(u)),
            None => i.clone(),
        })
        .collect()
}

#[test]
fn shortcut_add_first_inserts_dummy_and_adds_https() {
    let c = shortcuts_client();
    let (status, loc, items) = post_shortcut(
        &c,
        "action=add&shortcut_name=Git&shortcut_url=github.com",
        None,
    );
    assert_eq!(status, Status::SeeOther);
    assert_eq!(loc, "/");
    assert_eq!(
        decoded(&items),
        vec!["dummy=dummy", "Git=https://github.com"]
    );
}

#[test]
fn shortcut_add_keeps_explicit_scheme() {
    let c = shortcuts_client();
    let (_, _, items) = post_shortcut(
        &c,
        "action=add&shortcut_name=Old&shortcut_url=http%3A%2F%2Fold.example",
        Some("dummy=dummy"),
    );
    assert_eq!(
        decoded(&items),
        vec!["dummy=dummy", "Old=http://old.example"]
    );
}

#[test]
fn shortcut_add_without_name_or_url_changes_nothing() {
    let c = shortcuts_client();
    let (_, _, items) = post_shortcut(
        &c,
        "action=add&shortcut_name=X",
        Some("dummy=dummy,A=https://a.com"),
    );
    assert_eq!(items, vec!["dummy=dummy", "A=https://a.com"]);

    let (_, _, items) = post_shortcut(
        &c,
        "action=add&shortcut_url=x.com",
        Some("dummy=dummy,A=https://a.com"),
    );
    assert_eq!(items, vec!["dummy=dummy", "A=https://a.com"]);
}

#[test]
fn shortcut_edit() {
    let c = shortcuts_client();
    let (_, _, items) = post_shortcut(
        &c,
        "action=edit&shortcut_id=1&shortcut_name=B&shortcut_url=b.com",
        Some("dummy=dummy,A=https://a.com"),
    );
    assert_eq!(decoded(&items), vec!["dummy=dummy", "B=https://b.com"]);
}

#[test]
fn shortcut_edit_keeps_explicit_http_scheme() {
    let c = shortcuts_client();
    let (_, _, items) = post_shortcut(
        &c,
        "action=edit&shortcut_id=1&shortcut_name=Plain&shortcut_url=http%3A%2F%2Fplain.example",
        Some("dummy=dummy,A=https://a.com"),
    );
    assert_eq!(
        decoded(&items),
        vec!["dummy=dummy", "Plain=http://plain.example"]
    );
}

#[test]
fn shortcut_id_zero_boundary() {
    let c = shortcuts_client();
    let (_, _, items) = post_shortcut(
        &c,
        "action=edit&shortcut_id=0&shortcut_name=Zero&shortcut_url=zero.example",
        Some("dummy=dummy,A=https://a.com"),
    );
    assert_eq!(
        decoded(&items),
        vec!["Zero=https://zero.example", "A=https://a.com"]
    );

    let (_, _, items) = post_shortcut(
        &c,
        "action=delete&shortcut_id=0",
        Some("dummy=dummy,A=https://a.com"),
    );
    assert_eq!(items, vec!["A=https://a.com"]);
}

#[test]
fn shortcut_edit_out_of_range_is_ignored() {
    let c = shortcuts_client();
    let (_, _, items) = post_shortcut(
        &c,
        "action=edit&shortcut_id=9&shortcut_name=B&shortcut_url=b.com",
        Some("dummy=dummy,A=https://a.com"),
    );
    assert_eq!(items, vec!["dummy=dummy", "A=https://a.com"]);
}

#[test]
fn shortcut_delete() {
    let c = shortcuts_client();
    let (_, _, items) = post_shortcut(
        &c,
        "action=delete&shortcut_id=1",
        Some("dummy=dummy,A=https://a.com,B=https://b.com"),
    );
    assert_eq!(items, vec!["dummy=dummy", "B=https://b.com"]);
}

#[test]
fn shortcut_delete_out_of_range_and_missing_id() {
    let c = shortcuts_client();
    let (_, _, items) = post_shortcut(
        &c,
        "action=delete&shortcut_id=5",
        Some("dummy=dummy,A=https://a.com"),
    );
    assert_eq!(items, vec!["dummy=dummy", "A=https://a.com"]);
    let (_, _, items) = post_shortcut(&c, "action=delete", Some("dummy=dummy,A=https://a.com"));
    assert_eq!(items, vec!["dummy=dummy", "A=https://a.com"]);
}

#[test]
fn shortcut_unknown_action_rewrites_same_cookie() {
    let c = shortcuts_client();
    let (_, _, items) = post_shortcut(&c, "action=explode", Some("dummy=dummy,A=https://a.com"));
    assert_eq!(items, vec!["dummy=dummy", "A=https://a.com"]);
}

#[test]
fn shortcut_cookie_attributes() {
    let c = shortcuts_client();
    let r = c
        .post("/")
        .header(ContentType::Form)
        .body("action=add&shortcut_name=A&shortcut_url=a.com")
        .dispatch();
    let ck = cookie(&r, "shortcuts").unwrap();
    assert_eq!(ck.max_age(), Some(rocket::time::Duration::days(365)));
    assert_eq!(ck.secure(), Some(true));
    assert_ne!(ck.http_only(), Some(true), "readable by JS");
}

#[test]
fn shortcut_missing_action_is_unprocessable() {
    let c = shortcuts_client();
    let r = c
        .post("/")
        .header(ContentType::Form)
        .body("shortcut_name=A")
        .dispatch();
    assert_eq!(r.status(), Status::UnprocessableEntity);
}

/// Names and URLs are percent-encoded before joining by ",", so a comma in a
/// name stays one shortcut and deletes cleanly.
#[test]
fn shortcut_name_with_comma_stays_one_shortcut() {
    let c = shortcuts_client();
    let (_, _, items) = post_shortcut(
        &c,
        "action=add&shortcut_name=a%2Cb&shortcut_url=x.com",
        None,
    );
    let stored = items.join(",");
    let (_, _, after) = post_shortcut(&c, "action=delete&shortcut_id=1", Some(&stored));
    assert_eq!(after, vec!["dummy=dummy"], "left over: {:?}", after);
}

/* ───────────────────────────── settings_update ───────────────────────────── */

fn post_settings(form: &str, cookies: &[(&str, &str)]) -> Resp {
    let c = client(routes![settings_update]);
    let mut req = c
        .post("/settings_update")
        .header(ContentType::Form)
        .body(form);
    for (k, v) in cookies {
        req = req.cookie(Cookie::new(k.to_string(), v.to_string()));
    }
    Resp::from_local(req.dispatch())
}

#[test]
fn settings_update_sets_cookies_and_redirects_home() {
    let r = post_settings(
        "newtab=on&index=on&theme=dark&lang=sk&loc=sk&js=on&post=on&safe=on",
        &[],
    );
    assert_eq!(r.status, Status::SeeOther);
    assert_eq!(r.location, "/");
    for (k, v) in [
        ("newtab", "1"),
        ("index", "1"),
        ("theme", "dark"),
        ("lang", "sk"),
        ("loc", "sk"),
        ("js", "1"),
        ("post", "1"),
    ] {
        let ck = r.cookie(k).unwrap_or_else(|| panic!("{} not set", k));
        assert_eq!(ck.value(), v, "{}", k);
        assert_eq!(ck.max_age(), Some(rocket::time::Duration::days(365)));
    }
}

#[test]
fn settings_update_removes_unchecked_flags() {
    let r = post_settings(
        "",
        &[("newtab", "1"), ("index", "1"), ("js", "1"), ("post", "1")],
    );
    for k in ["newtab", "index", "js", "post"] {
        let ck = r
            .cookie(k)
            .unwrap_or_else(|| panic!("no removal cookie for {}", k));
        assert!(is_removal(ck), "{} not removed: {:?}", k, ck);
    }
}

#[test]
fn settings_update_safe_search_uses_inverted_checkbox_logic() {
    // Omitting `safe` turns safe search OFF by setting safe=0
    let r = post_settings("", &[]);
    let ck = r.cookie("safe").expect("safe=0 cookie must be set");
    assert_eq!(ck.value(), "0");
    assert_eq!(ck.max_age(), Some(rocket::time::Duration::days(365)));
    assert_eq!(ck.secure(), Some(true));
    assert_eq!(ck.path(), Some("/"));

    // Submitting `safe=on` turns safe search ON by removing the `safe` cookie
    let r = post_settings("safe=on", &[("safe", "0")]);
    let ck = r.cookie("safe").expect("safe removal cookie must be set");
    assert!(is_removal(ck), "safe not removed: {:?}", ck);
}

#[test]
fn settings_update_system_theme_removes_cookie() {
    let r = post_settings("theme=system", &[("theme", "dark")]);
    assert!(is_removal(r.cookie("theme").unwrap()));
}

#[test]
fn settings_update_missing_lang_loc_theme_are_untouched() {
    let r = post_settings("", &[("lang", "de"), ("loc", "at"), ("theme", "light")]);
    assert!(r.cookie("lang").is_none());
    assert!(r.cookie("loc").is_none());
    assert!(r.cookie("theme").is_none());
}

/* ───────────────────────────── set_preferences ───────────────────────────── */

fn get_set(query: &str, cookies: &[(&str, &str)]) -> Resp {
    let c = client(routes![set_preferences]);
    let mut req = c.get(format!("/set?{}", query));
    for (k, v) in cookies {
        req = req.cookie(Cookie::new(k.to_string(), v.to_string()));
    }
    Resp::from_local(req.dispatch())
}

#[test]
fn set_preferences_sets_strict_secure_cookies() {
    let r = get_set(
        "lang=de&loc=at&theme=light&newtab=1&js=1&index=1&post=1",
        &[],
    );
    assert_eq!(r.status, Status::SeeOther);
    for (k, v) in [
        ("lang", "de"),
        ("loc", "at"),
        ("theme", "light"),
        ("newtab", "1"),
        ("js", "1"),
        ("index", "1"),
        ("post", "1"),
    ] {
        let ck = r.cookie(k).unwrap_or_else(|| panic!("{}", k));
        assert_eq!(ck.value(), v);
        assert_eq!(ck.same_site(), Some(SameSite::Strict));
        assert_eq!(ck.secure(), Some(true));
        assert_eq!(ck.path(), Some("/"));
    }
}

#[test]
fn set_preferences_zero_and_non_one_values_remove_flags() {
    let r = get_set(
        "newtab=0&js=0&index=0&post=0",
        &[("newtab", "1"), ("js", "1"), ("index", "1"), ("post", "1")],
    );
    for k in ["newtab", "js", "index", "post"] {
        assert!(is_removal(r.cookie(k).unwrap()), "{}", k);
    }

    let r = get_set(
        "newtab=2&js=5&index=9&post=255",
        &[("newtab", "1"), ("js", "1"), ("index", "1"), ("post", "1")],
    );
    for k in ["newtab", "js", "index", "post"] {
        assert!(is_removal(r.cookie(k).unwrap()), "non-1 value for {}", k);
    }
}

#[test]
fn set_preferences_sets_system_theme_cookie() {
    let r = get_set("theme=system", &[]);
    assert_eq!(r.status, Status::SeeOther);
    let ck = r.cookie("theme").expect("theme cookie must be set");
    assert_eq!(ck.value(), "system");
}

#[test]
fn set_preferences_without_params_changes_nothing() {
    let r = get_set("", &[("lang", "sk")]);
    assert_eq!(r.location, "/");
    assert!(r.cookies.is_empty());
}

#[test]
fn set_preferences_redirects_to_local_paths() {
    assert_eq!(
        get_set("return_to=%2Fsearch%3Fq%3Drust", &[]).location,
        "/search?q=rust"
    );
    assert_eq!(get_set("return_to=%2Fsettings", &[]).location, "/settings");
}

#[test]
fn set_preferences_refuses_absolute_redirects() {
    for target in [
        "https%3A%2F%2Fevil.example",
        "evil.example",
        "javascript%3Aalert(1)",
    ] {
        assert_eq!(
            get_set(&format!("return_to={}", target), &[]).location,
            "/",
            "{}",
            target
        );
    }
}

#[test]
fn set_preferences_refuses_protocol_relative_and_control_char_redirects() {
    for target in [
        "%2F%2Fevil.example%2Fx",
        "%2F%5Cevil.example",
        "%2Fok%0D%0ASet-Cookie%3A%20a%3Db",
        "%2Fok%0Abar",
    ] {
        let r = get_set(&format!("return_to={}", target), &[]);
        assert_eq!(r.status, Status::SeeOther, "{}", target);
        assert_eq!(
            r.location, "/",
            "redirected to {} for {}",
            r.location, target
        );
    }
}

/* ───────────────────────────── apply_goggles ───────────────────────────── */

fn apply(query: &str, cookies: &[(&str, &str)]) -> Resp {
    let c = client(routes![apply_goggles]);
    let mut req = c.get(format!("/goggles/apply{}", query));
    for (k, v) in cookies {
        req = req.cookie(Cookie::new(k.to_string(), v.to_string()));
    }
    Resp::from_local(req.dispatch())
}

#[test]
fn apply_goggles_sets_joined_ids() {
    let r = apply("?ids=1&ids=22&ids=18446744073709551615", &[]);
    assert_eq!(r.status, Status::SeeOther);
    assert_eq!(r.location, "/goggles");
    assert_eq!(
        r.cookie("active_goggles").unwrap().value(),
        "1,22,18446744073709551615"
    );
}

#[test]
fn apply_goggles_without_ids_removes_cookie() {
    let r = apply("", &[("active_goggles", "1,2")]);
    assert_eq!(r.status, Status::SeeOther);
    assert_eq!(r.location, "/goggles");
    assert!(is_removal(r.cookie("active_goggles").unwrap()));
}

#[test]
fn apply_goggles_rejects_non_numeric_ids() {
    // `ids: Option<Vec<u64>>` treats malformed query input as None -> clears cookie and redirects
    let r = apply("?ids=abc", &[]);
    assert_eq!(r.status, Status::SeeOther);
    assert_eq!(r.location, "/goggles");
    assert!(
        r.cookie("active_goggles").is_none_or(is_removal),
        "non-numeric ids must not set active_goggles: {:?}",
        r.cookie("active_goggles")
    );

    let r = apply("?ids=abc", &[("active_goggles", "1,2")]);
    assert_eq!(r.status, Status::SeeOther);
    assert!(is_removal(r.cookie("active_goggles").unwrap()));
}

/* ───────────────────────────── quick tune ───────────────────────────── */

fn qt_post(form: &str, existing: Option<&str>) -> Resp {
    let c = client(routes![update_qt]);
    let mut req = c
        .post("/quick_tune_update")
        .header(ContentType::Form)
        .body(form);
    if let Some(v) = existing {
        req = req.cookie(Cookie::new("prieco_qt_prefs", v.to_string()));
    }
    Resp::from_local(req.dispatch())
}

fn qt_prefs(r: &Resp) -> serde_json::Value {
    serde_json::from_str(r.cookie("prieco_qt_prefs").unwrap().value()).unwrap()
}

#[test]
fn quick_tune_adds_preferences_and_sets_cookie_attributes() {
    let r = qt_post(
        "return_url=%2Fsearch&prefs[alpha]=boost&prefs[beta]=downrank&prefs[gamma]=discard",
        None,
    );
    assert_eq!(r.status, Status::SeeOther);
    assert_eq!(r.location, "/search");
    let ck = r.cookie("prieco_qt_prefs").unwrap();
    assert_eq!(ck.path(), Some("/"));
    assert_eq!(ck.max_age(), Some(rocket::time::Duration::days(365)));
    let v = qt_prefs(&r);
    assert_eq!(v["boost"], serde_json::json!(["alpha"]));
    assert_eq!(v["downrank"], serde_json::json!(["beta"]));
    assert_eq!(v["discard"], serde_json::json!(["gamma"]));
}

#[test]
fn quick_tune_moves_domain_between_lists_without_duplicates() {
    let existing = r#"{"boost":["alpha","keep"],"downrank":[],"discard":["alpha"]}"#;
    let r = qt_post("return_url=%2F&prefs[alpha]=downrank", Some(existing));
    let v = qt_prefs(&r);
    assert_eq!(v["boost"], serde_json::json!(["keep"]));
    assert_eq!(v["downrank"], serde_json::json!(["alpha"]));
    assert_eq!(v["discard"], serde_json::json!([]));
}

#[test]
fn quick_tune_unknown_action_clears_domain() {
    let existing = r#"{"boost":["alpha"],"downrank":[],"discard":[]}"#;
    let v = qt_prefs(&qt_post("return_url=%2F&prefs[alpha]=none", Some(existing)));
    assert_eq!(v["boost"], serde_json::json!([]));
}

#[test]
fn quick_tune_invalid_existing_cookie_starts_fresh() {
    let v = qt_prefs(&qt_post(
        "return_url=%2F&prefs[alpha]=boost",
        Some("not json"),
    ));
    assert_eq!(v["boost"], serde_json::json!(["alpha"]));
}

#[test]
fn quick_tune_refuses_off_site_redirects() {
    for target in [
        "https%3A%2F%2Fevil.example%2Fphish",
        "%2F%2Fevil.example",
        "%2F%5Cevil.example",
    ] {
        let r = qt_post(&format!("return_url={}&prefs[a]=boost", target), None);
        assert_eq!(r.status, Status::SeeOther, "{}", target);
        assert_eq!(
            r.location, "/",
            "redirected to {} for {}",
            r.location, target
        );
    }
}

#[test]
fn quick_tune_missing_return_url_is_unprocessable() {
    let r = qt_post("prefs[alpha]=boost", None);
    assert_eq!(r.status, Status::UnprocessableEntity);
    assert!(r.cookie("prieco_qt_prefs").is_none());
}

#[test]
fn quick_tune_export_is_a_valid_goggle_download() {
    let c = client(routes![export_quick_tune]);
    let prefs = r#"{"boost":["a.com"],"downrank":["b.com"],"discard":["c.com"]}"#;
    let r = c
        .get("/quick_tune/export")
        .cookie(Cookie::new(
            "prieco_qt_prefs",
            urlencoding::encode(prefs).into_owned(),
        ))
        .dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::Plain));
    assert_eq!(
        r.headers().get_one("Content-Disposition"),
        Some("attachment; filename=\"my_prieco.goggle\"")
    );
    let text = r.into_string().unwrap();
    assert!(text.contains("$boost=3,site=a.com"));
    assert!(text.contains("$downrank=3,site=b.com"));
    assert!(text.contains("$discard,site=c.com"));

    let parsed = parse_goggle(&text);
    assert_eq!(parsed.name, "My PriEco Goggle");
    assert!(!parsed.public);
    assert_eq!(parsed.rules.boost[&domain_str_to_id("a.com")], 3.0);
    assert_eq!(parsed.rules.downrank[&domain_str_to_id("b.com")], 3.0);
    assert!(parsed.rules.discard.contains(&domain_str_to_id("c.com")));
}

#[test]
fn quick_tune_export_without_cookie_has_only_header() {
    let c = client(routes![export_quick_tune]);
    let r = c.get("/quick_tune/export").dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(
        r.into_string().unwrap(),
        "! name: My PriEco Goggle\n! description: Exported Goggle\n! public: false\n\n"
    );
}

/* ───────────────────────────── roadmap vote / load_goggle / submit_post ───────────────────────────── */

#[test]
fn submit_roadmap_vote_validation_and_missing_env() {
    let c = client(routes![submit_roadmap_vote]);

    // Missing Signal env vars -> 500
    let r = c
        .post("/roadmap/vote")
        .header(ContentType::JSON)
        .body(r#"{"feature":"Dark mode","is_like":true}"#)
        .dispatch();
    assert_eq!(r.status(), Status::InternalServerError);

    // Valid JSON missing required field -> 422
    let r = c
        .post("/roadmap/vote")
        .header(ContentType::JSON)
        .body(r#"{"feature":"Dark mode"}"#)
        .dispatch();
    assert_eq!(r.status(), Status::UnprocessableEntity);

    // Malformed JSON -> 400
    let r = c
        .post("/roadmap/vote")
        .header(ContentType::JSON)
        .body("{not valid json")
        .dispatch();
    assert_eq!(r.status(), Status::BadRequest);

    // Wrong Content-Type -> route format="json" does not match (404)
    let r = c
        .post("/roadmap/vote")
        .header(ContentType::Plain)
        .body(r#"{"feature":"Dark mode","is_like":true}"#)
        .dispatch();
    assert_eq!(r.status(), Status::NotFound);
}

#[test]
fn load_goggle_rejects_unsafe_urls_and_missing_param() {
    let c = client(routes![load_goggle]);

    for bad_url in [
        "http://127.0.0.1/a.goggle",
        "http://localhost/a.goggle",
        "http://10.0.0.1/a.goggle",
        "ftp://example.com/a.goggle",
        "not-a-url",
    ] {
        let r = c
            .get(format!(
                "/goggles/load?url={}",
                urlencoding::encode(bad_url)
            ))
            .cookie(Cookie::new("active_goggles", "42"))
            .dispatch();
        assert_eq!(r.status(), Status::SeeOther, "{}", bad_url);
        assert_eq!(location(&r), "/goggles", "{}", bad_url);
        assert!(
            cookie(&r, "active_goggles").is_none(),
            "active_goggles must not be altered for {}",
            bad_url
        );
    }

    // Missing required `url` parameter -> query validation fails with 422
    let r = c.get("/goggles/load").dispatch();
    assert_eq!(r.status(), Status::UnprocessableEntity);
}

#[test]
fn submit_post_missing_message_is_unprocessable() {
    let c = client(routes![submit_post]);
    let r = c
        .post("/submit")
        .header(ContentType::Form)
        .body("")
        .dispatch();
    assert_eq!(r.status(), Status::UnprocessableEntity);
}

/* ───────────────────────────── IndexNow ───────────────────────────── */

#[test]
fn indexnow_rejects_before_fetching_key() {
    let c = client(routes![indexnow_get, indexnow_post]);

    for (query, status) in [
        (
            "url=https://example.com/a&key=short",
            Status::UnprocessableEntity,
        ),
        (
            "url=https://example.com/a&key=abcdef12_!",
            Status::UnprocessableEntity,
        ),
        ("url=nope&key=abcdef12", Status::UnprocessableEntity),
        (
            "url=http://localhost/a&key=abcdef12",
            Status::UnprocessableEntity,
        ),
        (
            "url=http://127.0.0.1/a&key=abcdef12",
            Status::UnprocessableEntity,
        ),
        (
            "url=https://example.com/a&key=abcdef12&keyLocation=https://other.com/k.txt",
            Status::UnprocessableEntity,
        ),
        (
            "url=https://example.com/help/a&key=abcdef12&keyLocation=https://example.com/catalog/k.txt",
            Status::UnprocessableEntity,
        ),
    ] {
        let r = c.get(format!("/indexnow?{query}")).dispatch();
        assert_eq!(r.status(), status, "{query}");
    }

    for (list, status) in [
        ("[]", Status::BadRequest),
        (r#"["https://other.com/a"]"#, Status::UnprocessableEntity),
        (r#"["ftp://example.com/a"]"#, Status::UnprocessableEntity),
    ] {
        let r = c
            .post("/indexnow")
            .header(ContentType::JSON)
            .body(format!(
                r#"{{"host":"example.com","key":"abcdef12","urlList":{list}}}"#
            ))
            .dispatch();
        assert_eq!(r.status(), status, "{list}");
    }
}
