//! # Image Search
//!
//! 3rd party image search with 0 knowledge cache.
//!
//! ## Architecture
//!
//! 1. **Cache:** Query is hashed, the hash is the file name in [IMG_CACHE_DIR].
//!     * File is AES-256-GCM encrypted with a key [derived][derive_key] from the original query.
//!     * Disk only stores encrypted files with hashed names, the query can't be read from them.
//! 2. **API:** Image search through proxy.prieco.net, saved to cache.
//! 3. [**Format**:][format_bing] To [ImgResult], images through proxy.prieco.net.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

use aes_gcm::{
    Aes256Gcm, Key, Nonce,
    aead::{Aead, KeyInit},
};
use rand::RngExt;
use serde_json::Value;
use std::{
    fs::{metadata, read, write},
    hash::Hasher,
};
use twox_hash::XxHash64;

use prieco_core::{CLIENT, IMG_CACHE_DIR, ImgResult, colors, get_datetime, url_to_id};
use prieco_core::{favicon_url, get_domain};

/// Image results for query, from cache or API.
///
/// # Returns
///
/// Image results, empty on error.
pub async fn run(query: &str) -> Vec<ImgResult> {
    ////
    // Cache
    ////
    let cache_id = url_to_id(query); // In this case query to id
    let bing_file = format!("{}/{}.bin", IMG_CACHE_DIR, cache_id);
    if metadata(&bing_file).is_ok() {
        println!("Cache!");

        if let Ok(encrypted_bytes) = read(&bing_file) {
            if let Ok(decrypted_str) = decrypt_cache(query, &encrypted_bytes) {
                let bing_json: Value = match serde_json::from_str(&decrypted_str) {
                    Ok(json) => json,
                    Err(e) => {
                        println!(
                            "{} Failed to parse decrypted Bing cache {}: {}",
                            get_datetime(),
                            bing_file,
                            e
                        );
                        Value::Null
                    }
                };

                if !bing_json.is_null() {
                    return format_bing(bing_json);
                }
            } else {
                println!(
                    "{} Failed to decrypt cache file: {}",
                    get_datetime(),
                    bing_file
                );
            }
        }
    }

    ////
    // API
    ////
    println!("Call!");

    let bing_result = CLIENT
        .get(format!(
            "https://proxy.prieco.net/images/search?q={}",
            query,
        ))
        .send()
        .await;

    let bing_json: Value = match bing_result {
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();

            if !status.is_success() {
                println!(
                    "{} {}Bing request failed with status {}{}: {}",
                    get_datetime(),
                    colors::RED,
                    status,
                    colors::RESET,
                    body
                );
                Value::Null
            } else {
                match serde_json::from_str::<Value>(&body) {
                    Ok(json) => json,
                    Err(e) => {
                        println!(
                            "{} {}Failed to parse Bing JSON: {}{} — body was: {}",
                            get_datetime(),
                            colors::RED,
                            e,
                            colors::RESET,
                            body
                        );
                        Value::Null
                    }
                }
            }
        }
        Err(_) => Value::Null,
    };

    ////
    // Cache results
    ////
    if !bing_json.is_null() {
        match serde_json::to_string(&bing_json) {
            Ok(json_str) => match encrypt_cache(query, &json_str) {
                Ok(encrypted_data) => {
                    if let Err(e) = write(&bing_file, encrypted_data) {
                        println!(
                            "{} Failed to write encrypted Bing cache {}: {}",
                            get_datetime(),
                            bing_file,
                            e
                        );
                    }
                }
                Err(e) => println!("{} Failed to encrypt Bing cache: {}", get_datetime(), e),
            },
            Err(e) => {
                println!(
                    "{} Failed to serialize Bing JSON for caching: {}",
                    get_datetime(),
                    e
                );
            }
        }
    }
    format_bing(bing_json)
}

/// API JSON to [ImgResult].
fn format_bing(json: Value) -> Vec<ImgResult> {
    let mut remote_results: Vec<ImgResult> = Vec::with_capacity(50);

    if let Some(results) = json.get("results").and_then(|r| r.as_array()) {
        for item in results {
            let url = match item.get("url").and_then(|v| v.as_str()) {
                Some(u) => u,
                None => continue,
            };

            remote_results.push(ImgResult {
                thumbnail: replace_resulti(
                    item.get("thumbnail")
                        .and_then(|t| t.get("src"))
                        .and_then(|v| v.as_str())
                        .unwrap_or_default(),
                ),

                image: replace_resulti(
                    item.get("properties")
                        .and_then(|p| p.get("url"))
                        .and_then(|v| v.as_str())
                        .unwrap_or_default(),
                ),

                title: item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                site_url: url.to_string(),
                site_domain: get_domain(url, true),

                favicon: favicon_url(url),
            });
        }
    }

    remote_results
}

/* Helper functions */
/// Image URL through proxy.prieco.net.
fn replace_resulti(url: &str) -> String {
    url.replace("https://api.resulti.org", "https://proxy.prieco.net")
}

/// Encrypts with query key. Output: 12 byte nonce + ciphertext.
fn encrypt_cache(query: &str, plaintext: &str) -> Result<Vec<u8>, aes_gcm::Error> {
    let key_bytes = derive_key(query);
    let key = Key::<Aes256Gcm>::try_from(&key_bytes[..]).unwrap();
    let cipher = Aes256Gcm::new(&key);

    let mut nonce_bytes = [0u8; 12];
    rand::rng().fill(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);

    // Encrypt
    let ciphertext = cipher.encrypt(&nonce, plaintext.as_bytes())?;

    let mut final_data = nonce.to_vec();
    final_data.extend_from_slice(&ciphertext);

    Ok(final_data)
}

/// Decrypts [encrypt_cache] output.
fn decrypt_cache(query: &str, encrypted_data: &[u8]) -> Result<String, aes_gcm::Error> {
    if encrypted_data.len() < 12 {
        return Err(aes_gcm::Error);
    }

    let key_bytes = derive_key(query);
    let key = Key::<Aes256Gcm>::try_from(&key_bytes[..]).unwrap();
    let cipher = Aes256Gcm::new(&key);

    let (nonce_bytes, ciphertext) = encrypted_data.split_at(12);

    let nonce = Nonce::try_from(nonce_bytes).unwrap();

    let plaintext_bytes = cipher.decrypt(&nonce, ciphertext)?;

    Ok(String::from_utf8_lossy(&plaintext_bytes).into_owned())
}

/// 256 bit key: 4 × xxHash64 of query with seeds 0-3.
fn derive_key(query: &str) -> [u8; 32] {
    let mut key = [0u8; 32];
    let bytes = query.as_bytes();

    for i in 0..4 {
        let mut h = XxHash64::with_seed(i as u64);
        h.write(bytes);
        let part = h.finish().to_le_bytes();

        let start = i * 8;
        let end = start + 8;
        key[start..end].copy_from_slice(&part);
    }

    key
}
