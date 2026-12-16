//! # Work metering
//!
//! Counts the work one search does, can be compared on a busy server.
//!
//! ## Architecture
//!
//! 1. [**WorkMeter**:][WorkMeter] Counters of one `PriecoIndex`, only benchmark indexes have one.
//! 2. [**WorkSpan**:][WorkSpan] Adds what the current thread did between start and drop.
//!     * CPU time, storage reads and major page faults from Linux per thread counters.
//!     * Allocations from [CountingAlloc].
//!     * Never held across an `.await` or around rayon calls, the thread may run other work there.
//!     * Nested spans on one thread count once, only the outer one measures.
//! 3. [**add()**:][add] Counted amounts: GPU time, tokens, vectors and bytes.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-01
//! * Last Modified: 2026-12-16
//!
//! ## Planned Improvements
//!
//! - [ ] CPU instructions from perf counters

/*
  Import system libraries
*/
use std::{
    alloc::{GlobalAlloc, Layout},
    cell::Cell,
    fs::File,
    io::Read,
    sync::atomic::{AtomicU64, Ordering},
};

/*
  Constants
*/
/// Number of [Work] kinds.
pub const WORK_KINDS: usize = 17;

/*
  Structures
*/
/// Kind of counted work.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Work {
    /// CPU time of measured threads, ns.
    CpuNs,
    /// Bytes read from storage, page cache hits are not counted.
    ReadBytes,
    /// Page faults that read from storage.
    MajorFaults,
    /// Bytes allocated.
    AllocBytes,
    /// Number of allocations.
    Allocs,
    /// Wall time of GPU calls, ns, may include other GPU work running at the same time.
    GpuNs,
    /// Tokens of the query embedder.
    EmbedTokens,
    /// Tokens of the reranker, padding included.
    RerankTokens,
    /// Vectors scored in IVF buckets.
    IvfVectors,
    /// Compressed IVF bucket bytes read.
    IvfBytes,
    /// Compressed meta bytes read.
    MetaBytes,
    /// Wall time of the whole search, ns.
    TotalNs,
    /// Wall time of the direct lookup, ns.
    DirNs,
    /// Wall time of the full text search, ns.
    FtsNs,
    /// Wall time of the vector search, ns.
    IvfNs,
    /// Wall time of fetching meta of found results, ns.
    FetchNs,
    /// Wall time of the reranker, ns.
    RerankNs,
}

impl Work {
    /// All kinds, in column order.
    pub const ALL: [Work; WORK_KINDS] = [
        Work::CpuNs,
        Work::ReadBytes,
        Work::MajorFaults,
        Work::AllocBytes,
        Work::Allocs,
        Work::GpuNs,
        Work::EmbedTokens,
        Work::RerankTokens,
        Work::IvfVectors,
        Work::IvfBytes,
        Work::MetaBytes,
        Work::TotalNs,
        Work::DirNs,
        Work::FtsNs,
        Work::IvfNs,
        Work::FetchNs,
        Work::RerankNs,
    ];

    /// Column name.
    pub fn key(self) -> &'static str {
        match self {
            Work::CpuNs => "cpu_ns",
            Work::ReadBytes => "read_bytes",
            Work::MajorFaults => "major_faults",
            Work::AllocBytes => "alloc_bytes",
            Work::Allocs => "allocs",
            Work::GpuNs => "gpu_ns",
            Work::EmbedTokens => "embed_tokens",
            Work::RerankTokens => "rerank_tokens",
            Work::IvfVectors => "ivf_vectors",
            Work::IvfBytes => "ivf_bytes",
            Work::MetaBytes => "meta_bytes",
            Work::TotalNs => "total_ns",
            Work::DirNs => "dir_ns",
            Work::FtsNs => "fts_ns",
            Work::IvfNs => "ivf_ns",
            Work::FetchNs => "fetch_ns",
            Work::RerankNs => "rerank_ns",
        }
    }
}

/// Work counters of one index.
#[derive(Default)]
pub struct WorkMeter {
    /// One counter per [Work], indexed by its position in [Work::ALL].
    counters: [AtomicU64; WORK_KINDS],
}

impl WorkMeter {
    /// Adds `amount` of `work`.
    pub fn add(&self, work: Work, amount: u64) {
        self.counters[work as usize].fetch_add(amount, Ordering::Relaxed);
    }

    /// Current totals, in [Work::ALL] order.
    pub fn snapshot(&self) -> [u64; WORK_KINDS] {
        std::array::from_fn(|i| self.counters[i].load(Ordering::Relaxed))
    }

    /// Starts measuring the current thread, does nothing inside another span of this thread.
    pub fn span(&self) -> WorkSpan<'_> {
        let outer = !SPAN_ACTIVE
            .try_with(|active| active.replace(true))
            .unwrap_or(true);
        WorkSpan {
            meter: self,
            start: outer.then(ThreadSample::start),
        }
    }
}

/// Adds `amount` of `work` when there is a meter.
pub fn add(meter: Option<&WorkMeter>, work: Work, amount: u64) {
    if let Some(meter) = meter {
        meter.add(work, amount);
    }
}

/// [WorkMeter::span] when there is a meter.
pub fn span(meter: Option<&WorkMeter>) -> Option<WorkSpan<'_>> {
    meter.map(WorkMeter::span)
}

/// Measures the current thread from creation until drop.
pub struct WorkSpan<'a> {
    /// Where the work is added.
    meter: &'a WorkMeter,
    /// Thread counters at start, `None` for a nested span.
    start: Option<ThreadSample>,
}

impl Drop for WorkSpan<'_> {
    fn drop(&mut self) {
        let Some(start) = &self.start else {
            return;
        };
        let end = ThreadSample::finish();
        let pairs = [
            (Work::CpuNs, end.cpu_ns, start.cpu_ns),
            (Work::ReadBytes, end.read_bytes, start.read_bytes),
            (Work::MajorFaults, end.major_faults, start.major_faults),
            (Work::AllocBytes, end.alloc_bytes, start.alloc_bytes),
            (Work::Allocs, end.allocs, start.allocs),
        ];
        for (work, end, start) in pairs {
            self.meter.add(work, end.saturating_sub(start));
        }
        let _ = SPAN_ACTIVE.try_with(|active| active.set(false));
    }
}

/// Per thread counters at one moment.
struct ThreadSample {
    /// Thread CPU time, ns.
    cpu_ns: u64,
    /// Storage bytes read by the thread.
    read_bytes: u64,
    /// Major page faults of the thread.
    major_faults: u64,
    /// Bytes allocated by the thread.
    alloc_bytes: u64,
    /// Allocations of the thread.
    allocs: u64,
}

impl ThreadSample {
    /// Sample at span start, CPU time last so sampling isn't counted.
    fn start() -> Self {
        let read_bytes = thread_read_bytes();
        let major_faults = thread_major_faults();
        let (alloc_bytes, allocs) = thread_allocs();
        let cpu_ns = thread_cpu_ns();
        Self {
            cpu_ns,
            read_bytes,
            major_faults,
            alloc_bytes,
            allocs,
        }
    }

    /// Sample at span end, CPU time first so sampling isn't counted.
    fn finish() -> Self {
        let cpu_ns = thread_cpu_ns();
        let (alloc_bytes, allocs) = thread_allocs();
        let major_faults = thread_major_faults();
        let read_bytes = thread_read_bytes();
        Self {
            cpu_ns,
            read_bytes,
            major_faults,
            alloc_bytes,
            allocs,
        }
    }
}

/// CPU time of the current thread, ns.
fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) } != 0 {
        return 0;
    }
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// Major page faults of the current thread.
fn thread_major_faults() -> u64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_THREAD, &mut usage) } != 0 {
        return 0;
    }
    usage.ru_majflt as u64
}

/// Storage bytes read by the current thread, from '/proc/thread-self/io'.
fn thread_read_bytes() -> u64 {
    let mut buf = [0u8; 512];
    let Ok(mut file) = File::open("/proc/thread-self/io") else {
        return 0;
    };
    let Ok(len) = file.read(&mut buf) else {
        return 0;
    };
    std::str::from_utf8(&buf[..len])
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix("read_bytes:"))
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0)
}

/*
  Allocation counting
*/
thread_local! {
    /// A [WorkSpan] is measuring this thread.
    static SPAN_ACTIVE: Cell<bool> = const { Cell::new(false) };
    /// Bytes allocated by this thread.
    static ALLOC_BYTES: Cell<u64> = const { Cell::new(0) };
    /// Allocations of this thread.
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

/// (bytes, allocations) of the current thread so far.
fn thread_allocs() -> (u64, u64) {
    (
        ALLOC_BYTES.try_with(Cell::get).unwrap_or(0),
        ALLOCS.try_with(Cell::get).unwrap_or(0),
    )
}

/// Counts one allocation of `size` bytes on the current thread.
fn note_alloc(size: usize) {
    let _ = ALLOC_BYTES.try_with(|bytes| bytes.set(bytes.get().wrapping_add(size as u64)));
    let _ = ALLOCS.try_with(|count| count.set(count.get().wrapping_add(1)));
}

/// Global allocator wrapper that counts allocations per thread for [WorkSpan].
pub struct CountingAlloc<A>(pub A);

unsafe impl<A: GlobalAlloc> GlobalAlloc for CountingAlloc<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note_alloc(layout.size());
        unsafe { self.0.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note_alloc(layout.size());
        unsafe { self.0.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { self.0.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note_alloc(new_size);
        unsafe { self.0.realloc(ptr, layout, new_size) }
    }
}
