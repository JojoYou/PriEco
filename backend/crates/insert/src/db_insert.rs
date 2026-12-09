//! # Index Inserter
//!
//! Inserts crawled pages from '.zip' files in [INSERTER_IMPORT_DIR] to [PRIECO_INDEX].
//! Writing is in [prieco_core_index::ingest].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-03-05
//! * Last Modified: 2026-12-09

/*
  Import system libraries
*/
use std::error::Error;

/*
  Import own libraries
*/
use prieco_core_index::{INSERTER_IMPORT_DIR, PRIECO_INDEX, TANTIVY_WRITER, ingest::run_in};

/// Inserts files from [INSERTER_IMPORT_DIR] to the main [PRIECO_INDEX].
///
/// Calls [run_in] with global index and [TANTIVY_WRITER].
///
/// # Arguments
///
/// None
///
/// # Returns
///
/// A `Result` of the insertion.
///
/// # Errors
///
/// Same as [run_in].
///
/// # Panics
///
/// Same as [run_in].
pub fn run() -> Result<(), Box<dyn Error + Send + Sync>> {
    run_in(INSERTER_IMPORT_DIR, &PRIECO_INDEX, &TANTIVY_WRITER)
}
