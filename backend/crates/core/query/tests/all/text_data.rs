//! Tests for embedded text data and text processing globals:
//! tokenizer, synonyms, intent matchers, entity pipeline, domains, spell checker, model files.

use std::{net::IpAddr, sync::Arc};

use prieco_core_query::{
    BGE_TOKENIZER, EntityType, GEOIP_READER, LOCAL_NO_EXPAND, MATCHERS, QU_PIPELINE, QueryIntent,
    SPELL_CHECKER, TOP_DOMAINS, VECTOR_EMBEDDING_TOKENIZER, get_store,
};
use symspell::Verbosity;

/* ───────────────────────────── Synonyms ───────────────────────────── */

const SYNONYM_LANGS: &[&str] = &[
    "ar", "bg", "ca", "da", "en", "et", "fi", "he", "hr", "hu", "is", "lt", "lv", "nb", "nn", "no",
    "ro", "sk", "sl", "sr", "sv",
];

#[test]
fn synonym_store_loads_for_every_embedded_language() {
    for lang in SYNONYM_LANGS {
        assert!(
            get_store(lang).is_some(),
            "synonyms for {} failed to decode",
            lang
        );
    }
}

#[test]
fn synonym_store_none_for_unknown_language() {
    for lang in ["", "xx", "EN", "english", "zh"] {
        assert!(get_store(lang).is_none(), "{:?}", lang);
    }
}

#[test]
fn synonym_store_missing_for_languages_without_data() {
    // These languages are supported by PriEco but have no synonym files embedded
    for lang in ["de", "fr", "es", "it", "pt", "pl", "nl", "ru", "cs", "tr"] {
        assert!(get_store(lang).is_none(), "{}", lang);
    }
}

#[test]
fn synonym_store_is_cached() {
    let a = get_store("en").unwrap();
    let b = get_store("en").unwrap();
    assert!(Arc::ptr_eq(&a, &b));
}

#[test]
fn synonym_store_cache_is_safe_across_threads() {
    let handles: Vec<_> = (0..8)
        .map(|i| {
            std::thread::spawn(move || get_store(SYNONYM_LANGS[i % SYNONYM_LANGS.len()]).is_some())
        })
        .collect();
    for h in handles {
        assert!(h.join().unwrap());
    }
}

/// Many threads racing on the very first load must all end up sharing one store,
/// not each keep their own copy (the old read -> load -> write overwrote entries).
#[test]
fn synonym_store_is_shared_when_loaded_concurrently() {
    for lang in SYNONYM_LANGS {
        let barrier = Arc::new(std::sync::Barrier::new(16));
        let handles: Vec<_> = (0..16)
            .map(|_| {
                let barrier = barrier.clone();
                let lang = lang.to_string();
                std::thread::spawn(move || {
                    barrier.wait();
                    get_store(&lang).unwrap()
                })
            })
            .collect();
        let stores: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let first = get_store(lang).unwrap();
        for s in &stores {
            assert!(Arc::ptr_eq(&first, s), "{}", lang);
        }
    }
}

#[test]
fn synonym_store_missing_language_stays_missing() {
    for _ in 0..3 {
        assert!(get_store("zz").is_none());
        assert!(get_store("").is_none());
    }
}

#[test]
fn synonym_store_language_code_is_exact() {
    // "EN" or "en " are not "en"; they must not panic and must not alias another store
    for lang in ["EN", "en ", " en", "en-US"] {
        if let Some(s) = get_store(lang) {
            assert!(!Arc::ptr_eq(&s, &get_store("en").unwrap()), "{:?}", lang);
        }
    }
}

#[test]
fn synonym_lookup_unknown_term_is_none() {
    let store = get_store("en").unwrap();
    assert!(store.lookup("zzqqxxnotaword").is_none());
    assert!(store.lookup("").is_none());
}

#[test]
fn synonym_lookup_common_english_words_have_synonyms() {
    let store = get_store("en").unwrap();
    let found = [
        "car", "big", "happy", "house", "fast", "good", "small", "buy",
    ]
    .iter()
    .filter(|w| store.lookup(w).is_some_and(|s| !s.is_empty()))
    .count();
    assert!(found > 0, "no synonyms for any common English word");
}

#[test]
fn synonym_lookup_never_returns_empty_strings() {
    let store = get_store("en").unwrap();
    for w in [
        "car", "big", "happy", "house", "fast", "good", "small", "buy", "run", "go",
    ] {
        if let Some(syns) = store.lookup(w) {
            for s in syns {
                assert!(!s.is_empty(), "empty synonym for {}", w);
            }
        }
    }
}

#[test]
fn synonym_lookup_non_english_stores_return_valid_synonyms() {
    let cases: &[(&str, &[&str])] = &[
        (
            "sk",
            &[
                "brucho",
                "dokonalý",
                "riadenie",
                "správa",
                "úplný",
                "modul",
                "pohltiť",
            ],
        ),
        (
            "sv",
            &[
                "hus",
                "bil",
                "stor",
                "bra",
                "oberoende",
                "straff",
                "dammsugare",
            ],
        ),
        (
            "hu",
            &["ház", "autó", "nagy", "jó", "szabad", "út", "város"],
        ),
    ];
    for (lang, words) in cases {
        let store = get_store(lang).unwrap();
        let mut found = 0;
        for w in *words {
            if let Some(syns) = store.lookup(w) {
                assert!(!syns.is_empty(), "{lang}:{w} returned empty slice");
                for s in syns {
                    assert!(!s.is_empty(), "{lang}:{w} had empty synonym");
                }
                found += 1;
            }
        }
        assert!(
            found > 0,
            "expected at least one synonym match in {lang} store"
        );
    }
}

#[test]
fn local_no_expand_contains_location_words() {
    for w in ["near", "nearby", "closest", "me", "here", "city"] {
        assert!(LOCAL_NO_EXPAND.contains(w), "{}", w);
    }
    assert!(LOCAL_NO_EXPAND.contains("خريطة"));
    assert!(!LOCAL_NO_EXPAND.contains("pizza"));
    assert!(!LOCAL_NO_EXPAND.contains("NEAR"), "set is lowercase only");
}

/* ───────────────────────────── Intent matchers ───────────────────────────── */

const INTENT_LANGS: &[&str] = &[
    "ar", "bg", "ca", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "he", "hr", "hu", "id",
    "is", "it", "ja", "ko", "lt", "lv", "nl", "no", "pl", "pt", "ro", "ru", "sk", "sl", "sr", "sv",
    "tr",
];

#[test]
fn matchers_exist_for_every_language_in_intent_json() {
    for lang in INTENT_LANGS {
        assert!(MATCHERS.contains_key(*lang), "{}", lang);
    }
    assert_eq!(MATCHERS.len(), INTENT_LANGS.len());
}

#[test]
fn matchers_intent_map_matches_pattern_count() {
    for (lang, m) in MATCHERS.iter() {
        assert_eq!(m.intent_map.len(), m.automaton.patterns_len(), "{}", lang);
        assert!(m.automaton.patterns_len() > 0, "{}", lang);
    }
}

fn en_intent(q: &str) -> Option<QueryIntent> {
    let m = MATCHERS.get("en").unwrap();
    m.automaton
        .find(q)
        .map(|mat| m.intent_map[mat.pattern().as_usize()])
}

#[test]
fn matchers_english_keywords_map_to_their_intent() {
    assert_eq!(
        en_intent("how to cook rice"),
        Some(QueryIntent::Informational)
    );
    assert_eq!(en_intent("buy shoes"), Some(QueryIntent::Transactional));
    assert_eq!(
        en_intent("cheap flights"),
        Some(QueryIntent::CommercialInvestigation)
    );
    assert_eq!(en_intent("pizza near me"), Some(QueryIntent::Local));
    assert_eq!(en_intent("gmail login"), Some(QueryIntent::Navigational));
}

#[test]
fn matchers_are_ascii_case_insensitive() {
    assert_eq!(en_intent("HOW TO COOK"), Some(QueryIntent::Informational));
    assert_eq!(en_intent("Buy Now"), Some(QueryIntent::Transactional));
}

#[test]
fn matchers_no_keyword_no_match() {
    assert_eq!(en_intent("zzqqxx"), None);
    assert_eq!(en_intent(""), None);
}

/* ───────────────────────────── Entity pipeline ───────────────────────────── */

#[test]
fn entity_pipeline_metadata_matches_patterns() {
    assert_eq!(
        QU_PIPELINE.metadata_map.len(),
        QU_PIPELINE.automaton.patterns_len()
    );
    assert!(QU_PIPELINE.metadata_map.len() > 100_000);
}

#[test]
fn entity_pipeline_no_pattern_shorter_than_two_bytes() {
    for (_, text) in QU_PIPELINE.metadata_map.iter() {
        assert!(text.trim().len() >= 2, "pattern {:?} too short", text);
    }
}

#[test]
fn entity_tags_empty_query() {
    assert!(QU_PIPELINE.get_tags("").is_empty());
    assert!(QU_PIPELINE.get_tags("     ").is_empty());
}

#[test]
fn entity_tags_detect_business() {
    let tags = QU_PIPELINE.get_tags("abn amro bank n.v. login");
    let biz = tags
        .iter()
        .find(|t| t.entity_type == EntityType::Business)
        .expect("business not detected");
    assert_eq!(biz.matched_text, "abn amro bank n.v.");
    assert_eq!(biz.range, 0..18);
}

#[test]
fn entity_tags_are_case_insensitive() {
    let tags = QU_PIPELINE.get_tags("ABN AMRO BANK N.V.");
    assert!(tags.iter().any(|t| t.entity_type == EntityType::Business));
}

#[test]
fn entity_tags_detect_multi_word_place_longest_match() {
    let tags = QU_PIPELINE.get_tags("hotels trnava pri laborci");
    let place = tags
        .iter()
        .find(|t| t.entity_type == EntityType::Place)
        .expect("place not detected");
    assert_eq!(place.matched_text, "trnava pri laborci");
    assert_eq!(place.range, 7..25);
}

#[test]
fn entity_tags_respect_word_boundaries() {
    // Leading and trailing alphanumeric characters prevent partial-word matches
    let leading = QU_PIPELINE.get_tags("xabn amro bank n.v.");
    assert!(
        !leading
            .iter()
            .any(|t| t.matched_text == "abn amro bank n.v.")
    );

    let trailing = QU_PIPELINE.get_tags("abn amro bank n.v.x");
    assert!(
        !trailing
            .iter()
            .any(|t| t.matched_text == "abn amro bank n.v.")
    );

    let trailing_place = QU_PIPELINE.get_tags("trnava pri laborcix");
    assert!(
        !trailing_place
            .iter()
            .any(|t| t.matched_text == "trnava pri laborci")
    );
}

#[test]
fn entity_tags_match_across_punctuation_person_and_multi_entity() {
    // Punctuation counts as a word boundary
    let punct = QU_PIPELINE.get_tags("(trnava pri laborci),");
    assert!(
        punct
            .iter()
            .any(|t| t.entity_type == EntityType::Place && t.matched_text == "trnava pri laborci")
    );

    // PersonName detection
    let person = QU_PIPELINE.get_tags("biography of curie");
    assert!(
        person
            .iter()
            .any(|t| t.entity_type == EntityType::PersonName && t.matched_text == "curie")
    );

    // Multi-entity query containing PersonName + Place + Business
    let multi = QU_PIPELINE.get_tags("curie in trnava pri laborci at abn amro bank n.v.");
    assert!(
        multi
            .iter()
            .any(|t| t.entity_type == EntityType::PersonName && t.matched_text == "curie")
    );
    assert!(
        multi
            .iter()
            .any(|t| t.entity_type == EntityType::Place && t.matched_text == "trnava pri laborci")
    );
    assert!(
        multi.iter().any(
            |t| t.entity_type == EntityType::Business && t.matched_text == "abn amro bank n.v."
        )
    );
}

#[test]
fn entity_tag_ranges_are_valid_and_match_query_text() {
    for q in [
        "hotels trnava pri laborci",
        "abn amro bank n.v. login",
        "einstein relativity paris london",
        "Žltý kôň paris",
    ] {
        let lower = q.to_lowercase();
        for t in QU_PIPELINE.get_tags(q) {
            assert!(t.range.end <= lower.len());
            assert!(lower.is_char_boundary(t.range.start));
            assert!(lower.is_char_boundary(t.range.end));
            assert!(lower[t.range.clone()].eq_ignore_ascii_case(&t.matched_text));
        }
    }
}

#[test]
fn entity_tags_are_non_overlapping_and_ordered() {
    let tags = QU_PIPELINE.get_tags("einstein paris london shakespeare abn amro bank n.v.");
    for w in tags.windows(2) {
        assert!(w[0].range.end <= w[1].range.start);
    }
}

/// Keys are stored lowercase so the lowercase text found by the automaton can be
/// looked up directly (see scan_entities).
#[test]
fn entity_places_registry_keys_are_lowercase() {
    let coords = QU_PIPELINE
        .archived_places
        .places
        .get("trnava pri laborci")
        .expect("place missing in registry");
    assert!(!coords.is_empty());
    assert!(
        coords
            .iter()
            .any(|c| c.country.as_str().eq_ignore_ascii_case("sk"))
    );
}

#[test]
fn entity_places_registry_has_no_uppercase_keys() {
    let upper: Vec<&str> = QU_PIPELINE
        .archived_places
        .places
        .keys()
        .map(|k| k.as_str())
        .filter(|k| *k != k.to_lowercase())
        .take(5)
        .collect();
    assert!(upper.is_empty(), "uppercase keys: {:?}", upper);
}

/// BUG (data): the NAME list contains plain English words ("the", "how", "to",
/// "show", "car", "cat", "red", "tomorrow"...). Every query containing them is tagged
/// as a person, which flips intents and blocks spell checking.
#[test]
fn common_words_are_not_person_names() {
    for w in [
        "the", "how", "to", "show", "car", "cat", "red", "tomorrow", "bake",
    ] {
        let tags = QU_PIPELINE.get_tags(w);
        assert!(
            !tags.iter().any(|t| t.entity_type == EntityType::PersonName),
            "{:?} tagged as a person name",
            w
        );
    }
}

/// BUG (data): big cities are also in the NAME list; with LeftmostLongest and equal
/// length the NAME pattern (added first) wins, so "paris"/"london" are never Places.
#[test]
fn big_cities_are_tagged_as_places() {
    for city in ["paris", "london", "berlin"] {
        let tags = QU_PIPELINE.get_tags(city);
        assert!(
            tags.iter().any(|t| t.entity_type == EntityType::Place),
            "{} not tagged as a place: {:?}",
            city,
            tags.iter().map(|t| t.entity_type).collect::<Vec<_>>()
        );
    }
}

/* ───────────────────────────── Top domains ───────────────────────────── */

#[test]
fn top_domains_loaded() {
    assert!(TOP_DOMAINS.len() > 500_000, "{}", TOP_DOMAINS.len());
    assert!(TOP_DOMAINS.contains("google.com"));
    assert!(TOP_DOMAINS.contains("microsoft.com"));
}

#[test]
fn top_domains_have_no_empty_or_padded_entries() {
    assert!(!TOP_DOMAINS.contains(""));
    for d in TOP_DOMAINS.iter().take(10_000) {
        assert_eq!(d.trim(), *d, "{:?}", d);
        assert!(!d.contains('/'), "{:?}", d);
    }
}

/* ───────────────────────────── Spell checker ───────────────────────────── */

#[test]
fn spell_checker_knows_correct_words() {
    let s = SPELL_CHECKER.lookup("hello", Verbosity::Top, 0);
    assert_eq!(s.first().map(|s| s.term.as_str()), Some("hello"));
}

#[test]
fn spell_checker_corrects_common_typos() {
    for (typo, fix) in [
        ("recieve", "receive"),
        ("definately", "definitely"),
        ("goverment", "government"),
        ("beleive", "believe"),
    ] {
        let s = SPELL_CHECKER.lookup(typo, Verbosity::Top, 2);
        assert_eq!(s.first().map(|s| s.term.as_str()), Some(fix), "{}", typo);
    }
}

#[test]
fn spell_checker_unknown_word_with_zero_distance_has_no_suggestion() {
    assert!(
        SPELL_CHECKER
            .lookup("zzqqxxyy", Verbosity::Top, 0)
            .is_empty()
    );
}

#[test]
fn spell_checker_lookup_compound_corrects_bigrams_and_splits_joined_words() {
    let split = SPELL_CHECKER.lookup_compound("whereis thelove", 2);
    assert_eq!(
        split.first().map(|s| s.term.as_str()),
        Some("where is the love")
    );

    let multi = SPELL_CHECKER.lookup_compound("recieve definately goverment", 2);
    assert_eq!(
        multi.first().map(|s| s.term.as_str()),
        Some("receive definitely government")
    );
}

/* ───────────────────────────── GeoIP reader ───────────────────────────── */

#[test]
fn geoip_reader_handles_loopback_ipv6_and_non_us_addresses() {
    for loopback in ["127.0.0.1", "::1"] {
        let ip: IpAddr = loopback.parse().unwrap();
        let res = GEOIP_READER
            .lookup(ip)
            .ok()
            .and_then(|r| r.decode::<maxminddb::geoip2::Country>().ok())
            .flatten();
        assert!(
            res.is_none(),
            "loopback {loopback} should not resolve to a country"
        );
    }

    // Google Public DNS IPv6 -> US
    let ipv6: IpAddr = "2001:4860:4860::8888".parse().unwrap();
    let v6_country: maxminddb::geoip2::Country = GEOIP_READER
        .lookup(ipv6)
        .unwrap()
        .decode()
        .unwrap()
        .expect("IPv6 Google DNS should resolve");
    assert_eq!(v6_country.country.iso_code, Some("US"));

    // RIPE NCC (Netherlands) -> non-US country
    let eu_ip: IpAddr = "193.0.6.139".parse().unwrap();
    let eu_country: maxminddb::geoip2::Country = GEOIP_READER
        .lookup(eu_ip)
        .unwrap()
        .decode()
        .unwrap()
        .expect("RIPE IP should resolve");
    assert_eq!(eu_country.country.iso_code, Some("NL"));
}

/* ───────────────────────────── Embedded model files ───────────────────────────── */

#[test]
fn embedding_tokenizer_json_parses_and_encodes() {
    let tok = tokenizers::Tokenizer::from_bytes(VECTOR_EMBEDDING_TOKENIZER).unwrap();
    let enc = tok.encode("hello world", true).unwrap();
    assert!(!enc.get_ids().is_empty());
    assert_eq!(enc.get_ids().len(), enc.get_attention_mask().len());
}

#[test]
fn reranker_tokenizer_json_parses_and_encodes_pairs() {
    let tok = tokenizers::Tokenizer::from_bytes(BGE_TOKENIZER).unwrap();
    let enc = tok.encode(("query", "passage text"), true).unwrap();
    assert!(enc.get_ids().len() > 3);
}

#[test]
fn qu_pipeline_keeps_two_letter_keywords() {
    let has = |etype: EntityType, value: &str| {
        QU_PIPELINE
            .metadata_map
            .iter()
            .any(|(t, v)| *t == etype && v == value)
    };
    assert!(has(EntityType::PersonName, "aa"));
    assert!(has(EntityType::PersonName, "ab"));
}
