//! Tests for work metering (crates/core/base/src/work.rs)

use std::{
    alloc::{GlobalAlloc, Layout, System},
    collections::HashSet,
    sync::Barrier,
};

use prieco_core_base::work::{self, CountingAlloc, WORK_KINDS, Work, WorkMeter};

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
fn add_and_span_with_some_meter_record_work() {
    let meter = WorkMeter::default();
    work::add(Some(&meter), Work::EmbedTokens, 42);
    {
        let span = work::span(Some(&meter));
        assert!(span.is_some());
        let mut x: u64 = 1;
        for i in 0..5_000_000u64 {
            x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(i));
        }
        std::hint::black_box(x);
    }
    let snap = meter.snapshot();
    assert_eq!(snap[Work::EmbedTokens as usize], 42);
    assert!(snap[Work::CpuNs as usize] > 0);
}

#[test]
fn concurrent_meter_add_sums_exact_total() {
    let meter = WorkMeter::default();
    let threads = 8u64;
    let iters = 1_000u64;
    let barrier = Barrier::new(threads as usize);

    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                barrier.wait();
                for _ in 0..iters {
                    meter.add(Work::IvfVectors, 3);
                    meter.add(Work::MetaBytes, 7);
                }
            });
        }
    });

    let snap = meter.snapshot();
    assert_eq!(snap[Work::IvfVectors as usize], threads * iters * 3);
    assert_eq!(snap[Work::MetaBytes as usize], threads * iters * 7);
}

#[test]
fn counting_alloc_records_alloc_zeroed_realloc_and_ignores_dealloc() {
    const ALLOC: CountingAlloc<System> = CountingAlloc(System);
    let meter = WorkMeter::default();

    {
        let _span = meter.span();
        unsafe {
            let l1 = Layout::from_size_align(64, 8).unwrap();
            let p1 = ALLOC.alloc(l1);
            assert!(!p1.is_null());

            let l2 = Layout::from_size_align(128, 16).unwrap();
            let p2 = ALLOC.alloc_zeroed(l2);
            assert!(!p2.is_null());
            assert_eq!(std::slice::from_raw_parts(p2, 128), &[0u8; 128]);

            let p1_grown = ALLOC.realloc(p1, l1, 256);
            assert!(!p1_grown.is_null());
            let l1_grown = Layout::from_size_align(256, 8).unwrap();

            ALLOC.dealloc(p1_grown, l1_grown);
            ALLOC.dealloc(p2, l2);
        }
    }

    let snap = meter.snapshot();
    assert_eq!(snap[Work::Allocs as usize], 3);
    assert_eq!(snap[Work::AllocBytes as usize], 64 + 128 + 256);
}

#[test]
fn counting_alloc_is_isolated_per_thread() {
    const ALLOC: CountingAlloc<System> = CountingAlloc(System);
    let meter = WorkMeter::default();
    let started = Barrier::new(2);
    let done_alloc = Barrier::new(2);

    std::thread::scope(|s| {
        s.spawn(|| {
            started.wait();
            unsafe {
                let layout = Layout::from_size_align(1024, 8).unwrap();
                for _ in 0..10 {
                    let p = ALLOC.alloc(layout);
                    assert!(!p.is_null());
                    ALLOC.dealloc(p, layout);
                }
            }
            done_alloc.wait();
        });

        let _span = meter.span();
        started.wait();
        done_alloc.wait();
    });

    let snap = meter.snapshot();
    assert_eq!(snap[Work::Allocs as usize], 0);
    assert_eq!(snap[Work::AllocBytes as usize], 0);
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
    let span_started = Barrier::new(2);
    let busy_finished = Barrier::new(2);

    std::thread::scope(|s| {
        s.spawn(|| {
            let _span = meter.span();
            span_started.wait();
            busy_finished.wait();
        });

        span_started.wait();
        let mut x: u64 = 1;
        for i in 0..50_000_000u64 {
            x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(i));
        }
        std::hint::black_box(x);
        busy_finished.wait();
    });
    assert!(meter.snapshot()[Work::CpuNs as usize] < 20_000_000);
}

fn burn_cpu() {
    let mut x: u64 = 1;
    for i in 0..20_000_000u64 {
        x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(i));
    }
    std::hint::black_box(x);
}

#[test]
fn nested_span_on_same_thread_counts_once() {
    let outer = WorkMeter::default();
    let inner = WorkMeter::default();
    {
        let _outer = outer.span();
        let _inner = inner.span();
        burn_cpu();
    }
    assert!(outer.snapshot()[Work::CpuNs as usize] > 0);
    assert_eq!(inner.snapshot(), [0; WORK_KINDS]);
}

#[test]
fn span_after_finished_span_measures_again() {
    let meter = WorkMeter::default();
    {
        let _first = meter.span();
    }
    let before = meter.snapshot()[Work::CpuNs as usize];
    {
        let _second = meter.span();
        burn_cpu();
    }
    assert!(meter.snapshot()[Work::CpuNs as usize] > before);
}
