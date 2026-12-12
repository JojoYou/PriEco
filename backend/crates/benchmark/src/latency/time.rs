//! # Time
//!
//! Stage times of 'work_<set>.tsv'.

/// Stage columns of 'work_<set>.tsv' with their names, end to end first.
pub const STAGES: [(&str, &str); 6] = [
    ("total_ns", "End to end"),
    ("dir_ns", "Direct lookup"),
    ("fts_ns", "Full text"),
    ("ivf_ns", "Vector"),
    ("fetch_ns", "Fetch"),
    ("rerank_ns", "Rerank"),
];

/// Mean of values, 0 when empty.
pub fn average(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f64>() / values.len() as f64
}

/// Nearest-rank percentile of sorted values, 0 when empty.
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}
