//! # API Access
//!
//! Decides who can use the search API and bills paid requests on Polar.sh.
//!
//! ## Architecture
//!
//! 1. [**Free**:][free] [MAX_IP_CALLS] requests a day per IP, counted in api keyspace.
//!     * IPv6 is counted per /64.
//!     * [Deleted][purge_free_loop] every midnight UTC.
//! 2. [**Paid**:][paid] License key validated on Polar.sh, then customer state.
//!     * Access with subscription or credits left.
//!     * Results cached for [CACHE_EXPIRE] seconds, invalid keys too.
//!     * When Polar.sh is down, [cached keys][stale] keep working.
//! 3. [**Billing**:][flush_loop] Every 10s queued customer ids are sent as usage events.
//!     * 5xx, 401, 403, 429 and network errors are retried.
//!
//! ## Usage
//!
//! Call [free] or [paid] before search, push customer id to [API_BILLING_QUEUE] after it.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-11-01
//! * Last Modified: 2026-12-16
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
use prieco_core::{CLIENT, PRIECO_META, colors};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::time::sleep;

/*
  Constants
*/
/// Free requests a day per IP.
const MAX_IP_CALLS: u8 = 25;
/// Seconds before a key is checked on Polar.sh again.
const CACHE_EXPIRE: i64 = 300;
/// Polar.sh product of unlimited subscription.
const SUBSCRIPTION_ID: &str = "cd67ac3a-ad1c-4dd0-ab89-984698787e57";

/// Manages free requests. Counts one request of `ip` for today.
///
/// # Returns
///
/// True if the request is allowed.
pub fn free(ip: IpAddr) -> bool {
    // Generate FJALL key
    let mut key = b"f:".to_vec();
    match ip {
        IpAddr::V4(v4) => key.extend_from_slice(&v4.octets()),
        IpAddr::V6(v6) => key.extend_from_slice(&v6.octets()[..8]),
    }

    let today = today_stamp();

    // Get value
    let value = PRIECO_META.api_ks.get(&key).unwrap_or(None);
    let mut count: u8 = 0;
    if let Some(v) = value
        && v.len() == 5
        && v[0..4] == today
    {
        count = v[4];
    }

    // Don't allow more
    if count >= MAX_IP_CALLS {
        return false;
    }

    // Insert new value
    let mut new_value = Vec::with_capacity(5);
    new_value.extend_from_slice(&today);
    new_value.push(count + 1);
    if let Err(e) = PRIECO_META.api_ks.insert(&key, new_value) {
        eprintln!("{}Error inserting key:{} {}", colors::RED, colors::RESET, e);
    }

    // Allow free call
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

    for item in PRIECO_META.api_ks.prefix(b"f:") {
        let Ok((k, v)) = item.into_inner() else {
            continue;
        };
        if v.len() != 5 || v[0..4] != today {
            batch.remove(&PRIECO_META.api_ks, k);
        }
    }

    if let Err(e) = batch.commit() {
        eprintln!(
            "{}Free API purge failed:{} {}",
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
/// Uses one credit and checks the key again in a minute.
///
/// # Returns
///
/// Customer id if the cached key has access.
fn stale(key: &str) -> Option<String> {
    let mut cache = CACHE.lock();
    if let Some(customer) = cache.get_mut(key)
        && let Some(id) = &customer.id
        && (customer.subscribed || customer.balance > 0)
    {
        customer.balance -= 1;
        customer.checked = OffsetDateTime::now_utc().unix_timestamp() - CACHE_EXPIRE + 60;
        return Some(id.clone());
    }
    None
}
/// Manages paid requests. Checks API key and uses one credit.
///
/// # Arguments
///
/// * `key` - Polar.sh license key.
///
/// # Returns
///
/// Customer id to bill, `None` without access.
pub async fn paid(key: &str) -> Option<String> {
    let now = OffsetDateTime::now_utc().unix_timestamp();

    // Check cache
    {
        let mut cache = CACHE.lock();
        if let Some(customer) = cache.get_mut(key) {
            // Invalidate key after 5 min to recheck with POLAR.sh
            if now - customer.checked < CACHE_EXPIRE {
                if let Some(id) = &customer.id
                    && (customer.subscribed || customer.balance > 0)
                {
                    // Changed and given access
                    customer.balance -= 1;
                    return Some(id.clone());
                }

                return None; // Not given access
            }
        }
    }

    // Validate key
    let org_id = match std::env::var("POLAR_ORG_ID") {
        Ok(key) => key,
        Err(_) => {
            eprintln!("Warning: POLAR_ORG_ID is missing!");
            return None;
        }
    };

    let validate = CLIENT
        .post("https://api.polar.sh/v1/customer-portal/license-keys/validate")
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
            eprintln!("Warning: POLAR_API_KEY is missing!");
            return None;
        }
    };
    let state_request = CLIENT
        .get(format!("https://api.polar.sh/v1/customers/{}/state", id))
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

    let allowed = subscribed || balance > 0;
    let final_balance = if allowed { balance - 1 } else { balance };

    cache.insert(
        key.to_string(),
        Customer {
            id: Some(id.clone()),
            subscribed,
            balance: final_balance,
            checked: OffsetDateTime::now_utc().unix_timestamp(),
        },
    );

    if allowed { Some(id) } else { None }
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
            eprintln!("Warning: POLAR_API_KEY is missing!");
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
                        "Polar flush transient error ({}). Requeuing {} events.",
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
                        "{}Polar rejected chunk{} with {}. Dropping {} events. Reason: {}",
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
                    "Polar network error: {}. Requeuing {} events.",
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
