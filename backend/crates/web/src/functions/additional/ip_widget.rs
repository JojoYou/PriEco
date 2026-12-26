//! # IP Widget
//!
//! Shows user's public IP address, country and its language for queries like 'what is my ip'.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-11-25
//! * Last Modified: 2026-12-27
//!
//! ## Planned Improvements
//!
//! - [ ] None

use std::net::IpAddr;

use maxminddb::geoip2::Country;
use prieco_core::COUNTRY_TO_LANG;
use prieco_core::{GEOIP_READER, internal_ip};
use serde_json::{Value, json};

/// Queries that show the widget, lowercase.
const TRIGGERS: [&str; 8] = [
    "ip",
    "my ip",
    "ip address",
    "my ip address",
    "what is my ip",
    "what's my ip",
    "whats my ip",
    "what is my ip address",
];

/// IP widget data.
///
/// # Arguments
///
/// * `q` - Query.
/// * `ip` - User IP.
///
/// # Returns
///
/// JSON with ip, country, code and lang. `None` for other queries and local IPs.
pub fn get_ip_widget(q: &str, ip: IpAddr) -> Option<Value> {
    let q = q.trim().to_lowercase();
    if !TRIGGERS.contains(&q.as_str()) {
        return None;
    }

    if internal_ip(ip) {
        return None;
    }

    let record: Option<Country> = GEOIP_READER
        .lookup(ip)
        .and_then(|r| r.decode())
        .ok()
        .flatten();
    let name = record
        .as_ref()
        .and_then(|rec| rec.country.names.english.map(str::to_string));
    let code = record
        .as_ref()
        .and_then(|rec| rec.country.iso_code.map(str::to_string));
    let lang = code
        .as_deref()
        .and_then(|c| COUNTRY_TO_LANG.get(c.to_ascii_lowercase().as_str()))
        .map(|l| l.to_string());

    Some(json!({
        "ip": ip.to_string(),
        "country": name,
        "code": code,
        "lang": lang,
    }))
}
