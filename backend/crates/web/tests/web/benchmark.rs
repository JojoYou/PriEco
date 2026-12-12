//! Tests for src/routes/benchmark_r.rs (`GET /benchmark`)

use std::{fs, path::Path, sync::Mutex};

use prieco_benchmark::constants::MSMARCO_DIR;
use rocket::{
    http::{ContentType, Status},
    routes,
};

use crate::support::{client, init};
use crate::web::routes::benchmark_r::benchmark_r;

static BENCHMARK_LOCK: Mutex<()> = Mutex::new(());

struct DirCleanup(String);

impl Drop for DirCleanup {
    fn drop(&mut self) {
        if Path::new(&self.0).exists() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn benchmark_empty_sandbox_renders_html_shell() {
    init();
    let _lock = BENCHMARK_LOCK.lock().unwrap();
    let _ = fs::remove_dir_all(MSMARCO_DIR);

    let c = client(routes![benchmark_r]);
    let r = c.get("/benchmark").dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::HTML));
    let html = r.into_string().unwrap();
    assert!(html.contains("<title>Benchmark</title>"), "{}", html);
    assert!(html.contains("<h1>Latency</h1>"), "{}", html);
    assert!(!html.contains("<h1>msmarco</h1>"), "{}", html);
}

#[test]
fn benchmark_renders_metrics_latency_and_work_units() {
    init();
    let _lock = BENCHMARK_LOCK.lock().unwrap();
    let _ = fs::remove_dir_all(MSMARCO_DIR);
    for sub in ["dataset", "quality", "latency"] {
        fs::create_dir_all(format!("{}/{}", MSMARCO_DIR, sub)).unwrap();
    }
    let _cleanup = DirCleanup(MSMARCO_DIR.to_string());

    // Synthetic qrels + perfect TREC run for trec_dl_2019 (nDCG@10=1.0, MRR@10=1.0, Recall@20=1.0)
    fs::write(
        format!("{}/dataset/2019qrels-docs.txt", MSMARCO_DIR),
        "q1 0 d1 2\nq1 0 d2 1\nq1 0 d3 0\n",
    )
    .unwrap();
    fs::write(
        format!("{}/quality/run_trec_dl_2019.trec", MSMARCO_DIR),
        "q1 Q0 d1 1 10.0 prieco\nq1 Q0 d2 2 5.0 prieco\n",
    )
    .unwrap();

    // Synthetic work TSV covering latency stage columns + _ns, _bytes, and plain count columns
    fs::write(
        format!("{}/latency/work_trec_dl_2019.tsv", MSMARCO_DIR),
        concat!(
            "qid\ttotal_ns\tfts_ns\textra_ns\tmem_bytes\tdocs_scored\n",
            "q1\t10000000\t4000000\t2000000\t5000000\t100\n",
            "q2\t20000000\t8000000\t4000000\t15000000\t200\n",
        ),
    )
    .unwrap();

    let c = client(routes![benchmark_r]);
    let r = c.get("/benchmark").dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::HTML));
    let html = r.into_string().unwrap();

    assert!(html.contains("<h1>msmarco</h1>"), "{}", html);
    assert!(
        html.contains(
            "<tr><td>trec_dl_2019</td><td style=\"background:hsl(120,70%,88%)\">1.0000</td><td style=\"background:hsl(120,70%,88%)\">1.0000</td><td style=\"background:hsl(120,70%,88%)\">1.0000</td><td style=\"background:hsl(24,70%,88%)\">0.2000</td><td style=\"background:hsl(120,70%,88%)\">1.0000</td><td style=\"background:hsl(120,70%,88%)\">1.0000</td><td style=\"background:hsl(120,70%,88%)\">1.0000</td><td style=\"background:hsl(24,70%,88%)\">0.2000</td><td style=\"background:hsl(120,70%,88%)\">1.0000</td><td>0.2129</td><td style=\"background:hsl(120,70%,88%)\">1.0000</td><td>1</td></tr>"
        ),
        "{}",
        html
    );
    assert!(html.contains("<h3>trec_dl_2019</h3>"), "{}", html);
    // Latency stage table (ns -> ms, rounded to integer)
    assert!(
        html.contains("<tr><td>End to end</td><td>10</td><td>20</td><td>20</td><td>2</td></tr>"),
        "{}",
        html
    );
    assert!(
        html.contains("<tr><td>Full text</td><td>4</td><td>8</td><td>8</td><td>2</td></tr>"),
        "{}",
        html
    );
    // Work per query table: _ns -> ms (/1e6), _bytes -> MB (/1e6), plain -> raw
    assert!(
        html.contains("<tr><td>extra ms</td><td>3.0</td><td>2.0</td><td>4.0</td><td>4.0</td></tr>"),
        "{}",
        html
    );
    assert!(
        html.contains(
            "<tr><td>mem MB</td><td>10.0</td><td>5.0</td><td>15.0</td><td>15.0</td></tr>"
        ),
        "{}",
        html
    );
    assert!(
        html.contains(
            "<tr><td>docs_scored</td><td>150.0</td><td>100.0</td><td>200.0</td><td>200.0</td></tr>"
        ),
        "{}",
        html
    );
}
