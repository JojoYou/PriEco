//! Integration tests for `prieco_insert::update::UpdateEngine::run`.
//!
//! Runs in a dedicated test binary inside a private temp sandbox so global
//! `Lazy` storages (`PRIECO_META`, `PRIECO_BLOBS`, `TANTIVY_INDEX`, `TANTIVY_WRITER`)
//! and `runtime/config/index_updates.json` stay completely isolated.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicUsize, Ordering},
    },
};

use ahash::RandomState;
use prieco_core_base::{
    INDEX_UPDATES_FILE, SEARCHED_K1, SEARCHED_K2, WebDocument, url_to_domain_id,
};
use prieco_core_index::{TANTIVY_INDEX, TANTIVY_WRITER};
use prieco_core_meta::{PRIECO_BLOBS, PRIECO_META};
use prieco_insert::update::{Update, UpdateAction, UpdateEngine, UpdateState};
use tantivy::{
    TantivyDocument, Term,
    collector::DocSetCollector,
    query::{QueryParser, TermQuery},
    schema::{IndexRecordOption, Value},
};

static SANDBOX: Once = Once::new();
static SERIAL: Mutex<()> = Mutex::new(());

fn sandbox() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "prieco_update_engine_sandbox_{}",
        std::process::id()
    ));
    SANDBOX.call_once(|| {
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("idx/tantivy")).unwrap();
        fs::create_dir_all(root.join("idx/meta")).unwrap();
        fs::create_dir_all(root.join("idx/vectors")).unwrap();
        fs::create_dir_all(root.join("idx/blob")).unwrap();
        fs::create_dir_all(root.join("runtime/config")).unwrap();
        std::env::set_current_dir(&root).unwrap();

        // SAFETY: called once before any PriEco global Lazy is initialized.
        unsafe {
            std::env::set_var("PRIECO_IP", "127.0.0.1");
            std::env::set_var("PRIECO_PORT", "8080");
            std::env::set_var("PRIECO_TANTIVY", root.join("idx/tantivy"));
            std::env::set_var("PRIECO_META", root.join("idx/meta"));
            std::env::set_var("PRIECO_VECTOR", root.join("idx/vectors"));
            std::env::set_var("PRIECO_BLOB", root.join("idx/blob"));
            std::env::set_var("PRIECO_WORKERS", "1");
            std::env::set_var("PRIECO_ZSTD_DICT", root.join("idx/no_dictionary.dict"));
        }
    });
    root
}

fn reset_stores() {
    sandbox();
    let _ = fs::remove_file(INDEX_UPDATES_FILE);

    let meta_keys: Vec<Vec<u8>> = PRIECO_META
        .meta_ks
        .iter()
        .filter_map(|g| g.into_inner().ok().map(|(k, _)| k.to_vec()))
        .collect();
    for k in meta_keys {
        let _ = PRIECO_META.meta_ks.remove(k);
    }

    let blob_keys: Vec<Vec<u8>> = PRIECO_BLOBS
        .blobs_ks
        .iter()
        .filter_map(|g| g.into_inner().ok().map(|(k, _)| k.to_vec()))
        .collect();
    for k in blob_keys {
        let _ = PRIECO_BLOBS.blobs_ks.remove(k);
    }

    let mut writer = TANTIVY_WRITER.lock();
    writer.delete_all_documents().unwrap();
    writer.commit().unwrap();
}

fn make_doc(url: &str, title: &str) -> WebDocument {
    serde_json::from_value(serde_json::json!({
        "url": url,
        "title": title,
        "description": "desc",
        "content": "body content",
        "favicon": "",
        "image": "",
        "keywords": "kw",
        "safe_s": false,
        "lang": "en",
        "loc": "us",
        "html": "",
        "impressions": 0,
        "clicks": 0,
        "confidence": 0.0,
        "effort": 0.0,
        "qna": 0.0,
        "sts": 0.0,
        "load": 0.1,
        "date": 261201,
        "intent": 1
    }))
    .unwrap()
}

fn blob_key_for_url(url: &str) -> [u8; 8] {
    let hasher = RandomState::with_seeds(SEARCHED_K1, SEARCHED_K2, 0, 0);
    hasher.hash_one(url).to_le_bytes()
}

fn insert_page(id: u64, doc: &WebDocument, with_blob: bool) {
    let raw = serde_json::to_vec(doc).unwrap();
    let compressed = zstd::encode_all(raw.as_slice(), 3).unwrap();
    PRIECO_META
        .meta_ks
        .insert(id.to_be_bytes(), compressed)
        .unwrap();

    if with_blob {
        PRIECO_BLOBS
            .blobs_ks
            .insert(blob_key_for_url(&doc.url), b"blob-payload")
            .unwrap();
    }

    let schema = TANTIVY_INDEX.schema();
    let writer = TANTIVY_WRITER.lock();
    writer
        .add_document(tantivy::doc!(
            schema.get_field("doc_id").unwrap() => id,
            schema.get_field("domain_id").unwrap() => url_to_domain_id(&doc.url),
            schema.get_field("title").unwrap() => doc.title.clone(),
            schema.get_field("description").unwrap() => doc.description.clone(),
            schema.get_field("content").unwrap() => doc.content.clone(),
            schema.get_field("keywords").unwrap() => doc.keywords.clone(),
            schema.get_field("lang").unwrap() => doc.lang.clone(),
            schema.get_field("loc").unwrap() => doc.loc.clone(),
            schema.get_field("date").unwrap() => doc.date,
            schema.get_field("safe_s").unwrap() => doc.safe_s,
            schema.get_field("intent").unwrap() => doc.intent as u64
        ))
        .unwrap();
}

fn commit_tantivy() {
    TANTIVY_WRITER.lock().commit().unwrap();
}

fn read_meta_doc(id: u64) -> Option<WebDocument> {
    let bytes = PRIECO_META.meta_ks.get(id.to_be_bytes()).unwrap()?;
    let raw = zstd::decode_all(bytes.as_ref()).unwrap();
    Some(serde_json::from_slice(&raw).unwrap())
}

fn tantivy_doc_ids_for_title(term: &str) -> Vec<u64> {
    let schema = TANTIVY_INDEX.schema();
    let title_f = schema.get_field("title").unwrap();
    let doc_id_f = schema.get_field("doc_id").unwrap();
    let searcher = TANTIVY_INDEX.reader().unwrap().searcher();
    let qp = QueryParser::for_index(&TANTIVY_INDEX, vec![title_f]);
    let q = qp.parse_query(term).unwrap();
    let mut ids: Vec<u64> = searcher
        .search(&*q, &DocSetCollector)
        .unwrap()
        .into_iter()
        .map(|addr| {
            let d: TantivyDocument = searcher.doc(addr).unwrap();
            d.get_first(doc_id_f).unwrap().as_u64().unwrap()
        })
        .collect();
    ids.sort_unstable();
    ids
}

fn tantivy_has_doc_id(id: u64) -> bool {
    let schema = TANTIVY_INDEX.schema();
    let doc_id_f = schema.get_field("doc_id").unwrap();
    let searcher = TANTIVY_INDEX.reader().unwrap().searcher();
    let q = TermQuery::new(Term::from_field_u64(doc_id_f, id), IndexRecordOption::Basic);
    !searcher.search(&q, &DocSetCollector).unwrap().is_empty()
}

struct FnUpdate<F: Fn(&mut WebDocument) -> UpdateAction + Send + Sync> {
    id: &'static str,
    f: F,
}

impl<F: Fn(&mut WebDocument) -> UpdateAction + Send + Sync> Update for FnUpdate<F> {
    fn id(&self) -> &'static str {
        self.id
    }
    fn apply(&self, doc: &mut WebDocument) -> UpdateAction {
        (self.f)(doc)
    }
}

#[test]
fn first_run_sets_absolute_ceilings_and_persists_state_file() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    reset_stores();

    insert_page(0, &make_doc("https://a.example/0", "Alpha"), false);
    insert_page(7, &make_doc("https://a.example/7", "Beta"), false);
    commit_tantivy();

    let mut engine = UpdateEngine::new();
    engine.add(Box::new(FnUpdate {
        id: "ceiling_u1",
        f: |_| UpdateAction::Unchanged,
    }));
    engine.run();

    assert!(Path::new(INDEX_UPDATES_FILE).exists());
    let state = UpdateState::load(Path::new(INDEX_UPDATES_FILE));
    assert_eq!(state.absolute_ceilings.get("ceiling_u1"), Some(&7));
    assert!(state.finished("ceiling_u1"));
}

#[test]
fn modified_deleted_and_unchanged_actions_update_meta_blobs_and_tantivy() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    reset_stores();

    let d_keep = make_doc("https://keep.example/0", "OriginalKeep");
    let d_mod = make_doc("https://mod.example/1", "BeforeTitle");
    let d_del = make_doc("https://del.example/2", "DoomedTitle");

    insert_page(0, &d_keep, true);
    insert_page(1, &d_mod, true);
    insert_page(2, &d_del, true);
    commit_tantivy();

    let seen_by_second = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_clone = seen_by_second.clone();

    let mut engine = UpdateEngine::new();
    engine.add(Box::new(FnUpdate {
        id: "primary_rule",
        f: |doc| {
            if doc.url.contains("mod.example") {
                doc.title = "AfterTitle".to_string();
                UpdateAction::Modified
            } else if doc.url.contains("del.example") {
                UpdateAction::Deleted
            } else {
                UpdateAction::Unchanged
            }
        },
    }));
    // Second rule must NOT run on tombstoned (Deleted) doc.
    engine.add(Box::new(FnUpdate {
        id: "secondary_rule",
        f: move |doc| {
            seen_clone.lock().unwrap().push(doc.url.clone());
            UpdateAction::Unchanged
        },
    }));

    engine.run();
    commit_tantivy();

    // Unchanged doc 0: untouched in meta, blobs, tantivy
    assert_eq!(read_meta_doc(0).unwrap().title, "OriginalKeep");
    assert!(
        PRIECO_BLOBS
            .blobs_ks
            .get(blob_key_for_url(&d_keep.url))
            .unwrap()
            .is_some()
    );
    assert_eq!(tantivy_doc_ids_for_title("originalkeep"), vec![0]);

    // Modified doc 1: updated in meta & tantivy, blob kept
    assert_eq!(read_meta_doc(1).unwrap().title, "AfterTitle");
    assert!(
        PRIECO_BLOBS
            .blobs_ks
            .get(blob_key_for_url(&d_mod.url))
            .unwrap()
            .is_some()
    );
    assert!(tantivy_doc_ids_for_title("beforetitle").is_empty());
    assert_eq!(tantivy_doc_ids_for_title("aftertitle"), vec![1]);

    // Deleted doc 2: removed from meta, blobs, and tantivy
    assert!(read_meta_doc(2).is_none());
    assert!(
        PRIECO_BLOBS
            .blobs_ks
            .get(blob_key_for_url(&d_del.url))
            .unwrap()
            .is_none()
    );
    assert!(!tantivy_has_doc_id(2));
    assert!(tantivy_doc_ids_for_title("doomedtitle").is_empty());

    // Tombstone prevented secondary_rule from seeing doc 2
    let seen = seen_by_second.lock().unwrap();
    assert_eq!(
        *seen,
        vec![d_keep.url.clone(), d_mod.url.clone()],
        "secondary rule should skip tombstoned doc"
    );
}

#[test]
fn multi_update_orchestration_resume_and_finished_second_run_noop() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    reset_stores();

    for id in 0..=4u64 {
        insert_page(
            id,
            &make_doc(&format!("https://r.example/{}", id), "StartTitle"),
            false,
        );
    }
    commit_tantivy();

    // Pre-populate state: u1 already processed 0..=2 with ceiling 4.
    let mut pre = UpdateState::default();
    pre.absolute_ceilings.insert("multi_u1".into(), 4);
    pre.add("multi_u1", 0, 2);
    pre.save(Path::new(INDEX_UPDATES_FILE));

    let u1_calls = Arc::new(AtomicUsize::new(0));
    let u2_calls = Arc::new(AtomicUsize::new(0));
    let u1_c = u1_calls.clone();
    let u2_c = u2_calls.clone();

    let mut engine = UpdateEngine::new();
    engine.add(Box::new(FnUpdate {
        id: "multi_u1",
        f: move |doc| {
            u1_c.fetch_add(1, Ordering::SeqCst);
            doc.keywords = "from_u1".to_string();
            UpdateAction::Modified
        },
    }));
    engine.add(Box::new(FnUpdate {
        id: "multi_u2",
        f: move |doc| {
            u2_c.fetch_add(1, Ordering::SeqCst);
            doc.description = "from_u2".to_string();
            UpdateAction::Modified
        },
    }));

    // Driving update is multi_u1 (unprocessed_id = 3 > multi_u2's 0), so first run scans 3..=4.
    engine.run();
    assert_eq!(u1_calls.load(Ordering::SeqCst), 2);
    assert_eq!(u2_calls.load(Ordering::SeqCst), 2);
    assert_eq!(read_meta_doc(3).unwrap().keywords, "from_u1");
    assert_eq!(read_meta_doc(3).unwrap().description, "from_u2");
    assert_eq!(read_meta_doc(4).unwrap().keywords, "from_u1");
    assert_eq!(read_meta_doc(4).unwrap().description, "from_u2");
    // Doc 0 was skipped during multi_u1's resumed scan
    assert_eq!(read_meta_doc(0).unwrap().keywords, "kw");

    let state = UpdateState::load(Path::new(INDEX_UPDATES_FILE));
    assert!(state.finished("multi_u1"));
    assert!(!state.finished("multi_u2"));

    // Next run drives multi_u2 over its remaining unprocessed range 0..=2 (skipping 3..=4).
    engine.run();
    assert_eq!(
        u1_calls.load(Ordering::SeqCst),
        2,
        "finished u1 must not run again"
    );
    assert_eq!(u2_calls.load(Ordering::SeqCst), 5);
    assert_eq!(read_meta_doc(0).unwrap().description, "from_u2");
    assert_eq!(read_meta_doc(0).unwrap().keywords, "kw");

    let state_done = UpdateState::load(Path::new(INDEX_UPDATES_FILE));
    assert!(state_done.finished("multi_u1"));
    assert!(state_done.finished("multi_u2"));

    // Third run: all updates finished -> complete no-op.
    engine.run();
    assert_eq!(u1_calls.load(Ordering::SeqCst), 2);
    assert_eq!(u2_calls.load(Ordering::SeqCst), 5);
}

#[test]
fn corrupt_meta_records_are_skipped_without_panic() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    reset_stores();

    insert_page(0, &make_doc("https://ok.example/0", "GoodZero"), false);
    // Bad zstd
    PRIECO_META
        .meta_ks
        .insert(1u64.to_be_bytes(), b"not-zstd-bytes")
        .unwrap();
    // Valid zstd with corrupt JSON
    let bad_json = zstd::encode_all(b"{invalid".as_slice(), 3).unwrap();
    PRIECO_META
        .meta_ks
        .insert(2u64.to_be_bytes(), bad_json)
        .unwrap();
    insert_page(3, &make_doc("https://ok.example/3", "GoodThree"), false);
    commit_tantivy();

    let count = Arc::new(AtomicUsize::new(0));
    let count_bg = count.clone();

    let mut engine = UpdateEngine::new();
    engine.add(Box::new(FnUpdate {
        id: "corrupt_skip_u1",
        f: move |doc| {
            count_bg.fetch_add(1, Ordering::SeqCst);
            doc.title.push_str("Updated");
            UpdateAction::Modified
        },
    }));

    engine.run();
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert_eq!(read_meta_doc(0).unwrap().title, "GoodZeroUpdated");
    assert_eq!(read_meta_doc(3).unwrap().title, "GoodThreeUpdated");
    let state = UpdateState::load(Path::new(INDEX_UPDATES_FILE));
    assert!(state.finished("corrupt_skip_u1"));
}

#[test]
fn over_1000_docs_triggers_mid_scan_batch_flush_and_remainder_flush() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    reset_stores();

    let total = 1_005u64;
    for id in 0..total {
        let doc = make_doc(&format!("https://batch.example/{}", id), "BatchBefore");
        let raw = serde_json::to_vec(&doc).unwrap();
        let compressed = zstd::encode_all(raw.as_slice(), 1).unwrap();
        PRIECO_META
            .meta_ks
            .insert(id.to_be_bytes(), compressed)
            .unwrap();
    }

    let seen = Arc::new(AtomicUsize::new(0));
    let seen_bg = seen.clone();

    let mut engine = UpdateEngine::new();
    engine.add(Box::new(FnUpdate {
        id: "batch_1005_u1",
        f: move |doc| {
            let n = seen_bg.fetch_add(1, Ordering::SeqCst);
            // Modify first doc (in first 1000-doc flush) and last doc (in 5-doc remainder flush)
            if n == 0 || n == 1004 {
                doc.title = format!("Flushed{}", n);
                UpdateAction::Modified
            } else {
                UpdateAction::Unchanged
            }
        },
    }));

    engine.run();
    commit_tantivy();

    assert_eq!(seen.load(Ordering::SeqCst), total as usize);
    assert_eq!(read_meta_doc(0).unwrap().title, "Flushed0");
    assert_eq!(read_meta_doc(1004).unwrap().title, "Flushed1004");
    assert_eq!(tantivy_doc_ids_for_title("flushed0"), vec![0]);
    assert_eq!(tantivy_doc_ids_for_title("flushed1004"), vec![1004]);

    let state = UpdateState::load(Path::new(INDEX_UPDATES_FILE));
    assert_eq!(state.absolute_ceilings.get("batch_1005_u1"), Some(&1004));
    assert!(state.finished("batch_1005_u1"));
}

#[test]
fn sparse_ids_not_starting_at_zero_finish_in_one_run_and_never_rescan() {
    // Real ids are url hashes: first id > 0 and gaps between every id, also across batch boundaries
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    reset_stores();

    let ids: Vec<u64> = (0..1_005u64).map(|i| 5 + i * 7).collect();
    for &id in &ids {
        let doc = make_doc(&format!("https://sparse.example/{}", id), "Sparse");
        let raw = serde_json::to_vec(&doc).unwrap();
        let compressed = zstd::encode_all(raw.as_slice(), 1).unwrap();
        PRIECO_META
            .meta_ks
            .insert(id.to_be_bytes(), compressed)
            .unwrap();
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_bg = calls.clone();
    let mut engine = UpdateEngine::new();
    engine.add(Box::new(FnUpdate {
        id: "sparse_u1",
        f: move |_| {
            calls_bg.fetch_add(1, Ordering::SeqCst);
            UpdateAction::Unchanged
        },
    }));

    engine.run();
    assert_eq!(calls.load(Ordering::SeqCst), ids.len());

    let state = UpdateState::load(Path::new(INDEX_UPDATES_FILE));
    let ceiling = *ids.last().unwrap();
    assert_eq!(state.absolute_ceilings.get("sparse_u1"), Some(&ceiling));
    assert!(state.finished("sparse_u1"));
    let ranges = &state.finished_ranges["sparse_u1"];
    assert_eq!(ranges.len(), 1, "batches must merge into one range");
    assert_eq!((ranges[0].start, ranges[0].end), (0, ceiling));

    engine.run();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        ids.len(),
        "finished update must not rescan"
    );
}

#[test]
fn resume_with_sparse_ids_and_pages_deleted_at_the_end_still_finishes() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    reset_stores();

    for id in [10u64, 20, 30] {
        insert_page(
            id,
            &make_doc(&format!("https://end.example/{}", id), "End"),
            false,
        );
    }
    commit_tantivy();

    // Ceiling 50 was max id when the update started, pages 40 and 50 were removed since
    let mut pre = UpdateState::default();
    pre.absolute_ceilings.insert("end_u1".into(), 50);
    pre.add("end_u1", 0, 15);
    pre.save(Path::new(INDEX_UPDATES_FILE));

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_bg = calls.clone();
    let mut engine = UpdateEngine::new();
    engine.add(Box::new(FnUpdate {
        id: "end_u1",
        f: move |_| {
            calls_bg.fetch_add(1, Ordering::SeqCst);
            UpdateAction::Unchanged
        },
    }));

    engine.run();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(UpdateState::load(Path::new(INDEX_UPDATES_FILE)).finished("end_u1"));
}
