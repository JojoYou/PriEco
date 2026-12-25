//! Integration tests for `prieco_benchmark::dataset::download::run` against a local 127.0.0.1 HTTP server.

use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use prieco_benchmark::dataset::download;

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TmpDir(PathBuf);

impl TmpDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "prieco_bench_dl_{}_{}_{}",
            std::process::id(),
            tag,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&p);
        TmpDir(p)
    }

    fn dir_str(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_http_request(s: &mut TcpStream) -> String {
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn http_ok(body: &[u8]) -> Vec<u8> {
    let mut resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    resp.extend_from_slice(body);
    resp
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

#[tokio::test]
async fn multi_file_download_sends_identity_encoding_preserves_binary_and_cleans_part() {
    let tmp = TmpDir::new("multi");
    let binary_payload: Vec<u8> = (0u8..=255).collect();
    let binary_bg = binary_payload.clone();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen_headers = Arc::new(Mutex::new(Vec::<String>::new()));
    let headers_bg = seen_headers.clone();

    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
            headers_bg.lock().unwrap().push(req);
            let resp = if path.ends_with("text.tsv") {
                http_ok(b"1\thello\n")
            } else {
                http_ok(&binary_bg)
            };
            stream.write_all(&resp).unwrap();
            stream.flush().unwrap();
        }
    });

    let u1 = format!("http://127.0.0.1:{}/files/text.tsv", port);
    let u2 = format!("http://127.0.0.1:{}/files/blob.bin.gz", port);
    let ok = download::run(&tmp.dir_str(), &[u1.as_str(), u2.as_str()]).await;
    join_within(handle, std::time::Duration::from_secs(15));

    assert!(ok);
    assert_eq!(fs::read(tmp.0.join("text.tsv")).unwrap(), b"1\thello\n");
    assert_eq!(fs::read(tmp.0.join("blob.bin.gz")).unwrap(), binary_payload);
    assert!(!tmp.0.join("text.tsv.part").exists());
    assert!(!tmp.0.join("blob.bin.gz.part").exists());

    let reqs = seen_headers.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    for req in reqs.iter() {
        assert!(
            req.to_ascii_lowercase()
                .contains("accept-encoding: identity"),
            "missing Accept-Encoding: identity in request:\n{}",
            req
        );
    }
}

#[tokio::test]
async fn cache_hit_skips_http_request_and_keeps_existing_file() {
    let tmp = TmpDir::new("cache");
    fs::create_dir_all(&tmp.0).unwrap();
    fs::write(tmp.0.join("cached.tsv"), b"already here").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = stop.clone();

    let handle = thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut s, _)) => {
                    hits_bg.fetch_add(1, Ordering::SeqCst);
                    let _ = s.write_all(&http_ok(b"overwrite"));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let url = format!("http://127.0.0.1:{}/cached.tsv", port);
    let ok = download::run(&tmp.dir_str(), &[url.as_str()]).await;
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();

    assert!(ok);
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read(tmp.0.join("cached.tsv")).unwrap(), b"already here");
}

#[tokio::test]
async fn http_404_and_500_return_false_without_creating_final_file() {
    for (tag, status) in [
        ("404", "404 Not Found"),
        ("500", "500 Internal Server Error"),
    ] {
        let tmp = TmpDir::new(tag);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let resp = format!(
            "HTTP/1.1 {}\r\nContent-Length: 3\r\nConnection: close\r\n\r\nerr",
            status
        );
        let handle = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut s);
            let _ = s.write_all(resp.as_bytes());
            let _ = s.flush();
        });

        let url = format!("http://127.0.0.1:{}/missing.tsv", port);
        let ok = download::run(&tmp.dir_str(), &[url.as_str()]).await;
        join_within(handle, std::time::Duration::from_secs(15));

        assert!(!ok, "expected false for {}", status);
        assert!(!tmp.0.join("missing.tsv").exists());
        assert!(!tmp.0.join("missing.tsv.part").exists());
    }
}

#[tokio::test]
async fn truncated_body_returns_false_without_renaming_part_to_final() {
    let tmp = TmpDir::new("trunc");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut s);
        let _ = s.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5000\r\nConnection: close\r\n\r\npartial",
        );
        let _ = s.flush();
    });

    let url = format!("http://127.0.0.1:{}/truncated.bin", port);
    let ok = download::run(&tmp.dir_str(), &[url.as_str()]).await;
    join_within(handle, std::time::Duration::from_secs(15));

    assert!(!ok);
    assert!(
        !tmp.0.join("truncated.bin").exists(),
        "truncated download must not be renamed to final path"
    );
}

#[tokio::test]
async fn empty_urls_creates_dir_and_returns_true() {
    let tmp = TmpDir::new("empty");
    assert!(!tmp.0.exists());
    assert!(download::run(&tmp.dir_str(), &[]).await);
    assert!(tmp.0.is_dir());
}
