//! Metrics of `prieco_benchmark::quality::metrics` against hand-calculated values.

use prieco_benchmark::quality::{
    Judged,
    metrics::{bpref, err, judged_at, map, mrr, ndcg, precision, r_precision, recall, success},
};

const EPS: f64 = 1e-9;

fn assert_approx(got: f64, expected: f64) {
    assert!(
        (got - expected).abs() < EPS,
        "got {:.12}, expected {:.12}",
        got,
        expected
    );
}

fn query(ranked: &[Option<u8>], qrels: &[u8]) -> Judged {
    let mut ideal = qrels.to_vec();
    ideal.sort_unstable_by(|a, b| b.cmp(a));
    Judged {
        ranked: ranked.to_vec(),
        ideal,
        relevant: qrels.iter().filter(|&&g| g >= 1).count(),
    }
}

/// Graded: relevant at ranks 1 (grade 3), 4 (grade 1), 5 (grade 2).
/// Rank 2 is unjudged, rank 3 is judged non-relevant. Qrels grades 3, 2, 1, 0, so R = 3.
fn graded() -> Judged {
    query(&[Some(3), None, Some(0), Some(1), Some(2)], &[3, 2, 1, 0])
}

/// First relevant at rank 3. Qrels grades 2, 1, so R = 2.
fn late() -> Judged {
    query(&[None, Some(0), Some(2)], &[2, 1])
}

#[test]
fn precision_divides_by_k_even_past_the_last_result() {
    let j = [graded()];
    assert_approx(precision(&j, 1, 1), 1.0);
    assert_approx(precision(&j, 3, 1), 1.0 / 3.0);
    assert_approx(precision(&j, 5, 1), 3.0 / 5.0);
    assert_approx(precision(&j, 10, 1), 3.0 / 10.0);
}

#[test]
fn recall_divides_by_all_relevant_in_qrels() {
    let j = [graded()];
    assert_approx(recall(&j, 1), 1.0 / 3.0);
    assert_approx(recall(&j, 3), 1.0 / 3.0);
    assert_approx(recall(&j, 5), 1.0);
    assert_approx(recall(&[late()], 10), 1.0 / 2.0);
}

#[test]
fn mrr_is_inverse_rank_of_first_relevant_within_k() {
    assert_approx(mrr(&[graded()], 10), 1.0);
    assert_approx(mrr(&[late()], 10), 1.0 / 3.0);
    assert_approx(mrr(&[late()], 2), 0.0);
}

#[test]
fn map_averages_precision_at_relevant_ranks_over_r() {
    let j = [graded()];
    assert_approx(map(&j, 5), (1.0 + 2.0 / 4.0 + 3.0 / 5.0) / 3.0);
    assert_approx(map(&j, 3), 1.0 / 3.0);
    assert_approx(map(&[late()], 10), (1.0 / 3.0) / 2.0);
}

#[test]
fn ndcg_uses_linear_gain_unjudged_zero_and_ideal_from_qrels() {
    let j = [graded()];
    assert_approx(ndcg(&j, 1), 1.0);
    assert_approx(ndcg(&j, 2), 3.0 / (3.0 + 2.0 / 3f64.log2()));
    assert_approx(
        ndcg(&j, 5),
        (3.0 + 1.0 / 5f64.log2() + 2.0 / 6f64.log2()) / (3.0 + 2.0 / 3f64.log2() + 1.0 / 2.0),
    );
    assert_approx(ndcg(&j, 10), ndcg(&j, 5));
    assert_approx(
        ndcg(&[late()], 10),
        (2.0 / 4f64.log2()) / (2.0 + 1.0 / 3f64.log2()),
    );
}

#[test]
fn success_is_one_when_any_relevant_within_k() {
    assert_approx(success(&[graded()], 1), 1.0);
    assert_approx(success(&[late()], 2), 0.0);
    assert_approx(success(&[late()], 3), 1.0);
}

#[test]
fn judged_at_counts_grade_zero_but_not_unjudged_and_divides_by_k() {
    let j = [graded()];
    assert_approx(judged_at(&j, 2), 1.0 / 2.0);
    assert_approx(judged_at(&j, 5), 4.0 / 5.0);
    assert_approx(judged_at(&j, 10), 4.0 / 10.0);
}

#[test]
fn empty_run_scores_zero_everywhere() {
    let j = [query(&[], &[2, 1])];
    for k in [1, 10] {
        assert_approx(precision(&j, k, 1), 0.0);
        assert_approx(recall(&j, k), 0.0);
        assert_approx(mrr(&j, k), 0.0);
        assert_approx(map(&j, k), 0.0);
        assert_approx(ndcg(&j, k), 0.0);
        assert_approx(success(&j, k), 0.0);
        assert_approx(judged_at(&j, k), 0.0);
    }
}

#[test]
fn no_relevant_in_qrels_gives_zero_not_nan() {
    let j = [query(&[Some(0), None], &[0])];
    assert_approx(recall(&j, 10), 0.0);
    assert_approx(map(&j, 10), 0.0);
    assert_approx(ndcg(&j, 10), 0.0);
}

#[test]
fn no_queries_gives_zero_not_nan() {
    let j: [Judged; 0] = [];
    assert_approx(precision(&j, 10, 1), 0.0);
    assert_approx(recall(&j, 10), 0.0);
    assert_approx(mrr(&j, 10), 0.0);
    assert_approx(map(&j, 10), 0.0);
    assert_approx(ndcg(&j, 10), 0.0);
    assert_approx(success(&j, 10), 0.0);
    assert_approx(judged_at(&j, 10), 0.0);
}

#[test]
fn metrics_average_over_queries() {
    let j = [graded(), late()];
    assert_approx(mrr(&j, 10), (1.0 + 1.0 / 3.0) / 2.0);
    assert_approx(success(&j, 2), (1.0 + 0.0) / 2.0);
    assert_approx(recall(&j, 10), (1.0 + 1.0 / 2.0) / 2.0);
    assert_approx(precision(&j, 10, 1), (3.0 / 10.0 + 1.0 / 10.0) / 2.0);
    assert_approx(
        map(&j, 10),
        ((1.0 + 2.0 / 4.0 + 3.0 / 5.0) / 3.0 + (1.0 / 3.0) / 2.0) / 2.0,
    );
    assert_approx(judged_at(&j, 3), (2.0 / 3.0 + 2.0 / 3.0) / 2.0);
}

#[test]
fn r_precision_is_precision_at_number_of_relevant() {
    assert_approx(r_precision(&[graded()]), 1.0 / 3.0);
    assert_approx(r_precision(&[late()]), 0.0);
    assert_approx(
        r_precision(&[query(&[Some(1), Some(2)], &[2, 1, 1])]),
        2.0 / 3.0,
    );
}

#[test]
fn err_uses_gain_over_max_grade_four_and_stops_at_satisfaction() {
    let j = [graded()];
    assert_approx(err(&j, 1), 7.0 / 16.0);
    assert_approx(
        err(&j, 5),
        7.0 / 16.0
            + (1.0 / 4.0) * (1.0 / 16.0) * (9.0 / 16.0)
            + (1.0 / 5.0) * (3.0 / 16.0) * (9.0 / 16.0) * (15.0 / 16.0),
    );
    assert_approx(err(&j, 10), err(&j, 5));
    assert_approx(err(&[late()], 2), 0.0);
}

#[test]
fn bpref_counts_judged_non_relevant_above_and_ignores_unjudged() {
    assert_approx(bpref(&[graded()]), (1.0 + 0.0 + 0.0) / 3.0);
    assert_approx(bpref(&[query(&[None, Some(2)], &[2, 1])]), 1.0 / 2.0);
    assert_approx(
        bpref(&[query(
            &[Some(0), Some(1), Some(0), Some(2)],
            &[2, 1, 0, 0, 0],
        )]),
        ((1.0 - 1.0 / 2.0) + (1.0 - 2.0 / 2.0)) / 2.0,
    );
}

#[test]
fn extra_metrics_are_zero_for_empty_runs_and_no_queries() {
    let j = [query(&[], &[2, 1])];
    assert_approx(r_precision(&j), 0.0);
    assert_approx(err(&j, 10), 0.0);
    assert_approx(bpref(&j), 0.0);

    let none: [Judged; 0] = [];
    assert_approx(r_precision(&none), 0.0);
    assert_approx(err(&none, 10), 0.0);
    assert_approx(bpref(&none), 0.0);
}

#[test]
fn extra_metrics_average_over_queries() {
    let j = [graded(), late()];
    assert_approx(r_precision(&j), (1.0 / 3.0 + 0.0) / 2.0);
    assert_approx(err(&j, 1), (7.0 / 16.0 + 0.0) / 2.0);
    assert_approx(bpref(&j), (1.0 / 3.0 + 1.0 / 2.0) / 2.0);
}

#[test]
fn bpref_without_judged_non_relevant_counts_every_relevant_fully() {
    assert_approx(bpref(&[late()]), 1.0 / 2.0);
}
