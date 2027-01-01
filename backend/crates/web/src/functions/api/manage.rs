//! # API Access
//!
//! Decides who can use the search API and bills paid requests on Polar.sh.
//!
//! ## Architecture
//!
//! 1. [**Free**:][free] [MAX_IP_CALLS] requests a day per IP, counted in api keyspace.
//!     * IPv6 is counted per /64.
//!     * [Deleted][purge_free_loop] every midnight UTC.
//! 2. [**Key**:][keyed] Every valid license key gets [MAX_KEY_CALLS] free requests a day, per customer and per IP.
//!     * Then credits or subscription, key validated on Polar.sh by [customer].
//!     * Access with subscription or credits left.
//!     * Results cached for [CACHE_EXPIRE] seconds, invalid keys too.
//!     * When Polar.sh is down, [cached keys][stale] keep working.
//! 3. [**Billing**:][flush_loop] Every 10s queued customer ids are sent as usage events.
//!     * 5xx, 401, 403, 429 and network errors are retried.
//!
//! ## Usage
//!
//! Call [free] or [keyed] before search, push customer id of [Access::Paid] to [API_BILLING_QUEUE] after it.
//! MCP calls them with `count` false before search and true only for results with high confidence.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-11-01
//! * Last Modified: 2027-01-01
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import system libraries
*/
use std::{collections::HashMap, net::IpAddr, time::Duration};

/*
  Import external libraries
*/

use once_cell::sync::Lazy;
use parking_lot::Mutex;
/*
  Import own libraries
*/
use prieco_core::{CLIENT, PRIECO_META, colors, get_datetime};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::time::sleep;

/*
  Constants
*/
/// Free requests a day per IP.
const MAX_IP_CALLS: u8 = 25;
/// Free requests a day per API key and per IP of API key requests.
pub const MAX_KEY_CALLS: u8 = 100;
/// Seconds before a key is checked on Polar.sh again.
const CACHE_EXPIRE: i64 = 300;
/// Polar.sh product of unlimited subscription.
const SUBSCRIPTION_ID: &str = "cd67ac3a-ad1c-4dd0-ab89-984698787e57";

/// Counts one free request of `ip` for today, only checks when `count` is false. True if under [MAX_IP_CALLS].
pub fn free(ip: IpAddr, count: bool) -> bool {
    take(
        &[[b"f:".as_slice(), &ip_bytes(ip)].concat()],
        MAX_IP_CALLS,
        count,
    )
}

/// Counts one free request of customer `id` and `ip` for today, only checks when `count` is false.
/// True if both are under [MAX_KEY_CALLS].
pub fn free_key(id: &str, ip: IpAddr, count: bool) -> bool {
    take(
        &[
            [b"k:".as_slice(), id.as_bytes()].concat(),
            [b"i:".as_slice(), &ip_bytes(ip)].concat(),
        ],
        MAX_KEY_CALLS,
        count,
    )
}

/// IPv4 octets or the /64 of IPv6.
fn ip_bytes(ip: IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V4(v4) => v4.octets().to_vec(),
        IpAddr::V6(v6) => v6.octets()[..8].to_vec(),
    }
}

/// Adds one to today's counters of `keys` if all are under `max`, nothing when `count` is false.
fn take(keys: &[Vec<u8>], max: u8, count: bool) -> bool {
    let today = today_stamp();
    let used: Vec<u8> = keys
        .iter()
        .map(|key| match PRIECO_META.api_ks.get(key).unwrap_or(None) {
            Some(v) if v.len() == 5 && v[0..4] == today => v[4],
            _ => 0,
        })
        .collect();
    if used.iter().any(|&n| n >= max) {
        return false;
    }
    if !count {
        return true;
    }

    let mut batch = PRIECO_META.meta_db.batch();
    for (key, n) in keys.iter().zip(used) {
        batch.insert(
            &PRIECO_META.api_ks,
            key.clone(),
            [today.as_slice(), &[n + 1]].concat(),
        );
    }
    if let Err(e) = batch.commit() {
        eprintln!(
            "{} {}Error inserting key:{} {}",
            get_datetime(),
            colors::RED,
            colors::RESET,
            e
        );
    }
    true
}

/// Today as stored with free request counts.
fn today_stamp() -> [u8; 4] {
    ((OffsetDateTime::now_utc().date().to_julian_day() - 1_721_425) as u32).to_le_bytes()
}

/// Removes free request counts of IPs from previous days.
pub fn purge_free() {
    let today = today_stamp();
    let mut batch = PRIECO_META.meta_db.batch();

    for prefix in [b"f:", b"k:", b"i:"] {
        for item in PRIECO_META.api_ks.prefix(prefix) {
            let Ok((k, v)) = item.into_inner() else {
                continue;
            };
            if v.len() != 5 || v[0..4] != today {
                batch.remove(&PRIECO_META.api_ks, k);
            }
        }
    }

    if let Err(e) = batch.commit() {
        eprintln!(
            "{} {}Free API purge failed:{} {}",
            get_datetime(),
            colors::RED,
            colors::RESET,
            e
        );
    }
}

/// Calls [purge_free] now and every midnight UTC. Never returns.
pub async fn purge_free_loop() {
    loop {
        purge_free();
        let now = OffsetDateTime::now_utc();
        let midnight = (now.date() + time::Duration::days(1))
            .midnight()
            .assume_utc();
        sleep(Duration::from_secs(
            (midnight - now).whole_seconds().max(1) as u64
        ))
        .await;
    }
}

/// Cached API key.
pub struct Customer {
    /// Polar.sh customer id, `None` for invalid key.
    pub id: Option<String>,
    /// Has subscription.
    pub subscribed: bool,
    /// Credits left, counted down locally.
    pub balance: i64,
    /// Unix time of last check.
    pub checked: i64,
}
/// API key → [Customer]. Cleared over 100 000 keys.
static CACHE: Lazy<Mutex<HashMap<String, Customer>>> = Lazy::new(|| Mutex::new(HashMap::new()));
/// If Polar.sh is down, keep serving cached keys.
///
/// Checks the key again in a minute.
///
/// # Returns
///
/// Customer id of the cached key.
fn stale(key: &str) -> Option<String> {
    let mut cache = CACHE.lock();
    let customer = cache.get_mut(key)?;
    let id = customer.id.clone()?;
    customer.checked = OffsetDateTime::now_utc().unix_timestamp() - CACHE_EXPIRE + 60;
    Some(id)
}

/// Access of an API key request.
#[derive(Debug, PartialEq, Eq)]
pub enum Access {
    /// Under [MAX_KEY_CALLS] today, not billed.
    Free,
    /// Billed to this customer id.
    Paid(String),
    /// Invalid key, or free requests used and no credits left.
    Denied,
}

/// Manages API key requests. [MAX_KEY_CALLS] free a day for every valid key, then credits.
///
/// # Arguments
///
/// * `key` - Polar.sh license key.
/// * `ip` - Request IP.
/// * `count` - Count the free request or take the credit, false only checks.
pub async fn keyed(key: &str, ip: IpAddr, count: bool) -> Access {
    let Some(id) = customer(key).await else {
        return Access::Denied;
    };

    if free_key(&id, ip, count) {
        return Access::Free;
    }

    match CACHE.lock().get_mut(key) {
        Some(c) if c.subscribed || c.balance > 0 => {
            if count {
                c.balance -= 1;
            }
            Access::Paid(id)
        }
        _ => Access::Denied,
    }
}

/// Validates API key on Polar.sh, cached for [CACHE_EXPIRE] seconds.
///
/// # Returns
///
/// Customer id, `None` for invalid key.
pub async fn customer(key: &str) -> Option<String> {
    let now = OffsetDateTime::now_utc().unix_timestamp();

    {
        let cache = CACHE.lock();
        if let Some(customer) = cache.get(key)
            && now - customer.checked < CACHE_EXPIRE
        {
            return customer.id.clone();
        }
    }

    // Validate key
    let org_id = match std::env::var("POLAR_ORG_ID") {
        Ok(key) => key,
        Err(_) => {
            eprintln!("{} Warning: POLAR_ORG_ID is missing!", get_datetime());
            return None;
        }
    };

    let validate = CLIENT
        .post("https://api.polar.sh/v1/customer-portal/license-keys/validate")
        .header("Polar-Version", "2026-10")
        .json(&json!({
            "key": key,
            "organization_id":  org_id
        }))
        .send()
        .await;
    let result = match validate {
        Ok(r) => r,
        Err(_) => return stale(key),
    };

    let status = result.status().as_u16();

    // Invalid key: Cache to stop calling POLAR.sh
    if (400..=499).contains(&status) && status != 429 {
        let mut cache = CACHE.lock();
        if cache.len() > 100_000 {
            cache.clear();
        }

        // Insert fake key
        cache.insert(
            key.to_string(),
            Customer {
                id: None,
                subscribed: false,
                balance: 0,
                checked: OffsetDateTime::now_utc().unix_timestamp(),
            },
        );

        return None;
    }
    // Something else went wrong
    else if !(200..300).contains(&status) {
        return stale(key);
    }

    // Get data
    let body = match result.text().await {
        Ok(b) => b,
        Err(_) => return stale(key),
    };
    let value_json: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(_) => return stale(key),
    };

    let status: Option<&str> = value_json.get("status").and_then(|v| v.as_str());
    let possible_id: Option<&str> = value_json.get("customer_id").and_then(|v| v.as_str());

    // Get granted access
    let customer_id = if status == Some("granted") {
        possible_id.map(|s| s.to_string())
    } else {
        None
    };

    let id = match customer_id {
        Some(i) => i,
        None => {
            // Not granted access, fake cache API key
            let mut cache = CACHE.lock();
            if cache.len() > 100_000 {
                cache.clear();
            }

            // Insert fake data
            cache.insert(
                key.to_string(),
                Customer {
                    id: None,
                    subscribed: false,
                    balance: 0,
                    checked: OffsetDateTime::now_utc().unix_timestamp(),
                },
            );

            return None;
        }
    };

    // Get customer state
    let api_key = match std::env::var("POLAR_API_KEY") {
        Ok(key) => key,
        Err(_) => {
            eprintln!("{} Warning: POLAR_API_KEY is missing!", get_datetime());
            return None;
        }
    };
    let state_request = CLIENT
        .get(format!("https://api.polar.sh/v1/customers/{}/state", id))
        .header("Polar-Version", "2026-10")
        .header("Authorization", format!("Bearer {}", api_key))
        .send()
        .await;

    let result = match state_request {
        Ok(r) if r.status().is_success() => r,
        _ => return stale(key),
    };

    // Get data
    let state_body = match result.text().await {
        Ok(b) => b,
        Err(_) => return stale(key),
    };

    let state_json: Value = match serde_json::from_str(&state_body) {
        Ok(v) => v,
        Err(_) => return stale(key),
    };

    // Check if customer is subscribed
    let mut subscribed = false;
    if let Some(subs) = state_json
        .get("active_subscriptions")
        .and_then(|v| v.as_array())
    {
        for sub in subs {
            if sub.get("product_id").and_then(|v| v.as_str()) == Some(SUBSCRIPTION_ID) {
                subscribed = true;
                break;
            }
        }
    }

    // Check balance
    let mut balance: i64 = 0;
    if let Some(meters) = state_json.get("active_meters").and_then(|v| v.as_array()) {
        for meter in meters {
            if let Some(bal) = meter.get("balance").and_then(|v| v.as_f64()) {
                balance += bal as i64;
            }
        }
    }

    // Cache API key
    let mut cache = CACHE.lock();
    if cache.len() > 100_000 {
        cache.clear();
    }

    cache.insert(
        key.to_string(),
        Customer {
            id: Some(id.clone()),
            subscribed,
            balance,
            checked: OffsetDateTime::now_utc().unix_timestamp(),
        },
    );

    Some(id)
}

/// Customer ids waiting to be billed, one per request.
pub static API_BILLING_QUEUE: Lazy<Mutex<Vec<String>>> = Lazy::new(|| Mutex::new(Vec::new()));
/// Calls [flush] every 10 seconds. Never returns.
pub async fn flush_loop() {
    loop {
        sleep(Duration::from_secs(10)).await;
        flush().await;
    }
}
/// Reports queued requests to Polar.sh as 'api_call' events, 1000 per request.
///
/// Failed chunks are requeued when the error may go away, otherwise dropped.
pub async fn flush() {
    let api_key = match std::env::var("POLAR_API_KEY") {
        Ok(key) => key,
        Err(_) => {
            eprintln!("{} Warning: POLAR_API_KEY is missing!", get_datetime());
            return;
        }
    };

    // Get ids to bill usage
    let ids: Vec<String> = {
        let mut queue = API_BILLING_QUEUE.lock();
        std::mem::take(&mut *queue)
    };
    if ids.is_empty() {
        return;
    }

    // Process max 1000 ids at a time
    // Boy I wish I had so many customers :)
    // But let's limit it regardless
    for chunk in ids.chunks(1000) {
        let events: Vec<_> = chunk
            .iter()
            .map(|id| {
                json!({
                    "name": "api_call",
                    "customer_id": id
                })
            })
            .collect();

        let payload = json!({ "events": events });

        let result = CLIENT
            .post("https://api.polar.sh/v1/events/ingest")
            .header("Polar-Version", "2026-10")
            .header("Authorization", format!("Bearer {}", api_key))
            .json(&payload)
            .send()
            .await;

        // Remove incorrect requests
        let mut requeue = false;
        match result {
            Ok(res) => {
                let status = res.status();
                if status.is_success() {
                    // Success
                } else if status.is_server_error() || matches!(status.as_u16(), 401 | 403 | 429) {
                    // 5xx or 429 Retry later
                    eprintln!(
                        "{} Polar flush transient error ({}). Requeuing {} events.",
                        get_datetime(),
                        status,
                        chunk.len()
                    );
                    requeue = true;
                } else {
                    // Drop the chunk
                    let body = res
                        .text()
                        .await
                        .unwrap_or_else(|_| "Could not read body".to_string());

                    eprintln!(
                        "{} {}Polar rejected chunk{} with {}. Dropping {} events. Reason: {}",
                        get_datetime(),
                        colors::RED,
                        colors::RESET,
                        status,
                        chunk.len(),
                        body
                    );
                }
            }
            Err(e) => {
                eprintln!(
                    "{} Polar network error: {}. Requeuing {} events.",
                    get_datetime(),
                    e,
                    chunk.len()
                );
                requeue = true;
            }
        }

        if requeue {
            API_BILLING_QUEUE.lock().extend_from_slice(chunk);
        }
    }
}
