//! # PriEco Core Meta
//!
//! Page storage.
//!
//! * [meta] - Meta and blob storage.
//! * [decode] - Reads a blob as text or html.

pub mod decode;
pub mod meta;

pub use meta::*;
