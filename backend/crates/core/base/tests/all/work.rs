//! Tests for work metering (crates/core/src/work.rs)

use std::collections::HashSet;

use prieco_core_base::work::{self, WORK_KINDS, Work, WorkMeter};

#[test]
fn work_all_has_every_kind_once_in_index_order() {
    assert_eq!(Work::ALL.len(), WORK_KINDS);
    for (i, kind) in Work::ALL.iter().enumerate() {
        assert_eq!(*kind as usize, i, "{:?}", kind);
    }
}

#[test]
fn work_keys_are_unique_and_tsv_safe() {
    let keys: HashSet<&str> = Work::ALL.iter().map(|w| w.key()).collect();
    assert_eq!(keys.len(), WORK_KINDS);
    for kind in Work::ALL {
        let key = kind.key();
        assert!(!key.is_empty());
        assert!(!key.contains(char::is_whitespace), "{:?}", kind);
        assert_ne!(key, "qid");
    }
}

#[test]
fn meter_starts_at_zero() {
    let meter = WorkMeter::default();
    assert_eq!(meter.snapshot(), [0; WORK_KINDS]);
}

#[test]
fn add_only_touches_its_counter() {
    let meter = WorkMeter::default();
    meter.add(Work::RerankTokens, 512);
    meter.add(Work::RerankTokens, 256);
    let snap = meter.snapshot();
    for kind in Work::ALL {
        let expected = if kind == Work::RerankTokens { 768 } else { 0 };
        assert_eq!(snap[kind as usize], expected, "{:?}", kind);
    }
}

#[test]
fn add_without_meter_is_noop() {
    work::add(None, Work::GpuNs, 1_000);
    assert!(work::span(None).is_none());
}

#[test]
fn span_counts_cpu_time_of_busy_thread() {
    let meter = WorkMeter::default();
    {
        let _span = meter.span();
        let mut x: u64 = 1;
        for i in 0..20_000_000u64 {
            x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(i));
        }
        std::hint::black_box(x);
    }
    assert!(meter.snapshot()[Work::CpuNs as usize] > 0);
}

#[test]
fn span_does_not_count_sleep_as_cpu() {
    let meter = WorkMeter::default();
    {
        let _span = meter.span();
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert!(meter.snapshot()[Work::CpuNs as usize] < 100_000_000);
}

#[test]
fn span_on_other_thread_does_not_see_this_threads_work() {
    let meter = WorkMeter::default();
    std::thread::scope(|s| {
        s.spawn(|| {
            let _span = meter.span();
            std::thread::sleep(std::time::Duration::from_millis(100));
        });
        let mut x: u64 = 1;
        for i in 0..50_000_000u64 {
            x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(i));
        }
        std::hint::black_box(x);
    });
    assert!(meter.snapshot()[Work::CpuNs as usize] < 20_000_000);
}
