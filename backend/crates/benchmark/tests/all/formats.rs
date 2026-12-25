//! Integration tests for BEIR (`setup`, `corpus`) and MS MARCO (`corpus`) parsers.

use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

use flate2::{Compression, write::GzEncoder};
use prieco_benchmark::{
    dataset::{Dataset, Doc},
    quality::{beir, msmarco},
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TmpDir {
    root: PathBuf,
    sub: PathBuf,
}

impl TmpDir {
    fn new(tag: &str, leaf: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "prieco_bench_fmt_{}_{}_{}",
            std::process::id(),
            tag,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let sub = root.join(leaf);
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(sub.join("dataset")).unwrap();
        Self { root, sub }
    }

    fn beir_dataset(&self) -> Dataset {
        let leaked_dir: &'static str =
            Box::leak(self.sub.to_string_lossy().into_owned().into_boxed_str());
        Dataset {
            name: "beir_mini",
            dir: leaked_dir,
            lang: "en",
            files: &[],
            sets: &[],
            setup: beir::SCIFACT.setup,
            corpus: beir::SCIFACT.corpus,
        }
    }

    fn msmarco_dataset(&self) -> Dataset {
        let leaked_dir: &'static str =
            Box::leak(self.sub.to_string_lossy().into_owned().into_boxed_str());
        Dataset {
            name: "msmarco_mini",
            dir: leaked_dir,
            lang: "en",
            files: &[],
            sets: &[],
            setup: msmarco::MSMARCO.setup,
            corpus: msmarco::MSMARCO.corpus,
        }
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn write_zip(path: &std::path::Path, entries: &[(&str, &[u8])]) {
    let file = File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

fn write_gz(path: &std::path::Path, bytes: &[u8]) {
    let file = File::create(path).unwrap();
    let mut enc = GzEncoder::new(file, Compression::default());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap();
}

/* ───────────────────────────── beir::setup ───────────────────────────── */

#[test]
fn beir_setup_extracts_zip_converts_qrels_and_queries_and_is_idempotent() {
    let tmp = TmpDir::new("beir_setup", "minibeir");
    let ds = tmp.beir_dataset();

    let zip_path = ds.path("minibeir.zip");
    write_zip(
        &zip_path,
        &[
            (
                "minibeir/corpus.jsonl",
                b"{\"_id\":\"d1\",\"title\":\"T1\",\"text\":\"Body 1\"}\n",
            ),
            (
                "minibeir/qrels/test.tsv",
                b"query-id\tcorpus-id\tscore\n\
                  q1\td1\t2\n\
                  42\td2\t 1 \r\n\
                  incomplete_row\n",
            ),
            (
                "minibeir/queries.jsonl",
                b"{\"_id\":\"q1\",\"text\":\"hello\\tworld\\nnext\\rline\"}\n\
                  {\"_id\":42,\"text\":\"numeric id query\"}\n\
                  {\"_id\":null,\"text\":\"skipped null id\"}\n\
                  {\"_id\":\"q3\"}\n",
            ),
        ],
    );

    (ds.setup)(&ds).unwrap();

    let qrels = fs::read_to_string(ds.path("qrels.trec")).unwrap();
    assert_eq!(qrels, "q1 0 d1 2\n42 0 d2 1\n");

    let queries = fs::read_to_string(ds.path("queries.tsv")).unwrap();
    assert_eq!(queries, "q1\thello world next line\n42\tnumeric id query\n");

    // No temp files left behind
    assert!(!ds.path("qrels.trec.tmp").exists());
    assert!(!ds.path("queries.tsv.tmp").exists());

    // Idempotency: remove zip and modify outputs slightly; second setup returns Ok without re-running
    fs::remove_file(&zip_path).unwrap();
    fs::write(ds.path("queries.tsv"), "cached\tvalue\n").unwrap();
    (ds.setup)(&ds).unwrap();
    assert_eq!(
        fs::read_to_string(ds.path("queries.tsv")).unwrap(),
        "cached\tvalue\n"
    );
}

#[test]
fn beir_setup_reruns_when_only_queries_file_exists() {
    let tmp = TmpDir::new("beir_partial", "partialds");
    let ds = tmp.beir_dataset();
    let source = ds.path("partialds");
    fs::create_dir_all(source.join("qrels")).unwrap();
    fs::write(source.join("corpus.jsonl"), "").unwrap();
    fs::write(
        source.join("qrels").join("test.tsv"),
        "query-id\tcorpus-id\tscore\nq1\td1\t1\n",
    )
    .unwrap();
    fs::write(
        source.join("queries.jsonl"),
        "{\"_id\":\"q1\",\"text\":\"fresh query\"}\n",
    )
    .unwrap();
    fs::write(ds.path("queries.tsv"), "stale\tquery\n").unwrap();

    (ds.setup)(&ds).unwrap();

    assert_eq!(
        fs::read_to_string(ds.path("qrels.trec")).unwrap(),
        "q1 0 d1 1\n"
    );
    assert_eq!(
        fs::read_to_string(ds.path("queries.tsv")).unwrap(),
        "q1\tfresh query\n"
    );
}

#[test]
fn beir_setup_errors_on_missing_or_corrupt_zip() {
    let tmp_missing = TmpDir::new("beir_missing", "missingds");
    let ds_missing = tmp_missing.beir_dataset();
    assert!((ds_missing.setup)(&ds_missing).is_err());

    let tmp_corrupt = TmpDir::new("beir_corrupt", "corruptds");
    let ds_corrupt = tmp_corrupt.beir_dataset();
    fs::write(ds_corrupt.path("corruptds.zip"), b"not a zip archive").unwrap();
    assert!((ds_corrupt.setup)(&ds_corrupt).is_err());
}

/* ───────────────────────────── beir::corpus ───────────────────────────── */

#[test]
fn beir_corpus_handles_ids_defaults_url_format_errors_and_malformed_json() {
    let tmp = TmpDir::new("beir_corpus", "scitest");
    let ds = tmp.beir_dataset();
    let src = ds.path("scitest");
    fs::create_dir_all(&src).unwrap();

    fs::write(
        src.join("corpus.jsonl"),
        "{\"_id\":\"str1\",\"title\":\"Title One\",\"text\":\"Body One\"}\n\
         {\"_id\":101,\"text\":\"No title defaults empty\"}\n\
         {\"_id\":null,\"title\":\"Skipped Null\",\"text\":\"x\"}\n\
         {\"title\":\"Skipped Missing Id\"}\n\
         {\"_id\":202}\n",
    )
    .unwrap();

    let mut docs: Vec<Doc> = Vec::new();
    (ds.corpus)(&ds, &mut |d| {
        docs.push(d);
        Ok(())
    })
    .unwrap();

    assert_eq!(docs.len(), 3);
    assert_eq!(docs[0].id, "str1");
    assert_eq!(docs[0].url, "https://d0.scitest.beir/doc");
    assert_eq!(docs[0].title, "Title One");
    assert_eq!(docs[0].body, "Body One");

    assert_eq!(docs[1].id, "101");
    assert_eq!(docs[1].url, "https://d1.scitest.beir/doc");
    assert_eq!(docs[1].title, "");
    assert_eq!(docs[1].body, "No title defaults empty");

    // Line index 4 (lines 2 & 3 had null/missing _id)
    assert_eq!(docs[2].id, "202");
    assert_eq!(docs[2].url, "https://d4.scitest.beir/doc");
    assert_eq!(docs[2].title, "");
    assert_eq!(docs[2].body, "");

    // Callback error propagation stops iteration
    let mut seen = 0usize;
    let err = (ds.corpus)(&ds, &mut |_| {
        seen += 1;
        Err("boom from callback".into())
    })
    .unwrap_err();
    assert_eq!(seen, 1);
    assert_eq!(err.to_string(), "boom from callback");

    // Malformed JSON line returns Err
    fs::write(src.join("corpus.jsonl"), "{\"_id\":\"ok\"}\n{broken json\n").unwrap();
    assert!((ds.corpus)(&ds, &mut |_| Ok(())).is_err());
}

/* ───────────────────────────── msmarco::corpus ───────────────────────────── */

#[test]
fn msmarco_corpus_parses_tsv_gz_preserves_extra_tabs_skips_short_and_propagates_errors() {
    let tmp = TmpDir::new("msmarco", "msmarco");
    let ds = tmp.msmarco_dataset();

    write_gz(
        &ds.path("msmarco-docs.tsv.gz"),
        b"D1\thttps://a.example\tTitle A\tBody A\n\
          D2\thttps://b.example\tonly_three_cols\n\
          D3\thttps://c.example\tTitle C\tBody\twith\textra\ttabs\n",
    );

    let mut docs: Vec<Doc> = Vec::new();
    (ds.corpus)(&ds, &mut |d| {
        docs.push(d);
        Ok(())
    })
    .unwrap();

    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0].id, "D1");
    assert_eq!(docs[0].url, "https://a.example");
    assert_eq!(docs[0].title, "Title A");
    assert_eq!(docs[0].body, "Body A");

    assert_eq!(docs[1].id, "D3");
    assert_eq!(docs[1].url, "https://c.example");
    assert_eq!(docs[1].title, "Title C");
    assert_eq!(docs[1].body, "Body\twith\textra\ttabs");

    // Callback error propagation
    let err = (ds.corpus)(&ds, &mut |_| Err("stop msmarco".into())).unwrap_err();
    assert_eq!(err.to_string(), "stop msmarco");

    // Corrupt .gz returns Err
    fs::write(ds.path("msmarco-docs.tsv.gz"), b"not valid gzip").unwrap();
    assert!((ds.corpus)(&ds, &mut |_| Ok(())).is_err());
}
