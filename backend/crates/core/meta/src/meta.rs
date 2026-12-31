//! # Meta and blob storage
//!
//! [PRIECO_META] meta storage and [PRIECO_BLOBS] blob storage, both Fjall.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-31

/*
  Import system libraries
*/
use std::path::Path;
use std::sync::Arc;

/*
  Import external libraries
*/
use fjall::config::CompressionPolicy;
use fjall::{
    CompressionType, Database as FJALL_DATABASE, Keyspace, KeyspaceCreateOptions,
    KvSeparationOptions,
};
use once_cell::sync::Lazy;
use zstd::dict::DecoderDictionary;

/*
  Import own libraries
*/
use prieco_core_base::{PRIECO_CONFIG, ZSTD_DICT, get_datetime};

/*
  Meta and blob storage
*/
/// zstd dictionary for [WebDocument][prieco_core_base::WebDocument] compression.
///
/// Path is `PRIECO_ZSTD_DICT` or [prieco_core_base::ZSTD_DICT]. `None` uses plain zstd.
pub static META_DICTIONARY: Lazy<Option<Vec<u8>>> = Lazy::new(|| {
    let path = std::env::var("PRIECO_ZSTD_DICT").unwrap_or_else(|_| ZSTD_DICT.to_string());

    match std::fs::read(&path) {
        Ok(bytes) => {
            println!("Loaded ZSTD dictionary from {}", path);
            Some(bytes)
        }
        Err(_) => {
            eprintln!(
                "{} Warning: ZSTD dictionary not found. Proceeding with standard compression.",
                get_datetime()
            );
            None
        }
    }
});

/// Prepared decoder of [META_DICTIONARY].
pub static META_DECODER: Lazy<Option<DecoderDictionary<'static>>> = Lazy::new(|| {
    META_DICTIONARY
        .as_ref()
        .map(|dict_bytes| DecoderDictionary::copy(dict_bytes))
});

/// Directory with '.tar.gz' files for [blob storage][PRIECO_BLOBS].
///
/// Path is `PRIECO_BLOB_IMPORT` or '/mnt/hdd/imp_blob/'.
pub static BLOB_IMPORT_DIR: Lazy<String> = Lazy::new(|| {
    std::env::var("PRIECO_BLOB_IMPORT").unwrap_or_else(|_| String::from("/mnt/hdd/imp_blob/"))
});

/// Fjall database with result meta data and small site data.
pub struct PriecoMetaStorage {
    // Meta data: Titles, Descriptions, URLs...
    /// Database.
    pub meta_db: FJALL_DATABASE,
    /// Page id → zstd [WebDocument][prieco_core_base::WebDocument].
    pub meta_ks: Keyspace,

    // Goggles
    /// Goggles.
    pub goggles_ks: Keyspace,

    // Widgets
    /// Widget caches.
    pub widgets_ks: Keyspace,

    // Analytics
    /// Analytics counters, see AnalyticsDb.
    pub analytics_ks: Keyspace,

    // API
    /// API keys and usage.
    pub api_ks: Keyspace,
}

/// Fjall database with compressed page text and links.
pub struct PriecoBlobStorage {
    // Blob storage: Compressed web page data
    /// Database.
    pub blob_db: FJALL_DATABASE,
    /// Blob id → blob, see [prieco_blob](../prieco_blob/index.html).
    pub blobs_ks: Keyspace,
}

/// Meta storage of this node.
pub static PRIECO_META: Lazy<Arc<PriecoMetaStorage>> = Lazy::new(|| {
    let meta_db = load_meta_db(&PRIECO_CONFIG.meta_path);
    let meta_ks = load_meta_ks(&meta_db);

    let goggles_opts = KeyspaceCreateOptions::default()
        .data_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4))
        .index_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4));
    let goggles_ks = meta_db.keyspace("goggles", || goggles_opts).unwrap();

    let widgets_opts = KeyspaceCreateOptions::default()
        .data_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4))
        .index_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4));
    let widgets_ks = meta_db.keyspace("widgets", || widgets_opts).unwrap();

    let analytics_opts = KeyspaceCreateOptions::default()
        .data_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4))
        .index_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4));
    let analytics_ks = meta_db.keyspace("analytics", || analytics_opts).unwrap();

    let api_opts = KeyspaceCreateOptions::default()
        .data_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4))
        .index_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4));
    let api_ks = meta_db.keyspace("api", || api_opts).unwrap();

    Arc::new(PriecoMetaStorage {
        meta_db,
        meta_ks,

        goggles_ks,

        widgets_ks,

        analytics_ks,

        api_ks,
    })
});

/// Opens or creates the Fjall database that holds result meta data.
///
/// Shared by [PRIECO_META] and PriecoIndex::open.
///
/// # Arguments
///
/// * `path` - Directory of the database.
///
/// # Returns
///
/// Opened database.
///
/// # Panics
///
/// If the database can't be opened. Start-up only.
pub fn load_meta_db(path: &str) -> FJALL_DATABASE {
    FJALL_DATABASE::builder(Path::new(path))
        .worker_threads(4)
        .cache_size(2 * 1024 * 1024 * 1024)
        .open()
        .expect("Failed to open Meta Fjall DB")
}

/// Opens or creates the `meta` keyspace with one [WebDocument][prieco_core_base::WebDocument] per id.
///
/// Data blocks aren't compressed, documents are already zstd compressed.
///
/// # Arguments
///
/// * `meta_db` - Database from [load_meta_db].
///
/// # Returns
///
/// The `meta` keyspace.
///
/// # Panics
///
/// If the keyspace can't be opened. Start-up only.
pub fn load_meta_ks(meta_db: &FJALL_DATABASE) -> Keyspace {
    let meta_opts = KeyspaceCreateOptions::default()
        .data_block_compression_policy(CompressionPolicy::disabled())
        .index_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4));

    meta_db
        .keyspace("meta", || meta_opts)
        .expect("Failed to open Meta keyspace")
}

/// Blob storage of this node. Large values are stored apart from the tree.
pub static PRIECO_BLOBS: Lazy<Arc<PriecoBlobStorage>> = Lazy::new(|| {
    let blob_db = FJALL_DATABASE::builder(Path::new(&PRIECO_CONFIG.blob_path))
        .worker_threads(2)
        .cache_size(1024 * 1024 * 1024)
        .open()
        .expect("Failed to open Blob Fjall DB");

    let blob_opts = KeyspaceCreateOptions::default()
        .max_memtable_size(2048 * 1024 * 1024)
        .data_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4))
        .index_block_compression_policy(CompressionPolicy::all(CompressionType::Lz4))
        .with_kv_separation(Some(KvSeparationOptions {
            compression: CompressionType::None,
            file_target_size: 2048 * 1024 * 1024,
            separation_threshold: 100,
            staleness_threshold: 0.9,
            age_cutoff: 0.0,
        }));

    let blobs_ks = blob_db.keyspace("blobs", || blob_opts).unwrap();

    Arc::new(PriecoBlobStorage { blob_db, blobs_ks })
});
