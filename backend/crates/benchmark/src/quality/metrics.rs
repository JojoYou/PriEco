//! # Metrics
//!
//! Scores of [Judged] queries.

use super::Judged;

/// Mean nDCG@k over queries, linear gain like 'trec_eval'.
pub fn ndcg(judged: &[Judged], k: usize) -> f64 {
    let dcg = |grades: &mut dyn Iterator<Item = u8>| -> f64 {
        grades
            .take(k)
            .enumerate()
            .map(|(i, g)| g as f64 / (i as f64 + 2.0).log2())
            .sum()
    };
    mean(judged, |j| {
        let ideal = dcg(&mut j.ideal.iter().copied());
        if ideal == 0.0 {
            return 0.0;
        }
        dcg(&mut j.ranked.iter().map(|g| g.unwrap_or(0))) / ideal
    })
}

/// Mean reciprocal rank of the first relevant result in the top k.
pub fn mrr(judged: &[Judged], k: usize) -> f64 {
    mean(judged, |j| {
        j.ranked
            .iter()
            .take(k)
            .position(|g| g.is_some_and(|g| g >= 1))
            .map_or(0.0, |i| 1.0 / (i as f64 + 1.0))
    })
}

/// Mean share of relevant documents found in the top k.
pub fn recall(judged: &[Judged], k: usize) -> f64 {
    mean(judged, |j| {
        let found = j
            .ranked
            .iter()
            .take(k)
            .filter(|g| g.is_some_and(|g| g >= 1))
            .count();
        found as f64 / j.relevant as f64
    })
}

/* Helper functions */
fn mean(judged: &[Judged], score: impl Fn(&Judged) -> f64) -> f64 {
    if judged.is_empty() {
        return 0.0;
    }
    judged.iter().map(score).sum::<f64>() / judged.len() as f64
}
