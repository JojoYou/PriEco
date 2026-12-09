//! Tests for search_db::path_matches and QUERY_CACHE.

use prieco_core_search::search_db::{QUERY_CACHE, path_matches};

use crate::support::doc;

/* ───────────────────────────── path_matches ───────────────────────────── */

#[test]
fn path_matches_contains_by_default() {
    assert!(path_matches("https://a.com/blog/post", "/blog/"));
    assert!(path_matches("https://a.com/blog/post", "a.com"));
    assert!(!path_matches("https://a.com/news", "/blog/"));
}

#[test]
fn path_matches_anchored_start() {
    assert!(path_matches("https://a.com/x", "^https://a.com"));
    assert!(!path_matches("http://a.com/x", "^https://a.com"));
    assert!(!path_matches(
        "https://b.com/https://a.com",
        "^https://a.com"
    ));
}

#[test]
fn path_matches_anchored_end() {
    assert!(path_matches("https://a.com/file.pdf", ".pdf$"));
    assert!(!path_matches("https://a.com/file.pdf?x=1", ".pdf$"));
}

#[test]
fn path_matches_exact() {
    assert!(path_matches("https://a.com/", "^https://a.com/$"));
    assert!(!path_matches("https://a.com/x", "^https://a.com/$"));
}

#[test]
fn path_matches_edge_patterns() {
    // empty pattern matches everything, "^" and "$" alone too
    assert!(path_matches("anything", ""));
    assert!(path_matches("anything", "^"));
    assert!(path_matches("anything", "$"));
    // "^$" only matches the empty url
    assert!(path_matches("", "^$"));
    assert!(!path_matches("x", "^$"));
    assert!(!path_matches("", "x"));
}

#[test]
fn path_matches_is_case_sensitive_and_literal() {
    assert!(!path_matches("https://a.com/Blog", "/blog"));
    // no regex semantics: "." is literal
    assert!(!path_matches("https://a.com/xpdf", ".pdf$"));
    assert!(path_matches("https://a.com/a*b", "a*b"));
}

#[test]
fn path_matches_unicode() {
    assert!(path_matches("https://a.com/žltý", "žltý"));
    assert!(path_matches("https://a.com/žltý", "žltý$"));
}

/* ───────────────────────────── QUERY_CACHE ───────────────────────────── */

#[test]
fn query_cache_is_shared_and_writable() {
    let key = format!("unit_test_query_{}_all_all", std::process::id());
    QUERY_CACHE
        .write()
        .insert(key.clone(), vec![doc("https://cached.example")]);
    assert_eq!(
        QUERY_CACHE.read().get(&key).unwrap()[0].url,
        "https://cached.example"
    );
    QUERY_CACHE.write().remove(&key);
    assert!(QUERY_CACHE.read().get(&key).is_none());
}
