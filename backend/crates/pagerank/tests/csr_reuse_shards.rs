//! Dedicated test binary for `csr::run_with` under `REUSE_SHARDS=1`.
//!
//! Kept in its own binary so setting `REUSE_SHARDS` does not affect other test binaries.

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::{
        Once,
        atomic::{AtomicU32, Ordering},
    },
};

use prieco_pagerank::{
    compute::{zstd_reader, zstd_writer},
    nodes::csr,
};

static INIT_ENV: Once = Once::new();
static COUNTER: AtomicU32 = AtomicU32::new(0);

fn enable_reuse_shards() {
    INIT_ENV.call_once(|| {
        // SAFETY: dedicated binary where every test expects REUSE_SHARDS=1.
        unsafe {
            std::env::set_var("REUSE_SHARDS", "1");
        }
    });
}

struct Tmp(String);

impl Tmp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir()
            .join(format!(
                "prieco_pr_reuse_{}_{}_{}",
                std::process::id(),
                tag,
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ))
            .to_string_lossy()
            .into_owned();
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }

    fn p(&self, name: &str) -> String {
        format!("{}/{}", self.0, name)
    }

    fn dir(&self, name: &str) -> String {
        let d = self.p(name);
        fs::create_dir_all(&d).unwrap();
        d
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_pairs_zstd(path: &str, pairs: &[(u64, u64)]) {
    let mut enc = zstd_writer(path).unwrap();
    for &(a, b) in pairs {
        enc.write_all(&a.to_le_bytes()).unwrap();
        enc.write_all(&b.to_le_bytes()).unwrap();
    }
}

fn read_u64s(path: &str) -> Vec<u64> {
    fs::read(path)
        .unwrap()
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| u64::from_le_bytes(*c))
        .collect()
}

fn read_u64s_zstd(path: &str) -> Vec<u64> {
    let mut dec = zstd_reader(path).unwrap();
    let mut raw = Vec::new();
    dec.read_to_end(&mut raw).unwrap();
    raw.as_chunks::<8>()
        .0
        .iter()
        .map(|c| u64::from_le_bytes(*c))
        .collect()
}

fn read_u32s_zstd(path: &str) -> Vec<u32> {
    let mut dec = zstd_reader(path).unwrap();
    let mut raw = Vec::new();
    dec.read_to_end(&mut raw).unwrap();
    raw.as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect()
}

#[test]
fn reuse_shards_25_shards_with_degree_cache_exercises_multi_group_phase3a_and_3b() {
    enable_reuse_shards();
    let t = Tmp::new("25shards");
    let scratch = t.dir("scratch");
    let n = 12usize;

    // Build 25 shards (> GROUP_SIZE = 20) with overlapping destinations across shards.
    let mut all_edges: Vec<(u64, u64)> = Vec::new(); // (src, dst)
    let mut out_deg = vec![0u32; n];
    let mut in_deg = vec![0u32; n];

    for shard_idx in 0..25usize {
        let mut dst_src_pairs: Vec<(u64, u64)> = Vec::new();
        for k in 0..3usize {
            let src = ((shard_idx * 3 + k) % n) as u64;
            let dst = ((shard_idx * 5 + k * 2 + 1) % n) as u64;
            if src == dst {
                continue;
            }
            if all_edges.contains(&(src, dst)) {
                continue;
            }
            all_edges.push((src, dst));
            out_deg[src as usize] += 1;
            in_deg[dst as usize] += 1;
            dst_src_pairs.push((dst, src));
        }
        dst_src_pairs.sort_unstable();
        let shard_path = format!("{}/csr_shard_{:02}.bin.zst", scratch, shard_idx);
        write_pairs_zstd(&shard_path, &dst_src_pairs);
    }

    // Write csr_degrees.bin (out_degree followed by in_degree).
    {
        let mut f = File::create(format!("{}/csr_degrees.bin", scratch)).unwrap();
        for &v in out_deg.iter().chain(in_deg.iter()) {
            f.write_all(&v.to_le_bytes()).unwrap();
        }
    }

    let csr_off = t.p("csr_offsets.bin");
    let csr_e = t.p("csr_edges.bin.zst");
    let out_deg_path = t.p("out_degree.bin.zst");

    // Pass a nonexistent edges_sorted path to verify the cached degrees path does not open it.
    csr::run_with(
        n,
        &t.p("unused_edges_sorted.bin.zst"),
        &csr_off,
        &csr_e,
        &out_deg_path,
        &scratch,
    )
    .unwrap();

    // Compute expected offsets and CSR edge order: sorted by (dst, src), storing src.
    let mut expected_offsets = Vec::with_capacity(n + 1);
    let mut acc = 0u64;
    for &d in &in_deg {
        expected_offsets.push(acc);
        acc += d as u64 * 8;
    }
    expected_offsets.push(acc);

    let mut expected_dst_src: Vec<(u64, u64)> =
        all_edges.iter().map(|&(src, dst)| (dst, src)).collect();
    expected_dst_src.sort_unstable();
    let expected_csr_edges: Vec<u64> = expected_dst_src.into_iter().map(|(_, src)| src).collect();

    assert_eq!(read_u64s(&csr_off), expected_offsets);
    assert_eq!(read_u64s_zstd(&csr_e), expected_csr_edges);
    assert_eq!(read_u32s_zstd(&out_deg_path), out_deg);

    // All shards and intermediate group files must be cleaned up.
    let leftover: Vec<String> = fs::read_dir(&scratch)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("csr_shard_") || name.starts_with("csr_intermediate_"))
        .collect();
    assert!(leftover.is_empty(), "leftover files: {:?}", leftover);
}

#[test]
fn reuse_shards_without_degree_cache_recomputes_degrees_from_edges_sorted() {
    enable_reuse_shards();
    let t = Tmp::new("fallback_deg");
    let scratch = t.dir("scratch");
    let n = 5usize;

    // Edges (src, dst) split across 3 existing dst-sorted shards.
    let shard0 = vec![(0, 2), (1, 0)]; // (dst, src): 2->0, 0->1
    let shard1 = vec![(2, 0), (2, 1)]; // 0->2, 1->2
    let shard2 = vec![(3, 4), (4, 3)]; // 4->3, 3->4

    write_pairs_zstd(&format!("{}/csr_shard_0.bin.zst", scratch), &shard0);
    write_pairs_zstd(&format!("{}/csr_shard_1.bin.zst", scratch), &shard1);
    write_pairs_zstd(&format!("{}/csr_shard_2.bin.zst", scratch), &shard2);

    // Corresponding edges_sorted.bin.zst contains sorted (src, dst) pairs.
    let mut edges_sorted_pairs: Vec<(u64, u64)> = shard0
        .iter()
        .chain(&shard1)
        .chain(&shard2)
        .map(|&(dst, src)| (src, dst))
        .collect();
    edges_sorted_pairs.sort_unstable();
    let edges_sorted = t.p("edges_sorted.bin.zst");
    write_pairs_zstd(&edges_sorted, &edges_sorted_pairs);

    let cache_path = format!("{}/csr_degrees.bin", scratch);
    assert!(!Path::new(&cache_path).exists());

    let csr_off = t.p("csr_offsets.bin");
    let csr_e = t.p("csr_edges.bin.zst");
    let out_deg_path = t.p("out_degree.bin.zst");

    csr::run_with(n, &edges_sorted, &csr_off, &csr_e, &out_deg_path, &scratch).unwrap();

    // Expected degrees:
    // src->dst: (0,1), (0,2), (1,2), (2,0), (3,4), (4,3)
    // out_degree: [2, 1, 1, 1, 1]
    // in_degree:  [1, 1, 2, 1, 1]
    let expected_out = vec![2u32, 1, 1, 1, 1];
    let expected_in = vec![1u32, 1, 2, 1, 1];
    assert_eq!(read_u32s_zstd(&out_deg_path), expected_out);
    assert_eq!(read_u64s(&csr_off), vec![0, 8, 16, 32, 40, 48]);
    assert_eq!(read_u64s_zstd(&csr_e), vec![2, 0, 0, 1, 4, 3]);

    // Degree cache file must now be saved for future runs.
    assert!(Path::new(&cache_path).exists());
    let cache_vals: Vec<u32> = fs::read(&cache_path)
        .unwrap()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    let expected_cache: Vec<u32> = expected_out.into_iter().chain(expected_in).collect();
    assert_eq!(cache_vals, expected_cache);
}
