//! Integration tests for `prieco_benchmark::dataset` helpers:
//! `open_text`, `read_queries`, `load_docids`, and `write_run`.

use std::{
    fs::{self, File},
    io::{BufRead, Write},
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

use flate2::{Compression, write::GzEncoder};
use prieco_benchmark::{
    dataset::{Dataset, load_docids, no_setup, open_text, read_queries},
    latency::work::{parse_work, write_work},
    quality::write_run,
};
use prieco_core::{
    url_to_id,
    work::{WORK_KINDS, Work},
};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TmpDir {
    path: PathBuf,
}

impl TmpDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "prieco_bench_ds_{}_{}_{}",
            std::process::id(),
            tag,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("dataset")).unwrap();
        Self { path: p }
    }

    fn dataset(&self) -> Dataset {
        let leaked_dir: &'static str =
            Box::leak(self.path.to_string_lossy().into_owned().into_boxed_str());
        Dataset {
            name: "test_ds",
            dir: leaked_dir,
            lang: "en",
            files: &[],
            sets: &[],
            setup: no_setup,
            corpus: |_, _| Ok(()),
        }
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_gz(path: &std::path::Path, content: &[u8]) {
    let f = File::create(path).unwrap();
    let mut enc = GzEncoder::new(f, Compression::default());
    enc.write_all(content).unwrap();
    enc.finish().unwrap();
}

/* ───────────────────────────── open_text ───────────────────────────── */

#[test]
fn open_text_reads_plain_and_gz_and_errors_on_missing_or_corrupt_gz() {
    let tmp = TmpDir::new("open_text");

    // Plain file
    let plain = tmp.path.join("sample.txt");
    fs::write(&plain, "line one\nline two\n").unwrap();
    let lines: Vec<String> = open_text(&plain)
        .unwrap()
        .lines()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(lines, vec!["line one", "line two"]);

    // Gzip file
    let gz = tmp.path.join("sample.tsv.gz");
    write_gz(&gz, "α\tbeta\nγ\tdelta\n".as_bytes());
    let gz_lines: Vec<String> = open_text(&gz)
        .unwrap()
        .lines()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(gz_lines, vec!["α\tbeta", "γ\tdelta"]);

    // Missing file
    assert!(open_text(&tmp.path.join("missing.txt")).is_err());

    // Corrupt .gz file fails when reading lines
    let corrupt = tmp.path.join("broken.gz");
    fs::write(&corrupt, b"not gzip data at all").unwrap();
    let read_res: Result<Vec<String>, _> = open_text(&corrupt).unwrap().lines().collect();
    assert!(read_res.is_err());
}

/* ───────────────────────────── read_queries ───────────────────────────── */

#[test]
fn read_queries_filters_to_judged_preserves_tabs_skips_malformed_plain_and_gz() {
    let tmp = TmpDir::new("queries");
    let ds = tmp.dataset();

    // Plain files
    fs::write(ds.path("qrels.txt"), "q1 0 D1 2\nq3 0 D2 1\n\n").unwrap();
    fs::write(
        ds.path("queries.tsv"),
        "q1\twhat is rust\nq2\tunjudged query\nmalformed_no_tab\nq3\tquery\twith\textra tabs\n",
    )
    .unwrap();

    let qs = read_queries(&ds, "queries.tsv", "qrels.txt").unwrap();
    assert_eq!(
        qs,
        vec![
            ("q1".to_string(), "what is rust".to_string()),
            ("q3".to_string(), "query\twith\textra tabs".to_string()),
        ]
    );

    // Gzipped queries & qrels
    write_gz(&ds.path("qrels.tsv.gz"), b"100 0 D9 1\n200 0 D8 0\n");
    write_gz(
        &ds.path("queries.tsv.gz"),
        b"100\tfirst gz\n300\tskip me\n200\tsecond\twith tab\n",
    );
    let gz_qs = read_queries(&ds, "queries.tsv.gz", "qrels.tsv.gz").unwrap();
    assert_eq!(
        gz_qs,
        vec![
            ("100".to_string(), "first gz".to_string()),
            ("200".to_string(), "second\twith tab".to_string()),
        ]
    );

    // Missing qrels or queries returns Err
    assert!(read_queries(&ds, "queries.tsv", "missing_qrels.txt").is_err());
    assert!(read_queries(&ds, "missing_queries.tsv", "qrels.txt").is_err());
}

/* ───────────────────────────── load_docids & write_run ───────────────────────────── */

#[test]
fn load_docids_missing_file_returns_empty_map() {
    let tmp = TmpDir::new("docids_missing");
    let ds = tmp.dataset();
    assert!(load_docids(&ds).is_empty());
}

#[test]
fn load_docids_and_write_run_roundtrip_dedup_and_atomic_cleanup() {
    let tmp = TmpDir::new("roundtrip");
    let ds = tmp.dataset();

    fs::write(
        ds.path("docids.tsv"),
        "https://a.example/1\tD1\n\
         malformed_line_without_tab\n\
         https://b.example/2\tD2\n\
         https://c.example/3\tD1\n", // alias URL mapping to same docid D1
    )
    .unwrap();

    let docids = load_docids(&ds);
    assert_eq!(docids.len(), 3);
    assert_eq!(
        docids.get(&url_to_id("https://a.example/1")),
        Some(&"D1".to_string())
    );
    assert_eq!(
        docids.get(&url_to_id("https://b.example/2")),
        Some(&"D2".to_string())
    );
    assert_eq!(
        docids.get(&url_to_id("https://c.example/3")),
        Some(&"D1".to_string())
    );

    let results = vec![
        (
            "q1".to_string(),
            vec![
                ("https://missing.example/x".to_string(), 9.9), // skipped
                ("https://a.example/1".to_string(), 5.5),       // rank 1 -> D1
                ("https://c.example/3".to_string(), 4.4),       // dup D1 -> skipped
                ("https://b.example/2".to_string(), 3.25),      // rank 2 -> D2
            ],
        ),
        (
            "q2".to_string(),
            vec![
                ("https://b.example/2".to_string(), 2.0), // cross-query reuse allowed: rank 1 -> D2
                ("https://a.example/1".to_string(), 1.0), // rank 2 -> D1
            ],
        ),
    ];

    write_run(&ds, "test_set", &results, &docids);

    let run_path = PathBuf::from(ds.quality_dir()).join("run_test_set.trec");
    let tmp_path = PathBuf::from(ds.quality_dir()).join("run_test_set.trec.tmp");
    assert!(run_path.exists());
    assert!(!tmp_path.exists(), "atomic temp file must be renamed away");

    let content = fs::read_to_string(&run_path).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(
        lines,
        vec![
            "q1 Q0 D1 1 5.5 prieco",
            "q1 Q0 D2 2 3.25 prieco",
            "q2 Q0 D2 1 2 prieco",
            "q2 Q0 D1 2 1 prieco",
        ]
    );
}

/* ───────────────────────────── write_work ───────────────────────────── */

#[test]
fn write_work_writes_header_and_one_row_per_query() {
    let tmp = TmpDir::new("work");
    let dir = tmp.path.join("latency").to_string_lossy().into_owned();
    let mut first = [0u64; WORK_KINDS];
    first[0] = 5;
    let second = [7u64; WORK_KINDS];

    write_work(
        &dir,
        "set",
        &[("q1".to_string(), first), ("q2".to_string(), second)],
    );

    let keys: Vec<&str> = Work::ALL.iter().map(|work| work.key()).collect();
    let mut expected = format!("qid\t{}\n", keys.join("\t"));
    expected.push_str(&format!("q1\t5{}\n", "\t0".repeat(WORK_KINDS - 1)));
    expected.push_str(&format!("q2\t{}\n", vec!["7"; WORK_KINDS].join("\t")));
    assert_eq!(
        fs::read_to_string(format!("{}/work_set.tsv", dir)).unwrap(),
        expected
    );
}

#[test]
fn parse_work_maps_qid_to_numeric_columns() {
    let parsed = parse_work("qid\tcpu_ns\tread_bytes\nq1\t3\tx\nq2\t5\n");
    assert_eq!(parsed.len(), 2);
    assert_eq!(
        parsed["q1"].iter().collect::<Vec<_>>(),
        vec![(&"cpu_ns".to_string(), &3)]
    );
    assert_eq!(
        parsed["q2"].iter().collect::<Vec<_>>(),
        vec![(&"cpu_ns".to_string(), &5)]
    );
    assert!(parse_work("").is_empty());
}
