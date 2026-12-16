//! Tests for HyperLogLog sketch math (crates/core/analytics/src/analytics.rs)

use prieco_core_analytics::{hll_estimate, hll_insert};

fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn estimate_of(p: u32, n: u64, seed: u64) -> u64 {
    let mut regs = vec![0u8; 1 << p];
    let mut state = seed;
    for _ in 0..n {
        hll_insert(&mut regs, splitmix(&mut state));
    }
    hll_estimate(&regs)
}

#[test]
fn empty_and_invalid_sketches_are_zero() {
    assert_eq!(hll_estimate(&[]), 0);
    assert_eq!(hll_estimate(&[0]), 0);
    assert_eq!(hll_estimate(&[1, 2, 3]), 0);
    assert_eq!(hll_estimate(&vec![0u8; 1 << 14]), 0);
}

#[test]
fn same_hash_twice_counts_once() {
    let mut regs = vec![0u8; 1 << 14];
    hll_insert(&mut regs, 0xDEAD_BEEF_1234_5678);
    hll_insert(&mut regs, 0xDEAD_BEEF_1234_5678);
    assert_eq!(hll_estimate(&regs), 1);
}

#[test]
fn small_counts_are_exact() {
    for n in [1, 2, 5, 10, 50, 100] {
        assert_eq!(estimate_of(14, n, n), n, "n = {}", n);
    }
}

#[test]
fn large_counts_are_within_three_percent() {
    for n in [1_000u64, 10_000, 50_000, 100_000, 1_000_000] {
        let est = estimate_of(14, n, 42 + n) as f64;
        let err = (est - n as f64).abs() / n as f64;
        assert!(
            err < 0.03,
            "n = {}, estimate = {}, error = {:.4}",
            n,
            est,
            err
        );
    }
}

#[test]
fn country_precision_is_within_ten_percent() {
    for n in [100u64, 1_000, 10_000] {
        let est = estimate_of(10, n, 7 + n) as f64;
        let err = (est - n as f64).abs() / n as f64;
        assert!(
            err < 0.10,
            "n = {}, estimate = {}, error = {:.4}",
            n,
            est,
            err
        );
    }
}

#[test]
fn extreme_hashes_stay_in_bounds() {
    let mut regs = vec![0u8; 1 << 14];
    hll_insert(&mut regs, 0);
    hll_insert(&mut regs, u64::MAX);
    assert_eq!(regs[0], 51);
    assert_eq!(regs[(1 << 14) - 1], 1);
    assert_eq!(hll_estimate(&regs), 2);
}
