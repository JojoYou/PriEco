//! Unit tests for `prieco_benchmark::quality::metrics` and `DATASETS`/`STAGES` invariants.

use std::collections::HashSet;

use prieco_benchmark::{
    DATASETS,
    dataset::no_setup,
    latency::time::{STAGES, average, percentile},
    quality::{
        Judged,
        metrics::{mrr, ndcg, recall},
    },
};

fn assert_approx(got: f64, expected: f64, eps: f64) {
    assert!(
        (got - expected).abs() < eps,
        "got {:.12}, expected {:.12} (diff {:.2e})",
        got,
        expected,
        (got - expected).abs()
    );
}

/* ───────────────────────────── ndcg ───────────────────────────── */

#[test]
fn ndcg_empty_and_zero_guards() {
    assert_eq!(ndcg(&[], 10), 0.0);

    let zero_ideal = [Judged {
        ranked: vec![Some(0), None],
        ideal: vec![0, 0],
        relevant: 1,
    }];
    assert_eq!(ndcg(&zero_ideal, 10), 0.0);

    let valid = [Judged {
        ranked: vec![Some(3), Some(2)],
        ideal: vec![3, 2],
        relevant: 2,
    }];
    assert_eq!(ndcg(&valid, 0), 0.0);
}

#[test]
fn ndcg_perfect_and_partial_exact_linear_gain_math() {
    // Perfect ranking -> 1.0
    let perfect = [Judged {
        ranked: vec![Some(3), Some(2), Some(1), Some(0)],
        ideal: vec![3, 2, 1, 0],
        relevant: 3,
    }];
    assert_approx(ndcg(&perfect, 10), 1.0, 1e-12);

    // Ranked: [None (0), Some(3), Some(1)] at k = 3; Ideal: [3, 2, 1]
    // DCG@3  = 0/log2(2) + 3/log2(3) + 1/log2(4)
    // IDCG@3 = 3/log2(2) + 2/log2(3) + 1/log2(4)
    let partial = [Judged {
        ranked: vec![None, Some(3), Some(1), Some(2)],
        ideal: vec![3, 2, 1],
        relevant: 3,
    }];
    let dcg = 3.0 / 3.0_f64.log2() + 1.0 / 4.0_f64.log2();
    let idcg = 3.0 / 2.0_f64.log2() + 2.0 / 3.0_f64.log2() + 1.0 / 4.0_f64.log2();
    assert_approx(ndcg(&partial, 3), dcg / idcg, 1e-12);

    // Cutoff k = 1 only checks rank 1 (None -> 0.0)
    assert_eq!(ndcg(&partial, 1), 0.0);

    // Mean over two queries: (1.0 + dcg/idcg) / 2.0
    let both = [
        Judged {
            ranked: vec![Some(3), Some(2), Some(1)],
            ideal: vec![3, 2, 1],
            relevant: 3,
        },
        Judged {
            ranked: vec![None, Some(3), Some(1)],
            ideal: vec![3, 2, 1],
            relevant: 3,
        },
    ];
    assert_approx(ndcg(&both, 3), (1.0 + dcg / idcg) / 2.0, 1e-12);
}

/* ───────────────────────────── mrr ───────────────────────────── */

#[test]
fn mrr_edge_cases_and_exact_math() {
    assert_eq!(mrr(&[], 10), 0.0);

    let queries = [
        // First relevant (grade >= 1) at position 0 -> 1.0
        Judged {
            ranked: vec![Some(1), Some(2)],
            ideal: vec![2, 1],
            relevant: 2,
        },
        // Grade 0 and None skipped, grade 2 at position 2 (rank 3) -> 1/3
        Judged {
            ranked: vec![Some(0), None, Some(2)],
            ideal: vec![2],
            relevant: 1,
        },
        // No relevant in top k -> 0.0
        Judged {
            ranked: vec![None, Some(0), None, Some(1)],
            ideal: vec![1],
            relevant: 1,
        },
    ];

    assert_eq!(mrr(&queries, 0), 0.0);
    // At k = 3: (1.0 + 1/3 + 0.0) / 3
    assert_approx(mrr(&queries, 3), (1.0 + 1.0 / 3.0) / 3.0, 1e-12);
    // At k = 4: third query now finds relevant at rank 4 (0.25)
    assert_approx(mrr(&queries, 4), (1.0 + 1.0 / 3.0 + 0.25) / 3.0, 1e-12);
}

/* ───────────────────────────── recall ───────────────────────────── */

#[test]
fn recall_edge_cases_and_exact_math() {
    assert_eq!(recall(&[], 10), 0.0);

    let queries = [
        // 2 of 4 relevant in top 3 (None and Some(0) ignored) -> 0.5
        Judged {
            ranked: vec![Some(2), None, Some(1), Some(3), Some(1)],
            ideal: vec![3, 2, 1, 1],
            relevant: 4,
        },
        // All 2 relevant in top 2 -> 1.0
        Judged {
            ranked: vec![Some(1), Some(1)],
            ideal: vec![1, 1],
            relevant: 2,
        },
    ];

    assert_eq!(recall(&queries, 0), 0.0);
    assert_approx(recall(&queries, 3), (0.5 + 1.0) / 2.0, 1e-12);
    assert_approx(recall(&queries, 5), (1.0 + 1.0) / 2.0, 1e-12);
}

/* ───────────────────────────── average & percentile ───────────────────────────── */

#[test]
fn average_handles_empty_single_and_mixed_values() {
    assert_eq!(average(&[]), 0.0);
    assert_approx(average(&[42.5]), 42.5, 1e-12);
    assert_approx(average(&[-10.0, 0.0, 10.0, 20.0]), 5.0, 1e-12);
}

#[test]
fn percentile_nearest_rank_and_clamping() {
    assert_eq!(percentile(&[], 50.0), 0.0);
    assert_eq!(percentile(&[7.0], 0.0), 7.0);
    assert_eq!(percentile(&[7.0], 50.0), 7.0);
    assert_eq!(percentile(&[7.0], 100.0), 7.0);

    let sorted = [10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0];
    assert_eq!(percentile(&sorted, 0.0), 10.0);
    assert_eq!(percentile(&sorted, 1.0), 10.0);
    assert_eq!(percentile(&sorted, 10.0), 10.0);
    assert_eq!(percentile(&sorted, 11.0), 20.0);
    assert_eq!(percentile(&sorted, 50.0), 50.0);
    assert_eq!(percentile(&sorted, 90.0), 90.0);
    assert_eq!(percentile(&sorted, 95.0), 100.0);
    assert_eq!(percentile(&sorted, 100.0), 100.0);

    // Out-of-range clamping
    assert_eq!(percentile(&sorted, -25.0), 10.0);
    assert_eq!(percentile(&sorted, 150.0), 100.0);
}

/* ───────────────────────────── STAGES & DATASETS invariants ───────────────────────────── */

#[test]
fn stages_have_unique_keys_and_names_with_total_first() {
    assert_eq!(STAGES.len(), 6);
    assert_eq!(STAGES[0].0, "total_ns");

    let mut keys = HashSet::new();
    let mut labels = HashSet::new();
    for (k, label) in STAGES {
        assert!(!k.is_empty());
        assert!(!label.is_empty());
        assert!(keys.insert(k), "duplicate stage key: {}", k);
        assert!(labels.insert(label), "duplicate stage label: {}", label);
    }
}

#[test]
fn datasets_have_unique_names_dirs_and_query_sets() {
    assert_eq!(DATASETS.len(), 14);
    assert!(no_setup(DATASETS[0]).is_ok());

    let mut ds_names = HashSet::new();
    let mut ds_dirs = HashSet::new();
    let mut set_names = HashSet::new();

    for ds in DATASETS {
        assert!(!ds.name.is_empty());
        assert!(
            ds.dir.starts_with("runtime/benchmarks/"),
            "unexpected dir: {}",
            ds.dir
        );
        assert!(!ds.lang.is_empty());
        assert!(!ds.files.is_empty(), "{} has no files", ds.name);
        assert!(!ds.sets.is_empty(), "{} has no query sets", ds.name);

        assert!(ds_names.insert(ds.name), "duplicate dataset: {}", ds.name);
        assert!(ds_dirs.insert(ds.dir), "duplicate dir: {}", ds.dir);

        for (set_name, q_file, qr_file) in ds.sets {
            assert!(!set_name.is_empty());
            assert!(!q_file.is_empty());
            assert!(!qr_file.is_empty());
            assert!(
                set_names.insert(*set_name),
                "duplicate query set name across datasets: {}",
                set_name
            );
        }
    }
}
