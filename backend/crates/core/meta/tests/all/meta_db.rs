//! Tests for load_meta_db and load_meta_ks in prieco_core_meta::meta.

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use prieco_core_meta::{load_meta_db, load_meta_ks};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TmpDir(PathBuf);

impl TmpDir {
    fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "prieco_meta_test_{}_{}_{}",
            std::process::id(),
            tag,
            n
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path_str(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn meta_ks_crud_and_prefix_scan() {
    let dir = TmpDir::new("crud");
    let db = load_meta_db(&dir.path_str());
    let ks = load_meta_ks(&db);

    assert!(ks.get(b"missing").unwrap().is_none());

    ks.insert(b"doc:1", b"alpha").unwrap();
    ks.insert(b"doc:2", b"beta").unwrap();
    ks.insert(b"other:1", b"gamma").unwrap();

    assert_eq!(ks.get(b"doc:1").unwrap().as_deref(), Some(&b"alpha"[..]));

    // Overwrite
    ks.insert(b"doc:1", b"alpha-v2").unwrap();
    assert_eq!(ks.get(b"doc:1").unwrap().as_deref(), Some(&b"alpha-v2"[..]));

    // Prefix scan returns only matching keys
    let mut matched: Vec<(Vec<u8>, Vec<u8>)> = ks
        .prefix(b"doc:")
        .map(|guard| {
            let (k, v) = guard.into_inner().unwrap();
            (k.to_vec(), v.to_vec())
        })
        .collect();
    matched.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        matched,
        vec![
            (b"doc:1".to_vec(), b"alpha-v2".to_vec()),
            (b"doc:2".to_vec(), b"beta".to_vec()),
        ]
    );

    // Delete
    ks.remove(b"doc:2").unwrap();
    assert!(ks.get(b"doc:2").unwrap().is_none());
    assert_eq!(ks.prefix(b"doc:").count(), 1);
}

#[test]
fn meta_ks_persists_across_reopen_with_zstd_payload() {
    let dir = TmpDir::new("persist");
    let db_path = dir.path_str();

    let key = 42u64.to_be_bytes();
    let payload = br#"{"url":"https://example.com","title":"Example"}"#.repeat(20);
    let compressed = zstd::bulk::compress(&payload, 3).unwrap();

    {
        let db = load_meta_db(&db_path);
        let ks = load_meta_ks(&db);
        ks.insert(key, &compressed).unwrap();
        db.persist(fjall::PersistMode::SyncAll).unwrap();
    }

    {
        let db = load_meta_db(&db_path);
        let ks = load_meta_ks(&db);
        let stored = ks.get(key).unwrap().expect("persisted record missing");
        let decompressed = zstd::stream::decode_all(&stored[..]).unwrap();
        assert_eq!(decompressed, payload);
    }
}
