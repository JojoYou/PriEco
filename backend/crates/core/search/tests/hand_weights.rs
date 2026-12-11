//! Dedicated binary testing hand::check_for_updated_weights() hot-reloading.
//!
//! Mutates process-wide ACTIVE_WEIGHTS and cwd, so it runs in its own binary.

use std::{
    fs,
    path::{Path, PathBuf},
};

use prieco_core_base::{WEIGHTS_JSON, WEIGHTS_READY, WebDocument};
use prieco_core_query::QueryIntent;
use prieco_core_search::ranking::hand::{self, RankingWeights};

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn baseline_https_doc() -> WebDocument {
    WebDocument {
        url: "https://a.xyz".to_string(),
        title: String::new(),
        description: String::new(),
        content: String::new(),
        favicon: String::new(),
        image: String::new(),
        keywords: String::new(),
        safe_s: false,
        lang: "xx".to_string(),
        loc: "xx".to_string(),
        html: String::new(),
        impressions: 0,
        clicks: 0,
        confidence: 0.0,
        effort: 0.0,
        qna: 0.0,
        sts: 0.0,
        load: 0.5,
        date: 0,
        intent: 5,
        is_mobile: false,
        has_500_words: false,
        search_score: 1.0,
        source: String::new(),
    }
}

fn score_https_doc() -> f32 {
    let mut docs = vec![baseline_https_doc()];
    hand::run(
        &mut docs,
        "zzz",
        "en",
        "zz",
        &QueryIntent::Unknown,
        &[],
        false,
    );
    docs[0].search_score
}

#[test]
fn updated_weights_swap_invalid_json_and_missing_file_lifecycle() {
    let root = std::env::temp_dir().join(format!("prieco_hand_weights_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    std::env::set_current_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());

    fs::create_dir_all(Path::new(WEIGHTS_JSON).parent().unwrap()).unwrap();

    // Baseline uses default https_boost (~1.352), clamped to 1.0 + QUALITY_BOUND (1.2).
    assert!((score_https_doc() - 1.2).abs() < 1e-5);

    // 1. Valid swap: write custom weights (https_boost = 1.11, within QUALITY_BOUND) + WEIGHTS_READY
    let mut custom = RankingWeights::default();
    custom.https_boost = 1.11;
    fs::write(WEIGHTS_JSON, serde_json::to_string(&custom).unwrap()).unwrap();
    fs::write(WEIGHTS_READY, "").unwrap();

    let s1 = score_https_doc();
    assert!(
        (s1 - 1.11).abs() < 1e-5,
        "expected swapped https_boost 1.11, got {s1}"
    );
    assert!(
        !Path::new(WEIGHTS_READY).exists(),
        "WEIGHTS_READY must be removed after reload"
    );

    // 2. Invalid JSON: keeps previous swapped weights (1.11) and still removes WEIGHTS_READY
    fs::write(WEIGHTS_JSON, "{ invalid json").unwrap();
    fs::write(WEIGHTS_READY, "").unwrap();

    let s2 = score_https_doc();
    assert!(
        (s2 - 1.11).abs() < 1e-5,
        "invalid JSON must keep previous weights 1.11, got {s2}"
    );
    assert!(
        !Path::new(WEIGHTS_READY).exists(),
        "WEIGHTS_READY must be removed even on invalid JSON"
    );

    // 3. Missing WEIGHTS_JSON: keeps previous weights (1.11) and removes WEIGHTS_READY
    fs::remove_file(WEIGHTS_JSON).unwrap();
    fs::write(WEIGHTS_READY, "").unwrap();

    let s3 = score_https_doc();
    assert!(
        (s3 - 1.11).abs() < 1e-5,
        "missing WEIGHTS_JSON must keep previous weights 1.11, got {s3}"
    );
    assert!(
        !Path::new(WEIGHTS_READY).exists(),
        "WEIGHTS_READY must be removed even when WEIGHTS_JSON is missing"
    );
}
