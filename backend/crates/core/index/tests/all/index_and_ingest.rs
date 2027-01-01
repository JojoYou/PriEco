//! Tests for PriecoIndex, tantivy_schema, query_parser boosts, and ingest pipeline.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::Write,
    path::Path,
};

use parking_lot::Mutex;
use prieco_core_base::{
    ID_SIZE, RECORD_SIZE, VECTOR_DIM, WebDocument, url_to_domain_id, url_to_id,
};
use prieco_core_index::{PriecoIndex, ingest, tantivy_schema};
use prieco_core_meta::META_DICTIONARY;
use tantivy::{
    TantivyDocument,
    collector::TopDocs,
    schema::{FieldType, IndexRecordOption, Value},
};
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::common::TmpDir;

fn make_record(id: u64, fill: f32) -> Vec<u8> {
    let mut rec = Vec::with_capacity(RECORD_SIZE);
    rec.extend_from_slice(&id.to_le_bytes());
    let vec_data = vec![fill; VECTOR_DIM];
    rec.extend_from_slice(bytemuck::cast_slice(&vec_data));
    assert_eq!(rec.len(), RECORD_SIZE);
    rec
}

fn read_zst_bucket(path: &Path) -> Vec<(u64, f32)> {
    let compressed = fs::read(path).unwrap();
    let raw = zstd::stream::decode_all(compressed.as_slice()).unwrap();
    assert_eq!(raw.len() % RECORD_SIZE, 0);
    let mut out = Vec::with_capacity(raw.len() / RECORD_SIZE);
    for chunk in raw.as_chunks::<RECORD_SIZE>().0 {
        let id = u64::from_le_bytes(chunk[0..ID_SIZE].try_into().unwrap());
        let floats: &[f32] = bytemuck::cast_slice(&chunk[ID_SIZE..RECORD_SIZE]);
        out.push((id, floats[0]));
    }
    out
}

fn write_zip_entries(zip_path: &Path, entries: &[(&str, &str)]) {
    let file = File::create(zip_path).unwrap();
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(str::as_bytes(content)).unwrap();
    }
    zip.finish().unwrap();
}

fn zero_vector_str() -> String {
    vec!["0.0"; VECTOR_DIM].join(" ")
}

#[allow(clippy::too_many_arguments)]
fn make_ingest_line(
    url: &str,
    title: &str,
    description: &str,
    content: &str,
    keywords: &str,
    safe_s: &str,
    lang: &str,
    loc: &str,
    points: &str,
    load: &str,
    date: &str,
    intent: &str,
    is_mobile: &str,
    has_500_words: &str,
    vector: &str,
) -> String {
    format!(
        "{url}<-->{title}<-->{description}<-->{content}<-->fav.ico<-->img.png<-->{keywords}<-->{safe_s}<-->html_1<-->{lang}<-->{loc}<-->{points}<-->{load}<-->{date}<-->{intent}<-->{is_mobile}<-->{has_500_words}<-->{vector}"
    )
}

fn decompress_meta(bytes: &[u8]) -> Vec<u8> {
    match &*META_DICTIONARY {
        Some(dict) => {
            let mut dec = zstd::bulk::Decompressor::with_dictionary(dict).unwrap();
            dec.decompress(bytes, 1024 * 1024).unwrap()
        }
        None => zstd::stream::decode_all(bytes).unwrap(),
    }
}

/* ───────────────────────────── schema & PriecoIndex::open ───────────────────────────── */

#[test]
fn tantivy_schema_defines_all_13_fields_with_expected_flags() {
    let schema = tantivy_schema();
    assert_eq!(schema.fields().count(), 13);

    let check_u64 = |name: &str, stored: bool, indexed: bool, fast: bool| {
        let field = schema.get_field(name).unwrap();
        let entry = schema.get_field_entry(field);
        match entry.field_type() {
            FieldType::U64(opts) => {
                assert_eq!(opts.is_stored(), stored, "{name} stored");
                assert_eq!(opts.is_indexed(), indexed, "{name} indexed");
                assert_eq!(opts.is_fast(), fast, "{name} fast");
            }
            other => panic!("expected U64 for {name}, got {other:?}"),
        }
    };
    check_u64("doc_id", true, true, true);
    check_u64("domain_id", false, true, true);
    check_u64("intent", false, true, true);

    for name in ["title", "description", "content", "keywords"] {
        let field = schema.get_field(name).unwrap();
        let FieldType::Str(opts) = schema.get_field_entry(field).field_type() else {
            panic!("expected Str for {name}");
        };
        let idx = opts.get_indexing_options().expect("must be indexed");
        assert_eq!(idx.tokenizer(), "multilingual", "{name} tokenizer");
        assert_eq!(
            idx.index_option(),
            IndexRecordOption::WithFreqsAndPositions,
            "{name} index option"
        );
        assert!(!opts.is_fast(), "{name} should not be fast");
    }

    for name in ["title_stem", "content_stem"] {
        let field = schema.get_field(name).unwrap();
        let FieldType::Str(opts) = schema.get_field_entry(field).field_type() else {
            panic!("expected Str for {name}");
        };
        let idx = opts.get_indexing_options().expect("must be indexed");
        assert_eq!(idx.tokenizer(), "multilingual", "{name} tokenizer");
        assert_eq!(
            idx.index_option(),
            IndexRecordOption::WithFreqs,
            "{name} index option"
        );
        assert!(!opts.is_stored(), "{name} should not be stored");
        assert!(!opts.is_fast(), "{name} should not be fast");
    }

    for name in ["lang", "loc"] {
        let field = schema.get_field(name).unwrap();
        let FieldType::Str(opts) = schema.get_field_entry(field).field_type() else {
            panic!("expected Str for {name}");
        };
        assert!(opts.get_indexing_options().is_some(), "{name} indexed");
        assert!(opts.is_fast(), "{name} fast");
        assert_eq!(
            opts.get_indexing_options().unwrap().tokenizer(),
            "raw",
            "{name} STRING tokenizer"
        );
    }

    let FieldType::I64(date_opts) = schema
        .get_field_entry(schema.get_field("date").unwrap())
        .field_type()
    else {
        panic!("expected I64 for date");
    };
    assert!(date_opts.is_indexed() && date_opts.is_fast());

    let FieldType::Bool(safe_opts) = schema
        .get_field_entry(schema.get_field("safe_s").unwrap())
        .field_type()
    else {
        panic!("expected Bool for safe_s");
    };
    assert!(safe_opts.is_indexed() && safe_opts.is_fast());
}

#[test]
fn prieco_index_open_creates_dirs_registers_tokenizer_and_persists_across_reopen() {
    let tmp = TmpDir::new("index_open");
    let root = tmp.path().to_string_lossy().into_owned();
    let doc_id = url_to_id("https://persist.example/page");

    {
        let idx = PriecoIndex::open(&root);
        assert!(tmp.join("tantivy").is_dir());
        assert!(tmp.join("meta").is_dir());
        assert!(tmp.join("vectors").is_dir());
        assert!(idx.meter.is_some());
        assert!(idx.tantivy.tokenizers().get("multilingual").is_some());

        let schema = idx.tantivy.schema();
        let mut writer = idx.tantivy.writer_with_num_threads(1, 15_000_000).unwrap();
        writer
            .add_document(tantivy::doc!(
                schema.get_field("doc_id").unwrap() => doc_id,
                schema.get_field("domain_id").unwrap() => url_to_domain_id("https://persist.example/page"),
                schema.get_field("title").unwrap() => "Žltý Kôň",
                schema.get_field("description").unwrap() => "Desc",
                schema.get_field("content").unwrap() => "Body",
                schema.get_field("keywords").unwrap() => "kw",
                schema.get_field("lang").unwrap() => "sk",
                schema.get_field("loc").unwrap() => "sk",
                schema.get_field("date").unwrap() => 260101i64,
                schema.get_field("safe_s").unwrap() => false,
                schema.get_field("intent").unwrap() => 5u64
            ))
            .unwrap();
        writer.commit().unwrap();
        idx.meta_ks
            .insert(doc_id.to_be_bytes(), b"payload")
            .unwrap();
        idx.meta_db.persist(fjall::PersistMode::SyncAll).unwrap();
    }

    // Reopen and verify persistence in both Tantivy and meta_ks
    let reopened = PriecoIndex::open(&root);
    reopened.reader.reload().unwrap();
    let searcher = reopened.reader.searcher();
    let q = reopened.query_parser.parse_query("kôň").unwrap();
    let hits = searcher
        .search(&q, &TopDocs::with_limit(5).order_by_score())
        .unwrap();
    assert_eq!(hits.len(), 1);

    let stored_doc: TantivyDocument = searcher.doc(hits[0].1).unwrap();
    let doc_id_field = reopened.tantivy.schema().get_field("doc_id").unwrap();
    assert_eq!(
        stored_doc.get_first(doc_id_field).unwrap().as_u64(),
        Some(doc_id)
    );
    assert_eq!(
        reopened
            .meta_ks
            .get(doc_id.to_be_bytes())
            .unwrap()
            .as_deref(),
        Some(&b"payload"[..])
    );
}

#[test]
fn query_parser_boosts_keywords_above_title_above_content_above_description() {
    let tmp = TmpDir::new("query_boosts");
    let idx = PriecoIndex::open(&tmp.path().to_string_lossy());
    let schema = idx.tantivy.schema();
    let mut writer = idx.tantivy.writer_with_num_threads(1, 15_000_000).unwrap();

    let docs = [
        (1u64, "quasar", "", "", ""),
        (2u64, "", "", "", "quasar"),
        (3u64, "", "quasar", "", ""),
        (4u64, "", "", "quasar", ""),
    ];
    for (id, title, desc, content, kw) in docs {
        writer
            .add_document(tantivy::doc!(
                schema.get_field("doc_id").unwrap() => id,
                schema.get_field("domain_id").unwrap() => id,
                schema.get_field("title").unwrap() => title,
                schema.get_field("description").unwrap() => desc,
                schema.get_field("content").unwrap() => content,
                schema.get_field("keywords").unwrap() => kw,
                schema.get_field("lang").unwrap() => "en",
                schema.get_field("loc").unwrap() => "us",
                schema.get_field("date").unwrap() => 260101i64,
                schema.get_field("safe_s").unwrap() => false,
                schema.get_field("intent").unwrap() => 0u64
            ))
            .unwrap();
    }
    writer.commit().unwrap();
    idx.reader.reload().unwrap();

    let searcher = idx.reader.searcher();
    let q = idx.query_parser.parse_query("quasar").unwrap();
    let hits = searcher
        .search(&q, &TopDocs::with_limit(10).order_by_score())
        .unwrap();
    let doc_id_field = schema.get_field("doc_id").unwrap();

    let ranked: Vec<(u64, f32)> = hits
        .into_iter()
        .map(|(score, addr)| {
            let doc: TantivyDocument = searcher.doc(addr).unwrap();
            (
                doc.get_first(doc_id_field).unwrap().as_u64().unwrap(),
                score,
            )
        })
        .collect();

    let ids: Vec<u64> = ranked.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        ids,
        vec![2, 1, 4, 3],
        "expected keywords(2.0) > title(1.5) > content(1.0) > description(0.5), got {:?}",
        ranked
    );
    assert!(ranked[0].1 > ranked[1].1);
    assert!(ranked[1].1 > ranked[2].1);
    assert!(ranked[2].1 > ranked[3].1);
}

/* ───────────────────────────── ingest::merge_bucket ───────────────────────────── */

#[test]
fn merge_bucket_handles_missing_fresh_duplicates_existing_truncated_and_empty() {
    let tmp = TmpDir::new("merge_bucket");
    let vdir = tmp.path().to_string_lossy().into_owned();

    // 1. No staging file -> Ok, no .bin.zst created
    ingest::merge_bucket(7, &vdir).unwrap();
    assert!(!tmp.join("bucket_000007.bin.zst").exists());

    // 2. Fresh staging with duplicate id (last-wins) + truncated trailing bytes
    let staging_path = tmp.join("staging_000007.bin");
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&make_record(10, 1.0));
    bytes.extend_from_slice(&make_record(20, 2.0));
    bytes.extend_from_slice(&make_record(10, 9.5)); // duplicate id 10 -> last wins
    bytes.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF, 0x42]); // partial trailing record
    fs::write(&staging_path, &bytes).unwrap();

    ingest::merge_bucket(7, &vdir).unwrap();
    assert!(!staging_path.exists(), "staging file should be removed");
    let bucket_path = tmp.join("bucket_000007.bin.zst");
    assert!(bucket_path.exists());

    let mut records = read_zst_bucket(&bucket_path);
    records.sort_by_key(|(id, _)| *id);
    assert_eq!(records, vec![(10, 9.5), (20, 2.0)]);

    // 3. Merge onto existing .bin.zst: keep id 10, replace id 20, add id 30
    let mut next_staging = Vec::new();
    next_staging.extend_from_slice(&make_record(20, 22.0));
    next_staging.extend_from_slice(&make_record(30, 3.0));
    fs::write(&staging_path, &next_staging).unwrap();

    ingest::merge_bucket(7, &vdir).unwrap();
    assert!(!staging_path.exists());
    let mut merged = read_zst_bucket(&bucket_path);
    merged.sort_by_key(|(id, _)| *id);
    assert_eq!(merged, vec![(10, 9.5), (20, 22.0), (30, 3.0)]);

    // 4. 0-byte staging file on a new bucket
    let empty_staging = tmp.join("staging_000008.bin");
    fs::write(&empty_staging, []).unwrap();
    ingest::merge_bucket(8, &vdir).unwrap();
    assert!(!empty_staging.exists());
    assert!(read_zst_bucket(&tmp.join("bucket_000008.bin.zst")).is_empty());
}

/* ───────────────────────────── ingest::merge_tantivy ───────────────────────────── */

#[test]
fn merge_tantivy_merges_multiple_segments_into_one() {
    let tmp = TmpDir::new("merge_tantivy");
    let idx = PriecoIndex::open(&tmp.path().to_string_lossy());
    let schema = idx.tantivy.schema();
    let writer = Mutex::new(idx.tantivy.writer_with_num_threads(1, 15_000_000).unwrap());

    for i in 1u64..=3 {
        let mut w = writer.lock();
        w.add_document(tantivy::doc!(
            schema.get_field("doc_id").unwrap() => i,
            schema.get_field("domain_id").unwrap() => i,
            schema.get_field("title").unwrap() => format!("segment doc {i}"),
            schema.get_field("description").unwrap() => "desc",
            schema.get_field("content").unwrap() => "body",
            schema.get_field("keywords").unwrap() => "kw",
            schema.get_field("lang").unwrap() => "en",
            schema.get_field("loc").unwrap() => "us",
            schema.get_field("date").unwrap() => 260101i64,
            schema.get_field("safe_s").unwrap() => false,
            schema.get_field("intent").unwrap() => 0u64
        ))
        .unwrap();
        w.commit().unwrap();
    }

    assert!(
        idx.tantivy.searchable_segment_ids().unwrap().len() >= 2,
        "expected multiple segments before merge"
    );

    ingest::merge_tantivy(&idx, &writer);

    assert_eq!(idx.tantivy.searchable_segment_ids().unwrap().len(), 1);
    idx.reader.reload().unwrap();
    let searcher = idx.reader.searcher();
    let q = idx.query_parser.parse_query("segment").unwrap();
    assert_eq!(
        searcher
            .search(&q, &TopDocs::with_limit(10).order_by_score())
            .unwrap()
            .len(),
        3
    );
}

/* ───────────────────────────── ingest::run_in ───────────────────────────── */

#[test]
fn run_in_empty_dir_creates_dir_and_succeeds() {
    let tmp = TmpDir::new("run_in_empty");
    let idx = PriecoIndex::open(&tmp.join_str("idx"));
    let writer = Mutex::new(idx.tantivy.writer_with_num_threads(1, 15_000_000).unwrap());
    let import_dir = tmp.join_str("imports_new");

    ingest::run_in(&import_dir, &idx, &writer).unwrap();
    assert!(Path::new(&import_dir).is_dir());
}

#[test]
fn run_in_parses_18_fields_dedups_skips_invalid_deletes_zips_and_merges_staging() {
    let tmp = TmpDir::new("run_in_full");
    let idx = PriecoIndex::open(&tmp.join_str("idx"));
    let writer = Mutex::new(idx.tantivy.writer_with_num_threads(1, 15_000_000).unwrap());
    let import_dir = tmp.join("imports");
    fs::create_dir_all(&import_dir).unwrap();

    // Non-zip file must be ignored and left untouched
    let ignored_file = import_dir.join("notes.txt");
    fs::write(&ignored_file, "ignore me").unwrap();

    // Pre-existing staging bucket in vector_path should be merged by run_in
    let pre_staging = Path::new(&idx.vector_path).join("staging_000003.bin");
    fs::write(&pre_staging, make_record(555, 0.25)).unwrap();

    let zvec = zero_vector_str();
    let valid_1 = make_ingest_line(
        "https://alpha.example/\"quoted\"'",
        "Alpha \"Title\"'",
        "Alpha desc",
        "Unique aurora borealis content",
        "rust, search",
        "true",
        "en",
        "us",
        "[12.5, 2.0, 3.5, 0.75]",
        "0.42",
        "260501",
        "2",
        "1",
        "true",
        &zvec,
    );
    // Duplicate URL (after quote sanitization) -> must be skipped
    let dup_1 = make_ingest_line(
        "https://alpha.example/quoted",
        "SHOULD NOT OVERWRITE",
        "dup",
        "dup",
        "dup",
        "false",
        "de",
        "de",
        "[1.0, 1.0, 1.0, 1.0]",
        "9.9",
        "260999",
        "0",
        "0",
        "0",
        &zvec,
    );
    // Invalid lines: wrong field count, wrong vector length, wrong points length
    let bad_fields = "only<-->three<-->fields";
    let bad_vec = make_ingest_line(
        "https://badvec.example/",
        "BadVec",
        "d",
        "c",
        "k",
        "false",
        "en",
        "us",
        "[1.0, 2.0, 3.0, 4.0]",
        "0.1",
        "260101",
        "1",
        "0",
        "0",
        "0.0 0.0 0.0",
    );
    let bad_points = make_ingest_line(
        "https://badpts.example/",
        "BadPts",
        "d",
        "c",
        "k",
        "false",
        "en",
        "us",
        "[1.0, 2.0]",
        "0.1",
        "260101",
        "1",
        "0",
        "0",
        &zvec,
    );

    let txt_body = format!("{valid_1}\n{dup_1}\n{bad_fields}\n{bad_vec}\n{bad_points}\n");
    let zip_path = import_dir.join("batch_01.zip");
    write_zip_entries(
        &zip_path,
        &[
            ("readme.md", "not a txt file, must be ignored"),
            ("pages.txt", &txt_body),
        ],
    );

    ingest::run_in(&import_dir.to_string_lossy(), &idx, &writer).unwrap();

    // Processed zip deleted, non-zip untouched
    assert!(!zip_path.exists(), "processed zip must be removed");
    assert!(ignored_file.exists(), "non-zip file must not be removed");

    // Verify persisted zstd WebDocument in meta_ks
    let clean_url = "https://alpha.example/quoted";
    let id = url_to_id(clean_url);
    let stored = idx
        .meta_ks
        .get(id.to_be_bytes())
        .unwrap()
        .expect("valid document missing from meta_ks");
    let doc: WebDocument = serde_json::from_slice(&decompress_meta(&stored)).unwrap();
    assert_eq!(doc.url, clean_url);
    assert_eq!(doc.title, "Alpha Title");
    assert_eq!(doc.description, "Alpha desc");
    assert_eq!(doc.keywords, "rust, search");
    assert!(doc.safe_s);
    assert_eq!(doc.lang, "en");
    assert_eq!(doc.loc, "us");
    assert_eq!(doc.confidence, 12.5);
    assert_eq!(doc.effort, 2.0);
    assert_eq!(doc.qna, 3.5);
    assert_eq!(doc.sts, 0.75);
    assert!((doc.load - 0.42).abs() < 1e-9);
    assert_eq!(doc.date, 260501);
    assert_eq!(doc.intent, 2);
    assert!(doc.is_mobile);
    assert!(doc.has_500_words);

    // Invalid lines must not have been inserted
    assert!(
        idx.meta_ks
            .get(url_to_id("https://badvec.example/").to_be_bytes())
            .unwrap()
            .is_none()
    );
    assert!(
        idx.meta_ks
            .get(url_to_id("https://badpts.example/").to_be_bytes())
            .unwrap()
            .is_none()
    );

    // Searchable in Tantivy
    idx.reader.reload().unwrap();
    let searcher = idx.reader.searcher();
    let q = idx.query_parser.parse_query("borealis").unwrap();
    let hits = searcher
        .search(&q, &TopDocs::with_limit(5).order_by_score())
        .unwrap();
    assert_eq!(hits.len(), 1);
    let tdoc: TantivyDocument = searcher.doc(hits[0].1).unwrap();
    let doc_id_field = idx.tantivy.schema().get_field("doc_id").unwrap();
    assert_eq!(tdoc.get_first(doc_id_field).unwrap().as_u64(), Some(id));

    // Pre-existing staging bucket merged into bucket_000003.bin.zst
    assert!(!pre_staging.exists());
    let bucket_3 = Path::new(&idx.vector_path).join("bucket_000003.bin.zst");
    assert_eq!(read_zst_bucket(&bucket_3), vec![(555, 0.25)]);
}

#[test]
fn run_in_returns_error_on_corrupt_zip() {
    let tmp = TmpDir::new("run_in_corrupt");
    let idx = PriecoIndex::open(&tmp.join_str("idx"));
    let writer = Mutex::new(idx.tantivy.writer_with_num_threads(1, 15_000_000).unwrap());
    let import_dir = tmp.join("imports");
    fs::create_dir_all(&import_dir).unwrap();
    fs::write(import_dir.join("broken.zip"), b"not a zip archive").unwrap();

    assert!(ingest::run_in(&import_dir.to_string_lossy(), &idx, &writer).is_err());
}

/* ───────────────────────────── ingest::vector_process ───────────────────────────── */

#[test]
fn vector_process_empty_buffer_is_ok() {
    let tmp = TmpDir::new("vec_empty");
    let mut buf: HashMap<u64, Vec<f32>> = HashMap::new();
    ingest::vector_process(&mut buf, &tmp.path().to_string_lossy()).unwrap();
    assert!(buf.is_empty());
}

#[cfg(not(feature = "cuda"))]
#[test]
fn vector_process_without_cuda_errors_and_drains_buffer() {
    let tmp = TmpDir::new("vec_no_cuda");
    let mut buf: HashMap<u64, Vec<f32>> = HashMap::new();
    buf.insert(1, vec![0.5; VECTOR_DIM]);
    buf.insert(2, vec![0.25; VECTOR_DIM]);

    let err = ingest::vector_process(&mut buf, &tmp.path().to_string_lossy()).unwrap_err();
    assert!(err.to_string().contains("GPU assigned 0 buckets"));
    assert!(
        buf.is_empty(),
        "vector_process must drain chunk_buffer before assigning"
    );
}
