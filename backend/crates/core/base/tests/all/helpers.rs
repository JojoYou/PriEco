//! Tests for file, lock, URL, and hashing helpers in prieco_core_base::helpers.

use std::{
    fs,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use prieco_core_base::{
    acquire_file_lock, favicon_url, file_exists, get_dir_size, get_domain, local_redirect,
    normalize_url, read_file, release_file_lock, url_to_domain_id, url_to_id, write_file,
};

use crate::common::{TmpDir, run_with_timeout, unique};

/* ───────────────────────────── file_exists / read_file / write_file ───────────────────────────── */

#[test]
fn file_exists_distinguishes_files_dirs_and_missing_paths() {
    let dir = TmpDir::new("file_exists");
    let file = dir.join("present.txt");
    let subdir = dir.join("subdir");
    let missing = dir.join("missing.txt");

    fs::write(&file, "hi").unwrap();
    fs::create_dir(&subdir).unwrap();

    assert!(file_exists(&file));
    assert!(file_exists(&subdir));
    assert!(!file_exists(&missing));
}

#[test]
fn read_file_handles_valid_missing_and_invalid_utf8() {
    let dir = TmpDir::new("read_file");

    let valid = dir.join("valid.txt");
    fs::write(&valid, "hello žltý kôň\n").unwrap();
    assert_eq!(read_file(&valid.to_string_lossy()), "hello žltý kôň\n");

    let missing = dir.join_str("does_not_exist.txt");
    assert_eq!(read_file(&missing), "");

    let invalid_utf8 = dir.join("invalid.bin");
    fs::write(&invalid_utf8, [0xFF, 0xFE, 0x80]).unwrap();
    assert_eq!(read_file(&invalid_utf8.to_string_lossy()), "");
}

#[test]
fn write_file_creates_nested_parents_overwrites_and_appends() {
    let dir = TmpDir::new("write_file");
    let path = dir.join_str("a/b/c/data.txt");

    write_file(&path, "first", false);
    assert_eq!(read_file(&path), "first");

    write_file(&path, "-appended", true);
    assert_eq!(read_file(&path), "first-appended");

    write_file(&path, "replaced", false);
    assert_eq!(read_file(&path), "replaced");
}

#[test]
fn write_file_concurrent_appends_are_serialized() {
    let dir = TmpDir::new("write_file_concurrent");
    let path = dir.join_str("concurrent.log");
    let threads = 8usize;
    let writes_per_thread = 25usize;
    let barrier = Arc::new(Barrier::new(threads));

    thread::scope(|s| {
        for tid in 0..threads {
            let p = path.clone();
            let b = Arc::clone(&barrier);
            s.spawn(move || {
                b.wait();
                let line = format!("t{:02}-payload-0123456789\n", tid);
                for _ in 0..writes_per_thread {
                    write_file(&p, &line, true);
                }
            });
        }
    });

    let contents = read_file(&path);
    let lines: Vec<&str> = contents.lines().collect();
    assert_eq!(lines.len(), threads * writes_per_thread);
    for line in lines {
        assert_eq!(line.len(), "t00-payload-0123456789".len());
        assert!(
            line.ends_with("-payload-0123456789"),
            "corrupted line: {line}"
        );
    }
}

#[test]
fn write_file_releases_lock_when_open_fails_on_directory() {
    let dir = TmpDir::new("write_file_err_lock");
    let target_dir = dir.join("is_a_dir");
    fs::create_dir(&target_dir).unwrap();
    let target = target_dir.to_string_lossy().into_owned();

    // Opening a directory for writing fails inside write_file; the lock must still be released.
    write_file(&target, "ignored", false);

    let target_for_thread = target.clone();
    let acquired = run_with_timeout(Duration::from_secs(2), move || {
        acquire_file_lock(&target_for_thread);
        release_file_lock(&target_for_thread);
        true
    });
    assert_eq!(
        acquired,
        Some(true),
        "write_file leaked FILE_LOCKS entry on open error"
    );
}

fn join_within<T>(h: std::thread::JoinHandle<T>, limit: std::time::Duration) -> T {
    let end = std::time::Instant::now() + limit;
    while !h.is_finished() {
        assert!(
            std::time::Instant::now() < end,
            "background thread did not finish within {limit:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    h.join().unwrap()
}

/* ───────────────────────────── file locks ───────────────────────────── */

#[test]
fn file_lock_enforces_cross_thread_exclusion() {
    let key = unique("lock_excl");
    acquire_file_lock(&key);

    let entered = Arc::new(AtomicBool::new(false));
    let entered_clone = Arc::clone(&entered);
    let key_clone = key.clone();

    let handle = thread::spawn(move || {
        acquire_file_lock(&key_clone);
        entered_clone.store(true, Ordering::SeqCst);
        release_file_lock(&key_clone);
    });

    thread::sleep(Duration::from_millis(50));
    assert!(
        !entered.load(Ordering::SeqCst),
        "second thread acquired lock while first thread still held it"
    );

    release_file_lock(&key);
    join_within(handle, Duration::from_secs(10));
    assert!(entered.load(Ordering::SeqCst));
}

#[test]
fn file_lock_independent_paths_do_not_block_each_other() {
    let key_a = unique("lock_indep_a");
    let key_b = unique("lock_indep_b");
    acquire_file_lock(&key_a);

    let key_b_clone = key_b.clone();
    let acquired = run_with_timeout(Duration::from_secs(2), move || {
        acquire_file_lock(&key_b_clone);
        release_file_lock(&key_b_clone);
        true
    });
    release_file_lock(&key_a);

    assert_eq!(acquired, Some(true));
}

#[test]
fn release_file_lock_on_unlocked_path_is_noop() {
    let key = unique("lock_unlocked");
    release_file_lock(&key);

    acquire_file_lock(&key);
    release_file_lock(&key);
}

/* ───────────────────────────── url_to_id / url_to_domain_id ───────────────────────────── */

#[test]
fn url_to_id_is_deterministic_and_sensitive_to_changes() {
    let a = url_to_id("https://example.com/page");
    let a_again = url_to_id("https://example.com/page");
    let b = url_to_id("https://example.com/page/");
    let c = url_to_id("http://example.com/page");

    assert_eq!(a, a_again);
    assert_ne!(a, 0);
    assert_ne!(a, b);
    assert_ne!(a, c);
}

#[test]
fn url_to_domain_id_hashes_normalized_domain_or_returns_zero() {
    let d1 = url_to_domain_id("https://example.com/a?x=1");
    let d2 = url_to_domain_id("http://EXAMPLE.COM:8080/b#frag");
    let www = url_to_domain_id("https://www.example.com/");
    let other = url_to_domain_id("https://other.example.com/");

    assert_ne!(d1, 0);
    assert_eq!(d1, d2);
    assert_eq!(d1, url_to_id("example.com"));
    assert_ne!(d1, www);
    assert_ne!(d1, other);

    for invalid in [
        "",
        "not a url",
        "example.com",
        "http://127.0.0.1/path",
        "http://[::1]:8080/path",
        "mailto:user@example.com",
    ] {
        assert_eq!(url_to_domain_id(invalid), 0, "expected 0 for {:?}", invalid);
    }
}

/* ───────────────────────────── normalize_url ───────────────────────────── */

#[test]
fn normalize_url_adds_scheme_lowercases_host_and_strips_query_fragment_slash() {
    assert_eq!(
        normalize_url("EXAMPLE.COM/Path/?a=1&b=2#top"),
        "http://example.com/Path"
    );
    assert_eq!(normalize_url("HTTPS://Example.COM/"), "https://example.com");
    assert_eq!(
        normalize_url("http://example.com/docs/intro?ref=nav#s1"),
        "http://example.com/docs/intro"
    );
    assert_eq!(
        normalize_url("https://example.com:8443/a/b/"),
        "https://example.com:8443/a/b"
    );
}

#[test]
fn normalize_url_returns_raw_when_unparseable() {
    let raw = "http://[invalid host";
    assert_eq!(normalize_url(raw), raw);
}

/* ───────────────────────────── get_dir_size ───────────────────────────── */

#[test]
fn get_dir_size_sums_nested_files_and_handles_empty_or_missing() {
    let dir = TmpDir::new("dir_size");
    assert_eq!(get_dir_size(dir.path()), 0);
    assert_eq!(get_dir_size(dir.join("nonexistent")), 0);

    fs::write(dir.join("root.bin"), vec![1u8; 100]).unwrap();
    fs::create_dir_all(dir.join("sub/deep")).unwrap();
    fs::write(dir.join("sub/a.bin"), vec![2u8; 250]).unwrap();
    fs::write(dir.join("sub/deep/b.bin"), vec![3u8; 42]).unwrap();

    assert_eq!(get_dir_size(dir.path()), 392);
}

/* ───────────────────────────── local_redirect ───────────────────────────── */

#[test]
fn local_redirect_allows_safe_relative_paths() {
    for safe in [
        "/",
        "/search",
        "/search?q=rust&page=2",
        "/docs/guide#install",
        "/a/b/c",
    ] {
        assert_eq!(local_redirect(safe), safe, "{:?}", safe);
    }
}

#[test]
fn local_redirect_blocks_open_redirects_and_control_chars() {
    for unsafe_target in [
        "",
        "search",
        "//evil.com",
        "//evil.com/path",
        "///evil.com",
        "/\\evil.com",
        "/\\@evil.com",
        "https://evil.com",
        "http://evil.com/a",
        "javascript:alert(1)",
        "/ok\r\nSet-Cookie: x=1",
        "/ok\nnext",
        "/ok\0null",
        "/ok\ttab",
        "/ok\x7fdel",
    ] {
        assert_eq!(
            local_redirect(unsafe_target),
            "/",
            "must block {:?}",
            unsafe_target
        );
    }
}

/* ───────────────────────────── favicon_url ───────────────────────────── */

#[test]
fn favicon_url_encodes_domain_and_rejects_domainless_urls() {
    assert_eq!(
        favicon_url("https://WWW.Example.COM/page?x=1"),
        "/proxy?u=https%3A%2F%2Ficons.duckduckgo.com%2Fip3%2Fwww.example.com.ico"
    );
    assert_eq!(
        favicon_url("http://rust-lang.org/learn"),
        "/proxy?u=https%3A%2F%2Ficons.duckduckgo.com%2Fip3%2Frust-lang.org.ico"
    );
    for bad in ["", "not-a-url", "http://127.0.0.1/", "http://[::1]/"] {
        assert_eq!(favicon_url(bad), "", "{:?}", bad);
    }
}

/* ───────────────────────────── get_domain: www, ports, IDN ───────────────────────────── */

#[test]
fn get_domain_keeps_www_when_not_removing() {
    assert_eq!(
        get_domain("https://www.example.com/a", false),
        "www.example.com"
    );
}

#[test]
fn get_domain_removes_www() {
    assert_eq!(get_domain("https://www.example.com/a", true), "example.com");
}

#[test]
fn get_domain_only_removes_leading_www_label() {
    assert_eq!(get_domain("https://wwwexample.com", true), "wwwexample.com");
    assert_eq!(
        get_domain("https://a.www.example.com", true),
        "a.www.example.com"
    );
    assert_eq!(
        get_domain("https://www.www.example.com", true),
        "www.example.com"
    );
}

#[test]
fn get_domain_lowercases_and_drops_port_and_path() {
    assert_eq!(
        get_domain("https://WWW.Example.COM:8080/x?y#z", true),
        "example.com"
    );
}

#[test]
fn get_domain_idn_is_punycode() {
    assert_eq!(get_domain("https://bücher.de/", true), "xn--bcher-kva.de");
}

#[test]
fn get_domain_ip_and_invalid_inputs_are_empty() {
    for u in [
        "",
        "not a url",
        "http://127.0.0.1/",
        "http://[::1]/",
        "mailto:a@b.c",
        "example.com",
    ] {
        assert_eq!(get_domain(u, true), "", "{:?}", u);
        assert_eq!(get_domain(u, false), "", "{:?}", u);
    }
}
