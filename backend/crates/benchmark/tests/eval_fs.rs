//! Dedicated test binary for filesystem-backed `prieco_benchmark::quality::run` and `latency::work::work`.
//!
//! Changes the process working directory to a private temp dir per test (serialised with a mutex)
//! so `runtime/benchmarks/...` paths never touch the repository.

use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

use flate2::{Compression, write::GzEncoder};
use prieco_benchmark::{
    latency,
    quality::{
        self,
        metrics::{mrr, ndcg, recall},
        msmarco,
    },
};
use prieco_core::url_to_id;

static SERIAL: Mutex<()> = Mutex::new(());
static COUNTER: AtomicU32 = AtomicU32::new(0);

struct CwdSandbox {
    root: PathBuf,
}

impl CwdSandbox {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "prieco_bench_evalfs_{}_{}_{}",
            std::process::id(),
            tag,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        std::env::set_current_dir(&root).unwrap();
        Self { root }
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn write_gz(&self, rel: &str, content: &str) {
        let p = self.root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let f = File::create(p).unwrap();
        let mut enc = GzEncoder::new(f, Compression::default());
        enc.write_all(content.as_bytes()).unwrap();
        enc.finish().unwrap();
    }
}

impl Drop for CwdSandbox {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn assert_approx(got: f64, expected: f64) {
    assert!(
        (got - expected).abs() < 1e-12,
        "got {:.12}, expected {:.12}",
        got,
        expected
    );
}

#[test]
fn eval_run_and_work_with_missing_dirs_return_empty() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _sb = CwdSandbox::new("empty");
    assert!(!Path::new("runtime").exists());
    assert!(quality::run().unwrap().is_empty());
    assert!(latency::work::work().is_empty());
}

#[test]
fn eval_run_plain_and_gz_qrels_filtering_tiebreak_exclusion_missing_query_and_exact_metrics() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let sb = CwdSandbox::new("run");

    // 1) MS MARCO plain qrels (`trec_dl_2019` -> `2019qrels-docs.txt`)
    // - q1: D1=1, D2=3, D3=0 (relevant=2; ideal=[3, 1, 0])
    //   In run file: D1 and D2 tie at score 5.0 -> trec_eval tie-break puts D2 > D1 (ranked=[Some(3), Some(1)])
    //   -> perfect nDCG@10 = 1.0, MRR@10 = 1.0, Recall@10 = 1.0
    // - q_zero: only grade 0 -> excluded from Judged
    // - q_missing_run: D9=2 (relevant=1), absent from run -> included with empty ranked -> 0.0 (drags mean to 0.5)
    // - malformed lines in both qrels and run -> ignored
    sb.write(
        "runtime/benchmarks/msmarco/dataset/2019qrels-docs.txt",
        "q1 0 D1 1\n\
         q1 0 D2 3\n\
         q1 0 D3 0\n\
         q_zero 0 D5 0\n\
         q_missing_run 0 D9 2\n\
         short_line 0\n\
         q1 0 Dbad not_a_grade\n",
    );
    sb.write(
        "runtime/benchmarks/msmarco/quality/run_trec_dl_2019.trec",
        "q1 Q0 D1 1 5.0 prieco\n\
         q1 Q0 D2 2 5.0 prieco\n\
         q1 Q0 D_unjudged 3 1.0 prieco\n\
         too_few_cols Q0 D1\n\
         q1 Q0 Dbad 4 not_a_score prieco\n",
    );

    // Stage file (extra dot) and unknown query set must be ignored
    sb.write(
        "runtime/benchmarks/msmarco/quality/run_trec_dl_2019.fts.trec",
        "q1 Q0 D1 1 9.0 prieco\n",
    );
    sb.write(
        "runtime/benchmarks/msmarco/quality/run_unknown_set.trec",
        "q1 Q0 D1 1 9.0 prieco\n",
    );
    sb.write(
        "runtime/benchmarks/msmarco/quality/notes.txt",
        "ignore me\n",
    );
    sb.write(
        "runtime/benchmarks/msmarco/quality/xxx_trec_dl_2019.trec",
        "q1 Q0 D1 1 9.0 prieco\n",
    );
    sb.write(
        "runtime/benchmarks/msmarco/quality/run_trec_dl_2019.txt",
        "q1 Q0 D1 1 9.0 prieco\n",
    );
    fs::create_dir_all(
        sb.root
            .join("runtime/benchmarks/msmarco/quality/run_trec_dl_2020.trec"),
    )
    .unwrap();

    // 2) MS MARCO `.gz` qrels (`msmarco_dev` -> `msmarco-docdev-qrels.tsv.gz`)
    // - q10: D10=1; run ranks D_miss (score 10.0) then D10 (score 2.0)
    //   -> ranked = [None, Some(1)], ideal = [1]
    //   -> nDCG@10 = (1/log2(3)) / (1/log2(2)) = 1/log2(3), MRR@10 = 0.5, Recall@10 = 1.0
    sb.write_gz(
        "runtime/benchmarks/msmarco/dataset/msmarco-docdev-qrels.tsv.gz",
        "q10 0 D10 1\n",
    );
    sb.write(
        "runtime/benchmarks/msmarco/quality/run_msmarco_dev.trec",
        "q10 Q0 D10 2 2.0 prieco\n\
         q10 Q0 D_miss 1 10.0 prieco\n",
    );

    // 3) BEIR dataset (`beir_scifact` -> `qrels.trec`)
    sb.write(
        "runtime/benchmarks/beir/scifact/dataset/qrels.trec",
        "s1 0 docA 1\n",
    );
    sb.write(
        "runtime/benchmarks/beir/scifact/quality/run_beir_scifact.trec",
        "s1 Q0 docA 1 1.5 prieco\n",
    );

    let evaluated = quality::run().unwrap();
    assert_eq!(
        evaluated.len(),
        3,
        "stage and unknown files must be filtered out"
    );

    let dl19 = evaluated
        .iter()
        .find(|(ds, set, _)| *ds == "msmarco" && set == "trec_dl_2019")
        .expect("trec_dl_2019 missing");
    // Only q1 and q_missing_run (q_zero excluded)
    assert_eq!(dl19.2.len(), 2);
    // Verify tie-break put D2 (grade 3) before D1 (grade 1) on q1
    let q1_judged = dl19
        .2
        .iter()
        .find(|j| !j.ranked.is_empty())
        .expect("q1 missing");
    assert_eq!(q1_judged.ranked, vec![Some(3), Some(1), None]);
    assert_eq!(q1_judged.ideal, vec![3, 1, 0]);
    assert_eq!(q1_judged.relevant, 2);
    // Mean across q1 (1.0) and q_missing_run (0.0) = 0.5
    assert_approx(ndcg(&dl19.2, 10), 0.5);
    assert_approx(mrr(&dl19.2, 10), 0.5);
    assert_approx(recall(&dl19.2, 10), 0.5);

    let dev = evaluated
        .iter()
        .find(|(ds, set, _)| *ds == "msmarco" && set == "msmarco_dev")
        .expect("msmarco_dev missing");
    assert_eq!(dev.2.len(), 1);
    assert_approx(ndcg(&dev.2, 10), 1.0 / 3.0_f64.log2());
    assert_approx(mrr(&dev.2, 10), 0.5);
    assert_approx(recall(&dev.2, 10), 1.0);

    let scifact = evaluated
        .iter()
        .find(|(ds, set, _)| *ds == "beir_scifact" && set == "beir_scifact")
        .expect("beir_scifact missing");
    assert_eq!(scifact.2.len(), 1);
    assert_approx(ndcg(&scifact.2, 10), 1.0);
    assert_approx(mrr(&scifact.2, 10), 1.0);
    assert_approx(recall(&scifact.2, 10), 1.0);
}

#[test]
fn eval_work_parses_tsvs_ignores_baseline_and_non_numeric_and_sorts_ascending() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let sb = CwdSandbox::new("work");

    sb.write(
        "runtime/benchmarks/msmarco/latency/work_trec_dl_2019.tsv",
        "qid\ttotal_ns\tfts_ns\n\
         q1\t300\t50\n\
         q2\t100\tbad_num\n\
         q3\t200\t10\n",
    );
    // Baseline file must be ignored (contains '.')
    sb.write(
        "runtime/benchmarks/msmarco/latency/work_trec_dl_2019.baseline.tsv",
        "qid\ttotal_ns\tfts_ns\nq1\t999\t999\n",
    );
    // Second dataset set that sorts before "trec_dl_2019"
    sb.write(
        "runtime/benchmarks/beir/scifact/latency/work_beir_scifact.tsv",
        "qid\ttotal_ns\n\
         s1\t40.5\n\
         s2\t12.5\n\
         s3\tn/a\n",
    );

    let work = latency::work::work();
    assert_eq!(work.len(), 2);

    // Sorted ascending by set name
    assert_eq!(work[0].0, "beir_scifact");
    assert_eq!(work[0].1, vec![("total_ns".to_string(), vec![12.5, 40.5])]);

    assert_eq!(work[1].0, "trec_dl_2019");
    assert_eq!(
        work[1].1,
        vec![
            ("total_ns".to_string(), vec![100.0, 200.0, 300.0]),
            ("fts_ns".to_string(), vec![10.0, 50.0]),
        ]
    );
}

#[test]
fn msmarco_wrappers_read_and_write_in_msmarco_dir() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let sb = CwdSandbox::new("msmarco");

    sb.write(
        "runtime/benchmarks/msmarco/dataset/queries.tsv",
        "q1\thello world\nq2\tunjudged\n",
    );
    sb.write(
        "runtime/benchmarks/msmarco/dataset/qrels.txt",
        "q1 0 D1 1\n",
    );
    assert_eq!(
        msmarco::read_queries("queries.tsv", "qrels.txt").unwrap(),
        vec![("q1".to_string(), "hello world".to_string())]
    );

    sb.write(
        "runtime/benchmarks/msmarco/dataset/docids.tsv",
        "https://a.example/1\tD1\nhttps://b.example/2\tD2\n",
    );
    let docids = msmarco::load_docids();
    assert_eq!(docids.len(), 2);
    assert_eq!(
        docids.get(&url_to_id("https://a.example/1")),
        Some(&"D1".to_string())
    );
    assert_eq!(
        docids.get(&url_to_id("https://b.example/2")),
        Some(&"D2".to_string())
    );

    msmarco::write_run(
        "trec_dl_2019",
        &[(
            "q1".to_string(),
            vec![
                ("https://b.example/2".to_string(), 2.0),
                ("https://a.example/1".to_string(), 1.0),
            ],
        )],
        &docids,
    );
    assert_eq!(
        fs::read_to_string("runtime/benchmarks/msmarco/quality/run_trec_dl_2019.trec").unwrap(),
        "q1 Q0 D2 1 2 prieco\nq1 Q0 D1 2 1 prieco\n"
    );
}
