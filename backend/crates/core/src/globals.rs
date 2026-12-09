//! # Globals
//!
//! Types, config and HTTP clients shared by the whole project.
//!
//! ## Parts
//!
//! * **Types:** [SearchResult], [ImgResult], [WebDocument], [PriEcoConfig].
//! * **Config:** [PRIECO_CONFIG], loaded or asked for by [set_up].
//! * **HTTP:** [CLIENT], [PROXY_CLIENT], [PING_CLIENT].
//! * **Terminal:** [colors], [icons].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-09
//!
//! ## Planned Improvements
//!
//! - [ ] Move parts to their own crates, see /architecture

/*
  Import system libraries
*/
use std::sync::Arc;
use std::time::Duration as stdDuration;

/*
  Import external libraries
*/
use dashmap::DashSet;
use once_cell::sync::Lazy;
use parking_lot::{Condvar, Mutex};
use primp::redirect::Policy;
use primp::{Client as PIMP_CLIENT, Impersonate, ImpersonateOS};
use rocket::Request;
use rocket::request::{FromRequest, Outcome};
use serde::{Deserialize, Serialize};

/*
  Import own libraries
*/
use crate::{FileLocks, set_up};

/// Process wide [FileLocks].
pub static FILE_LOCKS: Lazy<Arc<FileLocks>> = Lazy::new(|| {
    Arc::new(FileLocks {
        set: Mutex::new(DashSet::new()),
        condvar: Condvar::new(),
    })
});

/// Request guard with the User-Agent header, 'unknown' when missing.
pub struct UserAgent<'r>(pub &'r str);
#[rocket::async_trait]
impl<'r> FromRequest<'r> for UserAgent<'r> {
    type Error = ();
    async fn from_request(req: &'r Request<'_>) -> Outcome<Self, ()> {
        Outcome::Success(UserAgent(
            req.headers().get_one("User-Agent").unwrap_or("unknown"),
        ))
    }
}

/*
PriEco config
*/
/// Node config, see [set_up::set_up_wizard].
pub static PRIECO_CONFIG: Lazy<PriEcoConfig> = Lazy::new(set_up::set_up_wizard);
/// Default of `enable_*` fields missing in old configs.
fn default_true() -> bool {
    true
}
/// Node config saved in [crate::CONFIG_FILE].
#[derive(Serialize, Deserialize)]
pub struct PriEcoConfig {
    /// Address the web server binds to.
    pub ip: String,
    /// Port of the web server.
    pub port: i32,

    /// Tantivy index directory.
    pub tantivy_path: String,
    /// Meta storage directory.
    pub meta_path: String,
    /// IVF buckets directory.
    pub vector_path: String,
    /// Blob storage directory.
    pub blob_path: String,

    /// Parallel downloads of the mini crawler.
    pub worker_concurrent: u32,

    /// Run blob importer.
    #[serde(default = "default_true")]
    pub enable_blob_storage: bool,
    /// Run inserter.
    #[serde(default = "default_true")]
    pub enable_db_inserter: bool,
    /// Run PageRank.
    #[serde(default = "default_true")]
    pub enable_pagerank: bool,
    /// Run mini crawler.
    #[serde(default = "default_true")]
    pub enable_mini_crawler: bool,
    /// Run index updater.
    #[serde(default = "default_true")]
    pub enable_index_updater: bool,
    /// Run website and search.
    #[serde(default = "default_true")]
    pub enable_web_server: bool,
}

/*
 Request Client
*/
/// HTTP client that looks like Chrome on Windows. 15s timeout.
pub static CLIENT: Lazy<PIMP_CLIENT> = Lazy::new(|| {
    println!("Created primp client!");

    PIMP_CLIENT::builder()
        .impersonate(Impersonate::ChromeV148)
        .impersonate_os(ImpersonateOS::Windows)
        .timeout(stdDuration::from_secs(15))
        .connect_timeout(stdDuration::from_secs(5))
        .build()
        .expect("Failed to create primp client")
});

/// Same as [CLIENT] but doesn't follow redirects, for the image proxy.
pub static PROXY_CLIENT: Lazy<PIMP_CLIENT> = Lazy::new(|| {
    println!("Created primp proxy client!");

    PIMP_CLIENT::builder()
        .impersonate(Impersonate::ChromeV148)
        .impersonate_os(ImpersonateOS::Windows)
        .redirect(Policy::none())
        .timeout(stdDuration::from_secs(15))
        .connect_timeout(stdDuration::from_secs(5))
        .build()
        .expect("Failed to create primp proxy client")
});

/// Plain HTTP client with 5s timeout, for checking if pages are alive.
pub static PING_CLIENT: Lazy<PIMP_CLIENT> = Lazy::new(|| {
    println!("Created simple primp ping client!");

    PIMP_CLIENT::builder()
        .timeout(stdDuration::from_secs(5))
        .build()
        .expect("Failed to build ping client")
});
