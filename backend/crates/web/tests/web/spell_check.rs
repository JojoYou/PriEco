//! Tests for src/functions/additional/spell_check.rs

use crate::support::init;
use crate::web::functions::additional::spell_check::spell_check_query;

fn check(q: &str) -> Option<String> {
    init();
    spell_check_query(q)
}

#[test]
fn correct_queries_return_none() {
    for q in [
        "hello world",
        "receive",
        "the government",
        "search engine privacy",
    ] {
        assert_eq!(check(q), None, "{}", q);
    }
}

#[test]
fn empty_and_whitespace_return_none() {
    assert_eq!(check(""), None);
    assert_eq!(check("    "), None);
    assert_eq!(check("\t\n"), None);
}

#[test]
fn single_typo_is_corrected() {
    assert_eq!(check("recieve").as_deref(), Some("receive"));
    assert_eq!(check("definately").as_deref(), Some("definitely"));
    assert_eq!(check("acommodate").as_deref(), Some("accommodate"));
    assert_eq!(check("seperate").as_deref(), Some("separate"));
    assert_eq!(check("goverment").as_deref(), Some("government"));
}

#[test]
fn short_typo_is_corrected_with_distance_one() {
    assert_eq!(check("wrld").as_deref(), Some("world"));
}

#[test]
fn several_typos_are_all_corrected() {
    assert_eq!(
        check("recieve definately").as_deref(),
        Some("receive definitely")
    );
}

#[test]
fn correct_words_are_kept_next_to_corrected_ones() {
    assert_eq!(
        check("please recieve this").as_deref(),
        Some("please receive this")
    );
}

#[test]
fn whitespace_is_normalised_in_corrections() {
    assert_eq!(
        check("  recieve    definately ").as_deref(),
        Some("receive definitely")
    );
}

#[test]
fn unknown_gibberish_is_left_alone() {
    assert_eq!(check("zzqqxxyyww"), None);
}

#[test]
fn protected_entities_are_not_corrected() {
    // "helo" is in the entity name list, so it is protected from correction
    assert_eq!(check("helo"), None);
}

#[test]
fn short_word_distance_two_is_not_corrected() {
    // Words up to 4 chars only allow edit distance 1 (e.g. "wrlx" is distance 2 from "world")
    assert_eq!(check("qzxw"), None);
    assert_eq!(check("wrlx"), None);
}

#[test]
fn mixed_case_exact_match_returns_none() {
    for q in ["Hello WORLD", "ReCeIvE", "Government", "Search ENGINE"] {
        assert_eq!(check(q), None, "{}", q);
    }
}

#[test]
fn unicode_and_symbols_do_not_panic() {
    // Non-ASCII scripts and multi-char symbols should be left untouched (no English match)
    for q in ["Žltý kôň", "日本語", "🐴🐴", "İstanbul"] {
        assert_eq!(check(q), None, "unexpected correction for {:?}", q);
    }
    // Single-char or symbol tokens still never panic and always return valid UTF-8
    for q in ["c++ vs c#", "a\u{0}b", "ß"] {
        if let Some(suggested) = check(q) {
            assert!(!suggested.is_empty(), "{:?}", q);
            assert_ne!(suggested.to_lowercase(), q.to_lowercase(), "{:?}", q);
        }
    }
}

#[test]
fn very_long_query_does_not_panic() {
    let q = "recieve ".repeat(200);
    let out = check(&q).unwrap();
    assert_eq!(out.split(' ').count(), 200);
    assert!(out.split(' ').all(|w| w == "receive"));
}

#[test]
fn classic_teh_typo_becomes_the() {
    assert_eq!(check("teh").as_deref(), Some("the"));
}
