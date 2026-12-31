//! # Helpers
//!
//! Small functions used across the whole project.
//!
//! * **Files:** [file_exists], [read_file], [write_file], [get_dir_size].
//! * **Locks:** [acquire_file_lock], [release_file_lock] for writes from more threads.
//! * **URLs:** [url_to_id], [url_to_domain_id], [normalize_url], [local_redirect], [get_domain],
//!   [favicon_url], [public_url].
//! * **Network:** [internal_ip].
//! * **Logs:** [get_datetime] in front of every error and warning print.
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

/*
  Import system libraries
*/
use std::{
    fs::{OpenOptions, create_dir_all, read_dir, read_to_string},
    hash::Hasher,
    io::{BufWriter, Write},
    net::IpAddr,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use twox_hash::XxHash3_64;
use url::{Host, Url};

use crate::{colors, globals::FILE_LOCKS};

/// Checks if file or directory exists.
///
/// I find it more intuitive than `Path::exists`.
///
/// # Arguments
///
/// * `file_path` - Path.
///
/// # Returns
///
/// True if it exists, false otherwise.
pub fn file_exists<P: AsRef<Path>>(file_path: P) -> bool {
    file_path.as_ref().exists()
}

/// Reads whole file to string.
///
/// # Arguments
///
/// * `file_path` - Path.
///
/// # Returns
///
/// File content, empty string if it can't be read.
pub fn read_file(file_path: &str) -> String {
    read_to_string(file_path).unwrap_or_default()
}

/// Writes to file, safe when more threads write the same file.
///
/// Creates parent directories. Holds a [file lock][acquire_file_lock] while writing.
/// Errors are printed.
///
/// # Arguments
///
/// * `file_path` - Path.
/// * `content` - Data to write.
/// * `append` - Append to file, otherwise old content is removed.
///
/// # Returns
///
/// None
pub fn write_file<C: AsRef<[u8]>>(file_path: &str, content: C, append: bool) {
    acquire_file_lock(file_path);

    // Create parent directories if needed
    let path = Path::new(file_path);
    if let Err(e) = create_dir_all(
        path.parent()
            .map(|p| p.to_str().unwrap_or(""))
            .unwrap_or(""),
    ) {
        println!("{} {}{}{}", get_datetime(), colors::RED, e, colors::RESET);
    }

    /*
      Create, open, write and flush the data
    */
    // Open file with buffered writer
    let mut file = match OpenOptions::new()
        .write(true)
        .create(true)
        .append(append)
        .truncate(!append)
        .open(file_path)
        .map(BufWriter::new)
    {
        Ok(f) => f,
        Err(e) => {
            println!(
                "{} {}Bulk write function{}: Failed to open file {} Because of: {}",
                get_datetime(),
                colors::RED,
                colors::RESET,
                file_path,
                e
            );

            release_file_lock(file_path);
            return;
        }
    };

    // Write and flush
    let _ = file.write_all(content.as_ref()).and_then(|_| file.flush());

    release_file_lock(file_path);
}

/// Blocks until no other thread holds the lock for `path`, then takes it.
///
/// Lock is per path string, only in this process. Release with [release_file_lock].
pub fn acquire_file_lock(path: &str) {
    let mut set = FILE_LOCKS.set.lock();

    while set.contains(path) {
        FILE_LOCKS.condvar.wait(&mut set);
    }

    set.insert(path.to_string());
}

/// Releases lock taken by [acquire_file_lock] and wakes waiting threads.
pub fn release_file_lock(path: &str) {
    let set = FILE_LOCKS.set.lock();
    set.remove(path);
    FILE_LOCKS.condvar.notify_all();
}

/// Page id of `url`. xxHash3 64 with seed 0 of the whole URL.
///
/// Used as key in meta storage and Tantivy `doc_id`.
pub fn url_to_id(url: &str) -> u64 {
    let mut h = XxHash3_64::with_seed(0);
    h.write(url.as_bytes());
    h.finish()
}

/// Domain id of `url`. xxHash3 64 with seed 0 of the domain.
///
/// # Returns
///
/// Domain id, 0 if URL can't be parsed or has no domain (e.g. IP address).
pub fn url_to_domain_id(url: &str) -> u64 {
    let pased_url = match Url::parse(url) {
        Ok(u) => u,
        Err(e) => {
            println!(
                "{} {}Failed to generate domain from URL{}: {} Error: {}",
                get_datetime(),
                colors::RED,
                colors::RESET,
                url,
                e
            );
            return 0;
        }
    };

    let domain = match pased_url.domain() {
        Some(d) => d,
        None => return 0,
    };

    let mut h = XxHash3_64::with_seed(0);
    h.write(domain.as_bytes());
    h.finish()
}

/// Normalizes URL for comparing.
///
/// Adds 'http://' when scheme is missing, removes query, fragment and trailing '/'.
/// Host gets lowercase by URL parser.
///
/// # Returns
///
/// Normalized URL, `raw` if it can't be parsed.
pub fn normalize_url(raw: &str) -> String {
    let url_str = if raw.to_ascii_lowercase().starts_with("http://")
        || raw.to_ascii_lowercase().starts_with("https://")
    {
        raw.to_owned()
    } else {
        format!("http://{}", raw)
    };

    Url::parse(&url_str)
        .ok()
        .map(|mut url| {
            url.set_query(None);
            url.set_fragment(None);
            let mut normalized = url.to_string();
            if normalized.ends_with('/') {
                normalized.pop();
            }
            normalized
        })
        .unwrap_or_else(|| raw.to_string())
}

/// Size of all files in directory and subdirectories, in bytes.
///
/// Unreadable entries are skipped.
pub fn get_dir_size(path: impl AsRef<Path>) -> u64 {
    let mut size = 0;
    if let Ok(entries) = read_dir(path) {
        for entry in entries.flatten() {
            if let Ok(metadata) = entry.metadata() {
                if metadata.is_dir() {
                    size += get_dir_size(entry.path());
                } else {
                    size += metadata.len();
                }
            }
        }
    }
    size
}

/// Allows only local redirects.
///
/// `target` must start with a single '/' and have no control characters,
/// so it can't redirect to a different site.
///
/// # Returns
///
/// `target` if it is local, '/' otherwise.
pub fn local_redirect(target: &str) -> String {
    if target.starts_with('/')
        && !target.starts_with("//")
        && !target.starts_with("/\\")
        && !target.chars().any(|c| c.is_control())
    {
        target.to_string()
    } else {
        "/".to_string()
    }
}

/// Gets domain from URL.
///
/// # Arguments
///
/// * `url` - URL.
/// * `remove_www` - Strip 'www.'.
///
/// # Returns
///
/// Domain or empty string, error is printed.
pub fn get_domain(url: &str, remove_www: bool) -> String {
    if url.is_empty() {
        return String::new();
    }
    let parsed_url = Url::parse(url);
    match parsed_url {
        Ok(parsed) => {
            if let Some(domain) = parsed.domain() {
                if remove_www && domain.starts_with("www.") {
                    return domain[4..].to_string();
                }
                return domain.to_string();
            }
            println!("{} URL has no domain part: {}", get_datetime(), url);
        }
        Err(err) => {
            println!("{} Failed to parse URL {}: {}", get_datetime(), url, err);
        }
    }
    String::new()
}

/// Proxied DuckDuckGo favicon of URL's domain. Empty string without domain.
pub fn favicon_url(url: &str) -> String {
    let domain = get_domain(url, false);
    if domain.is_empty() {
        return String::new();
    }
    format!(
        "/proxy?u={}",
        urlencoding::encode(&format!("https://icons.duckduckgo.com/ip3/{}.ico", domain))
    )
}

/// Checks if URL can be fetched without reaching the local network.
///
/// Domains aren't resolved, [CLIENT][crate::CLIENT] checks resolved addresses.
///
/// # Arguments
///
/// * `url` - URL.
///
/// # Returns
///
/// True for http or https URL with a host that isn't localhost or an [internal IP][internal_ip].
///
/// # Panics
///
/// Only if system runs out of memory.
pub fn public_url(url: &Url) -> bool {
    if url.scheme() != "https" && url.scheme() != "http" {
        return false;
    }

    match url.host() {
        Some(Host::Domain(domain)) => {
            let domain = domain.trim_end_matches('.');
            domain != "localhost" && !domain.ends_with(".localhost")
        }
        Some(Host::Ipv4(ip)) => !internal_ip(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => !internal_ip(IpAddr::V6(ip)),
        None => false,
    }
}

/// Checks if IP address is on the local network or not reachable on the internet.
///
/// IPv4 inside IPv6 is checked as IPv4.
///
/// # Arguments
///
/// * `ip` - IP address.
///
/// # Returns
///
/// True for loopback, private, link local, carrier NAT, unspecified, broadcast and documentation addresses.
///
/// # Panics
///
/// Only if system runs out of memory.
pub fn internal_ip(ip: IpAddr) -> bool {
    // IPv4 mapped to IPv6
    let ip = match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    };

    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation()
                || octets[0] == 0
                || (octets[0] == 100 && octets[1] & 0b1100_0000 == 64) // Carrier NAT
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
        }
    }
}

/// Current UTC datetime for logs, as `2026-12-31 23:59:59`.
///
/// Converts unix seconds to a civil date with Howard Hinnant's `civil_from_days`,
/// so there is no time zone lookup, no lock and only one small allocation.
///
/// # Arguments
///
/// None
///
/// # Returns
///
/// Datetime string, `1970-01-01 00:00:00` if the system clock is before 1970.
///
/// # Panics
///
/// Only if system runs out of memory.
pub fn get_datetime() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    // Time of day
    let day_secs = secs % 86_400;
    let hour = day_secs / 3_600;
    let minute = day_secs % 3_600 / 60;
    let second = day_secs % 60;

    // Date from days since 1970-01-01
    let z = secs / 86_400 + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);

    // Write digits
    let mut out = [0u8; 19];
    for (i, (value, width)) in [
        (year, 4),
        (month, 2),
        (day, 2),
        (hour, 2),
        (minute, 2),
        (second, 2),
    ]
    .into_iter()
    .enumerate()
    {
        let start = if i == 0 { 0 } else { 2 + 3 * i };
        let mut v = value;
        for pos in (start..start + width).rev() {
            out[pos] = b'0' + (v % 10) as u8;
            v /= 10;
        }
    }
    out[4] = b'-';
    out[7] = b'-';
    out[10] = b' ';
    out[13] = b':';
    out[16] = b':';

    String::from_utf8_lossy(&out).into_owned()
}
