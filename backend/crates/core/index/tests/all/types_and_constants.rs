//! Tests for constants, plain data structures and their (de)serialization in prieco_core

use prieco_core_index::{INSERTER_IMPORT_DIR, TANTIVY_HEAP_SIZE, TANTIVY_WRITER_THREADS};
use prieco_core_meta::BLOB_IMPORT_DIR;

/* ───────────────────────────── constants ───────────────────────────── */

#[test]
fn import_dirs_are_absolute() {
    assert!(BLOB_IMPORT_DIR.starts_with('/'));
    assert!(BLOB_IMPORT_DIR.ends_with('/'));
    assert!(INSERTER_IMPORT_DIR.starts_with('/'));
}

#[test]
fn tantivy_heap_is_above_tantivy_minimum() {
    // Tantivy refuses budgets below 15MB per indexing thread
    const {
        assert!(TANTIVY_WRITER_THREADS >= 1);
        assert!(TANTIVY_HEAP_SIZE / TANTIVY_WRITER_THREADS >= 15_000_000);
    }
    // ... and above 4GB per thread
    const {
        assert!(TANTIVY_HEAP_SIZE / TANTIVY_WRITER_THREADS < 4_000_000_000);
    }
}
