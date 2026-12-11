//! Dedicated binary testing PRIECO_META, PRIECO_BLOBS, META_DICTIONARY and META_DECODER.
//!
//! Uses an isolated temp directory and env vars so global Lazy statics never touch the repo.

use std::{fs, path::PathBuf};

use prieco_core_meta::{META_DECODER, META_DICTIONARY, PRIECO_BLOBS, PRIECO_META};

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn meta_blob_and_zstd_dictionary_globals_work_end_to_end() {
    let root = std::env::temp_dir().join(format!("prieco_meta_globals_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    std::env::set_current_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());

    // Train a real zstd dictionary from sample JSON-like documents.
    let samples: Vec<Vec<u8>> = (0..120)
        .map(|i| {
            format!(
                r#"{{"url":"https://example.com/page/{i}","title":"PriEco Page {i}","description":"Search engine document number {i}","lang":"en","loc":"us"}}"#
            )
            .into_bytes()
        })
        .collect();
    let dict_bytes = zstd::dict::from_samples(&samples, 8192).unwrap();
    let dict_path = root.join("trained.dict");
    fs::write(&dict_path, &dict_bytes).unwrap();

    // SAFETY: only test in this dedicated binary, set before any Lazy global initializes.
    unsafe {
        std::env::set_var("PRIECO_IP", "127.0.0.1");
        std::env::set_var("PRIECO_PORT", "8080");
        std::env::set_var("PRIECO_TANTIVY", root.join("idx/tantivy"));
        std::env::set_var("PRIECO_META", root.join("idx/meta"));
        std::env::set_var("PRIECO_VECTOR", root.join("idx/vectors"));
        std::env::set_var("PRIECO_BLOB", root.join("idx/blob"));
        std::env::set_var("PRIECO_WORKERS", "1");
        std::env::set_var("PRIECO_ZSTD_DICT", &dict_path);
    }

    // 1. META_DICTIONARY and META_DECODER load the trained dictionary and roundtrip payloads.
    let loaded_dict = META_DICTIONARY
        .as_ref()
        .expect("META_DICTIONARY should load trained dict");
    assert_eq!(loaded_dict.as_slice(), dict_bytes.as_slice());

    let decoder_dict = META_DECODER
        .as_ref()
        .expect("META_DECODER should be initialized from META_DICTIONARY");
    let sample_payload =
        br#"{"url":"https://example.com/page/999","title":"PriEco Page 999","lang":"en","loc":"us"}"#;
    let mut compressor = zstd::bulk::Compressor::with_dictionary(3, loaded_dict).unwrap();
    let compressed = compressor.compress(sample_payload).unwrap();

    let mut decompressor =
        zstd::bulk::Decompressor::with_prepared_dictionary(decoder_dict).unwrap();
    let decompressed = decompressor
        .decompress(&compressed, sample_payload.len() * 4)
        .unwrap();
    assert_eq!(decompressed.as_slice(), sample_payload);

    // 2. PRIECO_META exposes 5 independent keyspaces.
    let shared_key = b"same_key";
    PRIECO_META.meta_ks.insert(shared_key, b"meta_v").unwrap();
    PRIECO_META
        .goggles_ks
        .insert(shared_key, b"goggles_v")
        .unwrap();
    PRIECO_META
        .widgets_ks
        .insert(shared_key, b"widgets_v")
        .unwrap();
    PRIECO_META
        .analytics_ks
        .insert(shared_key, b"analytics_v")
        .unwrap();
    PRIECO_META.api_ks.insert(shared_key, b"api_v").unwrap();

    assert_eq!(
        PRIECO_META.meta_ks.get(shared_key).unwrap().as_deref(),
        Some(&b"meta_v"[..])
    );
    assert_eq!(
        PRIECO_META.goggles_ks.get(shared_key).unwrap().as_deref(),
        Some(&b"goggles_v"[..])
    );
    assert_eq!(
        PRIECO_META.widgets_ks.get(shared_key).unwrap().as_deref(),
        Some(&b"widgets_v"[..])
    );
    assert_eq!(
        PRIECO_META.analytics_ks.get(shared_key).unwrap().as_deref(),
        Some(&b"analytics_v"[..])
    );
    assert_eq!(
        PRIECO_META.api_ks.get(shared_key).unwrap().as_deref(),
        Some(&b"api_v"[..])
    );

    // Removing from one keyspace leaves the others intact.
    PRIECO_META.goggles_ks.remove(shared_key).unwrap();
    assert!(PRIECO_META.goggles_ks.get(shared_key).unwrap().is_none());
    assert_eq!(
        PRIECO_META.meta_ks.get(shared_key).unwrap().as_deref(),
        Some(&b"meta_v"[..])
    );

    // 3. PRIECO_BLOBS stores both small (<100B inline) and large (>100B KV-separated) values.
    let small_val = b"tiny blob payload";
    let large_val: Vec<u8> = (0..4096).map(|i| (i % 251) as u8).collect();
    PRIECO_BLOBS.blobs_ks.insert(b"small", small_val).unwrap();
    PRIECO_BLOBS.blobs_ks.insert(b"large", &large_val).unwrap();
    PRIECO_BLOBS
        .blob_db
        .persist(fjall::PersistMode::SyncAll)
        .unwrap();

    assert_eq!(
        PRIECO_BLOBS.blobs_ks.get(b"small").unwrap().as_deref(),
        Some(&small_val[..])
    );
    assert_eq!(
        PRIECO_BLOBS.blobs_ks.get(b"large").unwrap().as_deref(),
        Some(large_val.as_slice())
    );
}
