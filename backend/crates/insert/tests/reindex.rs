//! Integration tests for `prieco_insert::reindex::run`.
//!
//! Runs in a dedicated test binary and serialises calls to `reindex::run` because
//! `reindex::WRITER_HEAP` allocates 1 GB per active Tantivy writer.

use std::{
    fs,
    path::PathBuf,
    sync::{
        Mutex, Once,
        atomic::{AtomicU32, Ordering},
    },
};

use prieco_core_base::{WebDocument, url_to_domain_id};
use prieco_core_index::{Multilingual, stem_text};
use prieco_core_meta::{load_meta_db, load_meta_ks};
use prieco_insert::reindex;
use tantivy::{
    Index, TantivyDocument, Term,
    collector::DocSetCollector,
    query::{QueryParser, TermQuery},
    schema::{IndexRecordOption, Value},
    tokenizer::TextAnalyzer,
};

static INIT_ENV: Once = Once::new();
static SERIAL: Mutex<()> = Mutex::new(());
static COUNTER: AtomicU32 = AtomicU32::new(0);

fn init_env() {
    INIT_ENV.call_once(|| {
        let missing_dict = std::env::temp_dir().join(format!(
            "prieco_reindex_no_dict_{}.dict",
            std::process::id()
        ));
        // SAFETY: called once before META_DECODER / META_DICTIONARY are ever touched.
        unsafe {
            std::env::set_var("PRIECO_ZSTD_DICT", missing_dict);
        }
    });
}

struct TmpDir(PathBuf);

impl TmpDir {
    fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "prieco_reindex_test_{}_{}_{}",
            std::process::id(),
            tag,
            n
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        TmpDir(p)
    }

    fn join_str(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_doc(
    url: &str,
    title: &str,
    description: &str,
    content: &str,
    keywords: &str,
    lang: &str,
    loc: &str,
    date: i64,
    safe_s: bool,
    intent: u8,
) -> WebDocument {
    serde_json::from_value(serde_json::json!({
        "url": url,
        "title": title,
        "description": description,
        "content": content,
        "favicon": "",
        "image": "",
        "keywords": keywords,
        "safe_s": safe_s,
        "lang": lang,
        "loc": loc,
        "html": "",
        "impressions": 0,
        "clicks": 0,
        "confidence": 0.0,
        "effort": 0.0,
        "qna": 0.0,
        "sts": 0.0,
        "load": 0.1,
        "date": date,
        "intent": intent
    }))
    .unwrap()
}

fn compress_doc(doc: &WebDocument) -> Vec<u8> {
    let raw = serde_json::to_vec(doc).unwrap();
    zstd::encode_all(raw.as_slice(), 3).unwrap()
}

#[test]
fn non_empty_out_dir_returns_err() {
    init_env();
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TmpDir::new("non_empty");
    let db = load_meta_db(&tmp.join_str("meta"));
    let ks = load_meta_ks(&db);

    let out = tmp.0.join("out");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("existing.txt"), b"keep").unwrap();

    let res = reindex::run(&ks, out.to_str().unwrap(), || false);
    assert!(res.is_err());
    assert!(res.unwrap_err().to_string().contains("not empty"));
    assert_eq!(fs::read(out.join("existing.txt")).unwrap(), b"keep");
}

#[test]
fn missing_out_dir_created_and_empty_meta_produces_zero_docs() {
    init_env();
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TmpDir::new("empty_meta");
    let db = load_meta_db(&tmp.join_str("meta"));
    let ks = load_meta_ks(&db);

    let out = tmp.0.join("nested/new_index");
    assert!(!out.exists());

    reindex::run(&ks, out.to_str().unwrap(), || false).unwrap();
    assert!(out.exists());

    let index = Index::open_in_dir(&out).unwrap();
    let searcher = index.reader().unwrap().searcher();
    assert_eq!(searcher.num_docs(), 0);
}

#[test]
fn stop_callback_returning_true_aborts_with_stopped_error() {
    init_env();
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TmpDir::new("stopped");
    let db = load_meta_db(&tmp.join_str("meta"));
    let ks = load_meta_ks(&db);

    let doc = make_doc(
        "https://stop.example/a",
        "Stop Title",
        "Stop Desc",
        "Stop Content",
        "stop",
        "en",
        "us",
        261201,
        false,
        2,
    );
    ks.insert(1u64.to_be_bytes(), compress_doc(&doc)).unwrap();

    let out = tmp.join_str("out");
    let err = reindex::run(&ks, &out, || true).unwrap_err();
    assert_eq!(err.to_string(), "stopped");
}

#[test]
fn valid_documents_are_indexed_into_at_most_6_segments_with_all_13_fields() {
    init_env();
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TmpDir::new("valid_docs");
    let db = load_meta_db(&tmp.join_str("meta"));
    let ks = load_meta_ks(&db);

    let doc1 = make_doc(
        "https://alpha.example/article",
        "Quantum Mechanics",
        "Wavefunction introduction",
        "Superposition and entanglement explained",
        "physics, quanta",
        "en",
        "gb",
        261204,
        false,
        3,
    );
    let doc2 = make_doc(
        "https://beta.example/guide",
        "Rust Compilers",
        "Borrow checker notes",
        "Ownership lifetimes and memory safety",
        "rust, systems",
        "de",
        "de",
        261205,
        true,
        7,
    );

    ks.insert(10u64.to_be_bytes(), compress_doc(&doc1)).unwrap();
    ks.insert(20u64.to_be_bytes(), compress_doc(&doc2)).unwrap();

    let out = tmp.0.join("out");
    reindex::run(&ks, out.to_str().unwrap(), || false).unwrap();

    let index = Index::open_in_dir(&out).unwrap();
    index
        .tokenizers()
        .register("multilingual", TextAnalyzer::from(Multilingual::new()));

    let schema = index.schema();
    let doc_id_f = schema.get_field("doc_id").unwrap();
    let domain_id_f = schema.get_field("domain_id").unwrap();
    let title_f = schema.get_field("title").unwrap();
    let description_f = schema.get_field("description").unwrap();
    let content_f = schema.get_field("content").unwrap();
    let keywords_f = schema.get_field("keywords").unwrap();
    let lang_f = schema.get_field("lang").unwrap();
    let loc_f = schema.get_field("loc").unwrap();
    let date_f = schema.get_field("date").unwrap();
    let safe_s_f = schema.get_field("safe_s").unwrap();
    let intent_f = schema.get_field("intent").unwrap();

    let searcher = index.reader().unwrap().searcher();
    assert_eq!(searcher.num_docs(), 2);
    let segments = searcher.segment_readers().len();
    assert!((1..=6).contains(&segments), "{segments} segments");

    let find_doc_ids = |q: &dyn tantivy::query::Query| -> Vec<u64> {
        let hits = searcher.search(q, &DocSetCollector).unwrap();
        let mut ids: Vec<u64> = hits
            .into_iter()
            .map(|addr| {
                let d: TantivyDocument = searcher.doc(addr).unwrap();
                d.get_first(doc_id_f).unwrap().as_u64().unwrap()
            })
            .collect();
        ids.sort_unstable();
        ids
    };

    // 1. doc_id (indexed + stored + fast)
    let q_doc1 = TermQuery::new(Term::from_field_u64(doc_id_f, 10), IndexRecordOption::Basic);
    assert_eq!(find_doc_ids(&q_doc1), vec![10]);

    // 2. domain_id
    let q_dom1 = TermQuery::new(
        Term::from_field_u64(domain_id_f, url_to_domain_id(&doc1.url)),
        IndexRecordOption::Basic,
    );
    assert_eq!(find_doc_ids(&q_dom1), vec![10]);
    let q_dom2 = TermQuery::new(
        Term::from_field_u64(domain_id_f, url_to_domain_id(&doc2.url)),
        IndexRecordOption::Basic,
    );
    assert_eq!(find_doc_ids(&q_dom2), vec![20]);

    // 3-6. title, description, content, keywords (multilingual text fields)
    for (field, term, expected_id) in [
        (title_f, "quantum", 10u64),
        (description_f, "wavefunction", 10u64),
        (content_f, "entanglement", 10u64),
        (keywords_f, "quanta", 10u64),
        (title_f, "compilers", 20u64),
        (description_f, "borrow", 20u64),
        (content_f, "lifetimes", 20u64),
        (keywords_f, "systems", 20u64),
    ] {
        let qp = QueryParser::for_index(&index, vec![field]);
        let q = qp.parse_query(term).unwrap();
        assert_eq!(find_doc_ids(&*q), vec![expected_id], "term {}", term);
    }

    // 7. lang
    let q_lang = TermQuery::new(
        Term::from_field_text(lang_f, "de"),
        IndexRecordOption::Basic,
    );
    assert_eq!(find_doc_ids(&q_lang), vec![20]);

    // 8. loc
    let q_loc = TermQuery::new(Term::from_field_text(loc_f, "gb"), IndexRecordOption::Basic);
    assert_eq!(find_doc_ids(&q_loc), vec![10]);

    // 9. date
    let q_date = TermQuery::new(
        Term::from_field_i64(date_f, 261205),
        IndexRecordOption::Basic,
    );
    assert_eq!(find_doc_ids(&q_date), vec![20]);

    // 10. safe_s
    let q_safe_true = TermQuery::new(
        Term::from_field_bool(safe_s_f, true),
        IndexRecordOption::Basic,
    );
    assert_eq!(find_doc_ids(&q_safe_true), vec![20]);
    let q_safe_false = TermQuery::new(
        Term::from_field_bool(safe_s_f, false),
        IndexRecordOption::Basic,
    );
    assert_eq!(find_doc_ids(&q_safe_false), vec![10]);

    // 11. intent
    let q_intent = TermQuery::new(Term::from_field_u64(intent_f, 7), IndexRecordOption::Basic);
    assert_eq!(find_doc_ids(&q_intent), vec![20]);

    // 12-13. title_stem, content_stem
    for (name, word, lang, expected_id) in [
        ("title_stem", "Mechanics", "en", 10u64),
        ("content_stem", "lifetimes", "de", 20u64),
    ] {
        let qp = QueryParser::for_index(&index, vec![schema.get_field(name).unwrap()]);
        let q = qp.parse_query(&stem_text(word, lang)).unwrap();
        assert_eq!(find_doc_ids(&*q), vec![expected_id], "{name} {word}");
    }
}

#[test]
fn mixed_valid_and_corrupt_entries_index_valid_and_skip_corrupt() {
    init_env();
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TmpDir::new("mixed");
    let db = load_meta_db(&tmp.join_str("meta"));
    let ks = load_meta_ks(&db);

    let good = make_doc(
        "https://good.example/ok",
        "Healthy Document",
        "Valid desc",
        "Valid content",
        "ok",
        "en",
        "us",
        261201,
        false,
        1,
    );
    // Valid entry
    ks.insert(1u64.to_be_bytes(), compress_doc(&good)).unwrap();
    // Corrupt zstd bytes under valid 8-byte key
    ks.insert(2u64.to_be_bytes(), b"not valid zstd").unwrap();
    // Valid zstd wrapping invalid JSON
    let bad_json_zstd = zstd::encode_all(b"{broken json".as_slice(), 3).unwrap();
    ks.insert(3u64.to_be_bytes(), bad_json_zstd).unwrap();
    // Non-8-byte key
    ks.insert(b"short", compress_doc(&good)).unwrap();

    let out = tmp.0.join("out");
    reindex::run(&ks, out.to_str().unwrap(), || false).unwrap();

    let index = Index::open_in_dir(&out).unwrap();
    let searcher = index.reader().unwrap().searcher();
    assert_eq!(searcher.num_docs(), 1);
    assert_eq!(searcher.segment_readers().len(), 1);
}

#[test]
fn all_corrupt_entries_return_err() {
    init_env();
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TmpDir::new("all_corrupt");
    let db = load_meta_db(&tmp.join_str("meta"));
    let ks = load_meta_ks(&db);

    ks.insert(1u64.to_be_bytes(), b"garbage zstd 1").unwrap();
    ks.insert(2u64.to_be_bytes(), b"garbage zstd 2").unwrap();

    let out = tmp.join_str("out");
    let res = reindex::run(&ks, &out, || false);
    assert!(res.is_err());
    assert!(res.unwrap_err().to_string().contains("decoded"));
}
