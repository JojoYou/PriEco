//! Tests for search_db::path_matches, query_intent, and end-to-end run_core_search.

use std::{fs, path::PathBuf, sync::Arc};

use prieco_core_base::{
    WebDocument, url_to_domain_id, url_to_id,
    work::{Work, WorkMeter},
};
use prieco_core_index::PriecoIndex;
use prieco_core_query::QueryIntent;
use prieco_core_search::{
    ranking::goggles::GoggleRules,
    search_db::{path_matches, query_intent, run_core_search},
};
use tantivy::{
    Executor, Index, ReloadPolicy,
    indexer::NoMergePolicy,
    query::QueryParser,
    schema::{
        FAST, INDEXED, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions,
    },
    tokenizer::TextAnalyzer,
};

use crate::support::{doc, init, unique};

struct TmpIndexDir(PathBuf);

impl TmpIndexDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "prieco_search_db_{}_{}",
            std::process::id(),
            unique(tag)
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    fn path_str(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TmpIndexDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn index_docs(index: &PriecoIndex, docs: &[WebDocument]) {
    let schema = index.tantivy.schema();
    let mut writer = index
        .tantivy
        .writer_with_num_threads(1, 15_000_000)
        .unwrap();

    for d in docs {
        let id = url_to_id(&d.url);
        let json = serde_json::to_vec(d).unwrap();
        let compressed = zstd::bulk::compress(&json, 3).unwrap();
        index.meta_ks.insert(id.to_be_bytes(), &compressed).unwrap();

        writer
            .add_document(tantivy::doc!(
                schema.get_field("doc_id").unwrap() => id,
                schema.get_field("domain_id").unwrap() => url_to_domain_id(&d.url),
                schema.get_field("title").unwrap() => d.title.as_str(),
                schema.get_field("description").unwrap() => d.description.as_str(),
                schema.get_field("content").unwrap() => d.content.as_str(),
                schema.get_field("keywords").unwrap() => d.keywords.as_str(),
                schema.get_field("lang").unwrap() => d.lang.as_str(),
                schema.get_field("loc").unwrap() => d.loc.as_str(),
                schema.get_field("date").unwrap() => d.date,
                schema.get_field("safe_s").unwrap() => d.safe_s,
                schema.get_field("intent").unwrap() => d.intent as u64
            ))
            .unwrap();
    }

    writer.commit().unwrap();
    index.reader.reload().unwrap();
}

fn make_doc(
    url: &str,
    title: &str,
    content: &str,
    lang: &str,
    loc: &str,
    date: i64,
) -> WebDocument {
    let mut d = doc(url);
    d.title = title.to_string();
    d.content = content.to_string();
    d.lang = lang.to_string();
    d.loc = loc.to_string();
    d.date = date;
    d.safe_s = false;
    d
}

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

/* ───────────────────────────── query_intent ───────────────────────────── */

#[test]
fn query_intent_classifies_queries_and_normalizes_operators() {
    init();
    assert_eq!(
        query_intent("how to build rust", "en", "us"),
        QueryIntent::Informational
    );
    assert_eq!(
        query_intent("buy mechanical keyboard", "en", "us"),
        QueryIntent::Transactional
    );
    assert_eq!(
        query_intent("best ergonomic chair", "en", "us"),
        QueryIntent::CommercialInvestigation
    );
    assert_eq!(
        query_intent("coffee near me", "en", "us"),
        QueryIntent::Local
    );
    assert_eq!(
        query_intent("github", "en", "us"),
        QueryIntent::Navigational
    );
    assert_eq!(
        query_intent("how to intitle:rust before:2026-01-01", "en", "us"),
        QueryIntent::Informational
    );
}

/* ───────────────────────────── run_core_search ───────────────────────────── */

#[tokio::test]
async fn run_core_search_dir_fts_and_work_meter_accounting() {
    init();
    let dir = TmpIndexDir::new("dir_fts");
    let index = Arc::new(PriecoIndex::open(&dir.path_str()));

    index_docs(
        &index,
        &[
            make_doc(
                "https://quasar.com/",
                "Quasar Home",
                "Welcome to quasar official site",
                "en",
                "us",
                260301,
            ),
            make_doc(
                "https://other.org/guide",
                "Rust Guide",
                "Learn quasar systems programming",
                "en",
                "us",
                260302,
            ),
        ],
    );

    let (dir_res, fts_res, ivf_res, dis_res) = run_core_search(
        "quasar",
        "en",
        "us",
        &QueryIntent::Navigational,
        vec![0.0; 384],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;

    // DIR finds https://quasar.com/ with fixed score 0.8
    assert_eq!(dir_res.len(), 1);
    assert_eq!(dir_res[0].url, "https://quasar.com/");
    assert!((dir_res[0].search_score - 0.8).abs() < 1e-6);

    // FTS finds both docs with normalized BM25 scores in (0, 1)
    assert_eq!(fts_res.len(), 2);
    for d in &fts_res {
        assert!(d.search_score > 0.0 && d.search_score < 1.0);
    }
    assert!(ivf_res.is_empty());
    assert!(dis_res.is_empty());

    // WorkMeter recorded DIR, FTS, IVF (attempted since no operator), Fetch, and MetaBytes
    let snap = index.meter.as_ref().unwrap().snapshot();
    assert!(snap[Work::DirNs as usize] > 0);
    assert!(snap[Work::FtsNs as usize] > 0);
    assert!(snap[Work::IvfNs as usize] > 0);
    assert!(snap[Work::FetchNs as usize] > 0);
    assert!(snap[Work::MetaBytes as usize] > 0);

    // Operator query skips IVF search so IvfNs stays unchanged
    let ivf_before = snap[Work::IvfNs as usize];
    let (dir_site, fts_site, _, _) = run_core_search(
        "site:quasar.com",
        "en",
        "us",
        &QueryIntent::Navigational,
        vec![0.0; 384],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;
    assert_eq!(dir_site.len(), 1);
    assert_eq!(dir_site[0].url, "https://quasar.com/");
    let _ = fts_site;
    let ivf_after = index.meter.as_ref().unwrap().snapshot()[Work::IvfNs as usize];
    assert_eq!(
        ivf_after, ivf_before,
        "operator query must skip IVF without recording IvfNs"
    );
}

#[tokio::test]
async fn run_core_search_operators_intitle_dates_pipe_and_site() {
    init();
    let dir = TmpIndexDir::new("operators");
    let index = Arc::new(PriecoIndex::open(&dir.path_str()));

    index_docs(
        &index,
        &[
            make_doc(
                "https://www.alpha.example/old",
                "Nebula Manual",
                "cobalt early release",
                "en",
                "us",
                250115,
            ),
            make_doc(
                "https://alpha.example/new",
                "Other Title",
                "nebula xenon late release",
                "en",
                "us",
                260820,
            ),
            make_doc(
                "https://beta.example/page",
                "Nebula Beta",
                "cobalt xenon beta",
                "en",
                "us",
                260821,
            ),
        ],
    );

    // intitle: matches title only
    let (_, fts, _, _) = run_core_search(
        "intitle:nebula",
        "en",
        "us",
        &QueryIntent::Unknown,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;
    let urls: Vec<&str> = fts.iter().map(|d| d.url.as_str()).collect();
    assert_eq!(urls.len(), 2);
    assert!(urls.contains(&"https://www.alpha.example/old"));
    assert!(urls.contains(&"https://beta.example/page"));

    // before: and after: date operators (QueryParser defaults to OR, so use + to require both clauses)
    let (_, before_res, _, _) = run_core_search(
        "+nebula +before:2026-01-01",
        "en",
        "us",
        &QueryIntent::Unknown,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;
    assert_eq!(before_res.len(), 1);
    assert_eq!(before_res[0].url, "https://www.alpha.example/old");

    let (_, after_res, _, _) = run_core_search(
        "+nebula +after:2026-01-01",
        "en",
        "us",
        &QueryIntent::Unknown,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;
    assert_eq!(after_res.len(), 2);
    assert!(after_res.iter().all(|d| d.date > 260101));

    // Malformed date (month 99) does not panic
    let (_, _, _, _) = run_core_search(
        "nebula before:2026-99-99",
        "en",
        "us",
        &QueryIntent::Unknown,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;

    // Pipe " | " translates to OR
    let (_, or_res, _, _) = run_core_search(
        "cobalt | xenon",
        "en",
        "us",
        &QueryIntent::Unknown,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;
    assert_eq!(or_res.len(), 3);

    // site: and domain: filter to matching domain (including www.)
    for op in [
        "nebula site:alpha.example",
        "nebula domain:https://www.alpha.example/",
    ] {
        let (_, site_res, _, _) = run_core_search(
            op,
            "en",
            "us",
            &QueryIntent::Unknown,
            vec![],
            false,
            vec![],
            index.clone(),
            index.meter.clone(),
        )
        .await;
        assert_eq!(site_res.len(), 2, "failed for {op}");
        assert!(site_res.iter().all(|d| d.url.contains("alpha.example")));
    }
}

#[tokio::test]
async fn run_core_search_local_intent_filters_loc_and_discard_goggle_restricts_domains() {
    init();
    let dir = TmpIndexDir::new("local_goggle");
    let index = Arc::new(PriecoIndex::open(&dir.path_str()));

    index_docs(
        &index,
        &[
            make_doc(
                "https://bakery-sk.example/",
                "Bakery",
                "sourdough bread",
                "sk",
                "sk",
                260101,
            ),
            make_doc(
                "https://bakery-de.example/",
                "Bakery",
                "sourdough bread",
                "de",
                "de",
                260101,
            ),
        ],
    );

    // Local intent + specific loc filters to that country
    let (_, local_sk, _, _) = run_core_search(
        "sourdough",
        "sk",
        "sk",
        &QueryIntent::Local,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;
    assert_eq!(local_sk.len(), 1);
    assert_eq!(local_sk[0].loc, "sk");

    // Local intent with loc = "all" returns both
    let (_, local_all, _, _) = run_core_search(
        "sourdough",
        "all",
        "all",
        &QueryIntent::Local,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;
    assert_eq!(local_all.len(), 2);

    // discard_by_default goggle restricts FTS results to boosted domains
    let mut rules = GoggleRules {
        discard_by_default: true,
        ..Default::default()
    };
    rules
        .boost
        .insert(url_to_domain_id("https://bakery-de.example/"), 2.0);
    let (_, goggle_res, _, _) = run_core_search(
        "sourdough",
        "all",
        "all",
        &QueryIntent::Unknown,
        vec![],
        false,
        vec![Arc::new(rules)],
        index.clone(),
        index.meter.clone(),
    )
    .await;
    assert_eq!(goggle_res.len(), 1);
    assert_eq!(goggle_res[0].url, "https://bakery-de.example/");
}

#[tokio::test]
async fn run_core_search_cjk_cutoff_skips_fts_at_15_chars() {
    init();
    let dir = TmpIndexDir::new("cjk_cutoff");
    let index = Arc::new(PriecoIndex::open(&dir.path_str()));

    index_docs(
        &index,
        &[make_doc(
            "https://ja.example/",
            "日本語検索エンジン",
            "高速な検索エンジンのテストページです",
            "ja",
            "jp",
            260101,
        )],
    );

    // Short Japanese query (< 15 chars) searches Tantivy
    let (_, short_res, _, _) = run_core_search(
        "検索エンジン",
        "ja",
        "jp",
        &QueryIntent::Unknown,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;
    assert_eq!(short_res.len(), 1);

    // 15+ char Japanese query hits the CJK cutoff and returns empty FTS
    let long_ja = "検索エンジンのテストページです"; // 15 chars
    assert!(long_ja.chars().count() >= 15);
    let (_, long_res, _, _) = run_core_search(
        long_ja,
        "ja",
        "jp",
        &QueryIntent::Unknown,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;
    assert!(long_res.is_empty());
}

#[tokio::test]
async fn run_core_search_skips_corrupt_zstd_and_invalid_json_meta() {
    init();
    let dir = TmpIndexDir::new("corrupt_meta");
    let index = Arc::new(PriecoIndex::open(&dir.path_str()));

    let good = make_doc(
        "https://good.example/",
        "Good",
        "zirconium mineral",
        "en",
        "us",
        260101,
    );
    let bad_zstd = make_doc(
        "https://badzstd.example/",
        "BadZstd",
        "zirconium mineral",
        "en",
        "us",
        260101,
    );
    let bad_json = make_doc(
        "https://badjson.example/",
        "BadJson",
        "zirconium mineral",
        "en",
        "us",
        260101,
    );
    index_docs(&index, &[good.clone(), bad_zstd.clone(), bad_json.clone()]);

    // Corrupt meta_ks entries for bad_zstd (invalid zstd) and bad_json (valid zstd of broken JSON)
    index
        .meta_ks
        .insert(url_to_id(&bad_zstd.url).to_be_bytes(), b"not zstd bytes")
        .unwrap();
    let broken_json_zst = zstd::bulk::compress(b"{broken json", 3).unwrap();
    index
        .meta_ks
        .insert(url_to_id(&bad_json.url).to_be_bytes(), &broken_json_zst)
        .unwrap();

    let (_, fts, _, _) = run_core_search(
        "zirconium",
        "en",
        "us",
        &QueryIntent::Unknown,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;

    assert_eq!(fts.len(), 1);
    assert_eq!(fts[0].url, "https://good.example/");
}

#[tokio::test]
async fn run_core_search_supports_non_fast_doc_id_fallback_schema() {
    init();
    let dir = TmpIndexDir::new("non_fast_doc_id");
    let tantivy_dir = dir.0.join("tantivy");
    let meta_dir = dir.0.join("meta");
    let vector_dir = dir.0.join("vectors");
    fs::create_dir_all(&tantivy_dir).unwrap();
    fs::create_dir_all(&vector_dir).unwrap();

    // Schema where doc_id is STORED | INDEXED (NOT FAST), exercising the doc-store fallback path
    let mut sb = Schema::builder();
    sb.add_u64_field("doc_id", STORED | INDEXED);
    sb.add_u64_field("domain_id", INDEXED | FAST);
    let text_opts = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer("multilingual")
            .set_index_option(IndexRecordOption::WithFreqsAndPositions),
    );
    let title_f = sb.add_text_field("title", text_opts.clone());
    let desc_f = sb.add_text_field("description", text_opts.clone());
    let content_f = sb.add_text_field("content", text_opts.clone());
    let kw_f = sb.add_text_field("keywords", text_opts);
    sb.add_text_field("lang", STRING | FAST);
    sb.add_text_field("loc", STRING | FAST);
    sb.add_i64_field("date", INDEXED | FAST);
    sb.add_bool_field("safe_s", INDEXED | FAST);
    sb.add_u64_field("intent", INDEXED | FAST);
    let schema = sb.build();

    let mut tantivy = Index::create_in_dir(&tantivy_dir, schema).unwrap();
    tantivy.set_executor(Executor::single_thread());
    tantivy.tokenizers().register(
        "multilingual",
        TextAnalyzer::from(prieco_core_index::Multilingual::new()),
    );
    let tantivy = Arc::new(tantivy);
    let reader = Arc::new(
        tantivy
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .unwrap(),
    );
    let query_parser = QueryParser::for_index(&tantivy, vec![title_f, desc_f, content_f, kw_f]);
    let meta_db = prieco_core_meta::load_meta_db(&meta_dir.to_string_lossy());
    let meta_ks = prieco_core_meta::load_meta_ks(&meta_db);

    let index = Arc::new(PriecoIndex {
        tantivy,
        reader,
        query_parser,
        meta_db,
        meta_ks,
        vector_path: vector_dir.to_string_lossy().into_owned(),
        meter: Some(Arc::new(WorkMeter::default())),
    });

    index_docs(
        &index,
        &[make_doc(
            "https://fallback.example/",
            "Fallback",
            "palladium element",
            "en",
            "us",
            260101,
        )],
    );

    let (_, fts, _, _) = run_core_search(
        "palladium",
        "en",
        "us",
        &QueryIntent::Unknown,
        vec![],
        false,
        vec![],
        index.clone(),
        index.meter.clone(),
    )
    .await;

    assert_eq!(fts.len(), 1);
    assert_eq!(fts[0].url, "https://fallback.example/");
}

/* ───────────────────────────── work on tantivy executor threads ───────────────────────────── */

async fn search_cpu_ns(index: &Arc<PriecoIndex>) -> u64 {
    let run = || {
        run_core_search(
            "\"alpha beta\" gamma",
            "en",
            "us",
            &QueryIntent::Unknown,
            vec![],
            false,
            vec![],
            index.clone(),
            index.meter.clone(),
        )
    };
    run().await;
    let cpu = || index.meter.as_ref().unwrap().snapshot()[Work::CpuNs as usize];
    let before = cpu();
    run().await;
    cpu() - before
}

#[tokio::test]
async fn tantivy_work_on_executor_threads_is_counted() {
    init();
    let dir = TmpIndexDir::new("executor_work");
    let single = Arc::new(PriecoIndex::open(&dir.path_str()));

    let schema = single.tantivy.schema();
    let doc_id = schema.get_field("doc_id").unwrap();
    let content = schema.get_field("content").unwrap();
    let mut writer = single
        .tantivy
        .writer_with_num_threads(1, 50_000_000)
        .unwrap();
    writer.set_merge_policy(Box::new(NoMergePolicy));
    for segment in 0..4u64 {
        for i in 0..10_000u64 {
            writer
                .add_document(tantivy::doc!(
                    doc_id => segment * 10_000 + i,
                    content => format!("alpha beta gamma {} alpha delta alpha beta", i % 97)
                ))
                .unwrap();
        }
        writer.commit().unwrap();
    }
    drop(writer);
    single.reader.reload().unwrap();

    let mut tantivy = Index::open_in_dir(dir.0.join("tantivy")).unwrap();
    tantivy.set_multithread_executor(4).unwrap();
    tantivy.tokenizers().register(
        "multilingual",
        TextAnalyzer::from(prieco_core_index::Multilingual::new()),
    );
    let tantivy = Arc::new(tantivy);
    let reader = Arc::new(
        tantivy
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .unwrap(),
    );
    let multi = Arc::new(PriecoIndex {
        tantivy,
        reader,
        query_parser: single.query_parser.clone(),
        meta_db: single.meta_db.clone(),
        meta_ks: single.meta_ks.clone(),
        vector_path: single.vector_path.clone(),
        meter: Some(Arc::new(WorkMeter::default())),
    });
    assert_eq!(multi.reader.searcher().segment_readers().len(), 4);

    let single_cpu = search_cpu_ns(&single).await;
    let multi_cpu = search_cpu_ns(&multi).await;

    assert!(
        single_cpu > 1_000_000,
        "search too cheap to compare: {} ns",
        single_cpu
    );
    assert!(
        multi_cpu * 2 > single_cpu,
        "executor threads not counted: {} ns with 4 threads, {} ns with 1",
        multi_cpu,
        single_cpu
    );
}
