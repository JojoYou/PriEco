//! # PageRank
//!
//! Reads PageRank scores computed by the pagerank crate, from memory mapped files.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-09

/*
  Import system libraries
*/
use std::{fs::File, sync::Arc};

/*
  Import external libraries
*/
use memmap2::{Mmap, MmapOptions};
use once_cell::sync::Lazy;
use parking_lot::RwLock;

/*
  Import own libraries
*/
use prieco_core_base::{FINAL_SCORES, ID_MAP_FILE, normalize_url, url_to_id};

/*
  PageRank
*/
/// PageRank scores, `None` when files are missing. Can be swapped at runtime.
pub static PAGERANK: Lazy<RwLock<Option<Arc<PageRank>>>> =
    Lazy::new(|| RwLock::new(PageRank::open(ID_MAP_FILE, FINAL_SCORES).ok().map(Arc::new)));

/// Memory mapped PageRank files.
///
/// * [prieco_core_base::ID_MAP_FILE] - Sorted (url id, node id) pairs.
/// * [prieco_core_base::FINAL_SCORES] - f32 score per node id.
pub struct PageRank {
    /// Keeps id map mapped.
    _id_mmap: Mmap,
    /// Start of id map.
    ptr: *const (u64, u64),
    /// Number of pairs.
    len: usize,
    /// Keeps scores mapped.
    _scores_mmap: Mmap,
    /// Start of scores.
    scores_ptr: *const f32,
}

unsafe impl Send for PageRank {}
unsafe impl Sync for PageRank {}

impl PageRank {
    /// Maps both files.
    ///
    /// # Errors
    ///
    /// If a file can't be opened or mapped.
    pub fn open(id_map_path: &str, scores_path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let id_file = File::open(id_map_path)?;
        let id_mmap = unsafe { MmapOptions::new().map(&id_file)? };
        id_mmap.advise(memmap2::Advice::Random)?;

        let len = id_mmap.len() / 16;
        let ptr = id_mmap.as_ptr() as *const (u64, u64);

        let scores_file = File::open(scores_path)?;
        let scores_mmap = unsafe { MmapOptions::new().map(&scores_file)? };
        scores_mmap.advise(memmap2::Advice::Random)?;

        let scores_ptr = scores_mmap.as_ptr() as *const f32;

        Ok(Self {
            _id_mmap: id_mmap,
            ptr,
            len,
            _scores_mmap: scores_mmap,
            scores_ptr,
        })
    }

    /// All (url id, node id) pairs.
    pub fn pairs(&self) -> &[(u64, u64)] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// Node id of url id, binary search.
    pub fn lookup(&self, hash: u64) -> Option<u64> {
        let pairs = self.pairs();
        pairs
            .binary_search_by_key(&hash, |&(h, _)| h)
            .ok()
            .map(|i| pairs[i].1)
    }

    /// PageRank of URL, normalized by [prieco_core_base::normalize_url]. 0 when unknown.
    pub fn get_score(&self, url: &str) -> f32 {
        let hash = url_to_id(&normalize_url(url.trim()));
        let node_id = match self.lookup(hash) {
            Some(id) => id,
            None => return 0.0,
        };

        unsafe { *self.scores_ptr.add(node_id as usize) }
    }
}
