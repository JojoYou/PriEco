//! # PriEco Blob Storage
//!
//! Stores compressed text, tags and links of crawled pages.
//!
//! * [insert] - Imports '.tar.gz' files to blob storage.
//!
//! Reading a blob is [prieco_core_meta::decode].

pub mod insert;
pub use insert::run;
