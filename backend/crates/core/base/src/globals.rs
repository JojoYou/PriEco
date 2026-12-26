//! # Globals
//!
//! Types, config and HTTP clients shared by the whole project.
//!
//! ## Parts
//!
//! * **Types:** [SearchResult], [ImgResult], [WebDocument], [PriEcoConfig].
//! * **Config:** [PRIECO_CONFIG], loaded or asked for by [set_up].
//! * **HTTP:** [CLIENT], [PROXY_CLIENT], both never reach the local network.
//! * **Terminal:** [colors], [icons].
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-27
//!
//! ## Planned Improvements
//!
//! - [ ] Move parts to their own crates, see /architecture

/*
  Import system libraries
*/
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration as stdDuration;

/*
  Import external libraries
*/
use dashmap::DashSet;
use once_cell::sync::Lazy;
use parking_lot::{Condvar, Mutex};
use primp::dns::{Addrs, Name, Resolve, Resolving, gai::GaiResolver};
use primp::redirect::Policy;
use primp::{Client as PIMP_CLIENT, Impersonate, ImpersonateOS};
use serde::{Deserialize, Serialize};

/*
  Import own libraries
*/
use crate::{FileLocks, internal_ip, public_url, set_up};

/// Process wide [FileLocks].
pub static FILE_LOCKS: Lazy<Arc<FileLocks>> = Lazy::new(|| {
    Arc::new(FileLocks {
        set: Mutex::new(DashSet::new()),
        condvar: Condvar::new(),
    })
});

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
///
/// Never reaches the local network: redirects are checked with [public_url],
/// resolved addresses by [PublicResolver]. Blocked request fails with 'Internal address' error.
/// Local services (Signal) need their own client.
pub static CLIENT: Lazy<PIMP_CLIENT> = Lazy::new(|| {
    println!("Created primp client!");

    PIMP_CLIENT::builder()
        .impersonate(Impersonate::ChromeV148)
        .impersonate_os(ImpersonateOS::Windows)
        .dns_resolver(PublicResolver(GaiResolver::new()))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() > 10 {
                attempt.error("Too many redirects")
            } else if public_url(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("Internal address")
            }
        }))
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
        .dns_resolver(PublicResolver(GaiResolver::new()))
        .redirect(Policy::none())
        .timeout(stdDuration::from_secs(15))
        .connect_timeout(stdDuration::from_secs(5))
        .build()
        .expect("Failed to create primp proxy client")
});

/// System DNS of [CLIENT] and [PROXY_CLIENT], drops [internal addresses][internal_ip].
pub struct PublicResolver(GaiResolver);
impl Resolve for PublicResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let lookup = self.0.resolve(name);
        Box::pin(async move {
            let public: Vec<SocketAddr> = lookup
                .await?
                .filter(|addr| !internal_ip(addr.ip()))
                .collect();
            if public.is_empty() {
                return Err("Internal address".into());
            }

            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}
