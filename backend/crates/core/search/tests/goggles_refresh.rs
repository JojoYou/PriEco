//! Dedicated binary testing goggles::refresh_stale_goggles() against a local 127.0.0.1 HTTP server.

use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use prieco_core_base::url_to_id;
use prieco_core_search::ranking::goggles::{
    Goggle, domain_str_to_id, get, put, refresh_stale_goggles,
};
use time::OffsetDateTime;

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let _ = fs::remove_dir_all(&self.0);
    }
}

const UNCHANGED_BODY: &str = "! name: Unchanged\n$boost=2,site=unchanged.example\n";
const MODIFIED_BODY_OLD: &str = "! name: OldName\n$boost=1,site=old.example\n";
const MODIFIED_BODY_NEW: &str = "! name: UpdatedName\n$boost=3,site=new.example\n";

fn http_response(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn read_path(stream: &mut TcpStream) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    String::from_utf8_lossy(&buf)
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_string()
}

fn start_server(fresh_hits: Arc<AtomicUsize>) -> (u16, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);

    let handle = thread::spawn(move || {
        while !stop_clone.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let path = read_path(&mut stream);
                    let resp = match path.as_str() {
                        "/gone404" => http_response("404 Not Found", "not found"),
                        "/gone410" => http_response("410 Gone", "gone"),
                        "/unchanged" => http_response("200 OK", UNCHANGED_BODY),
                        "/modified" => http_response("200 OK", MODIFIED_BODY_NEW),
                        "/err500" => http_response("500 Internal Server Error", "boom"),
                        "/fresh" => {
                            fresh_hits.fetch_add(1, Ordering::SeqCst);
                            http_response("200 OK", UNCHANGED_BODY)
                        }
                        _ => http_response("404 Not Found", ""),
                    };
                    let _ = stream.write_all(&resp);
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    (port, stop, handle)
}

fn closed_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let p = l.local_addr().unwrap().port();
    drop(l);
    p
}

#[tokio::test]
async fn refresh_stale_goggles_handles_all_http_outcomes_and_skips() {
    let root = std::env::temp_dir().join(format!("prieco_goggles_refresh_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    std::env::set_current_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());

    // SAFETY: only test in this dedicated binary, set before PRIECO_META initializes.
    unsafe {
        std::env::set_var("PRIECO_IP", "127.0.0.1");
        std::env::set_var("PRIECO_PORT", "8080");
        std::env::set_var("PRIECO_TANTIVY", root.join("idx/tantivy"));
        std::env::set_var("PRIECO_META", root.join("idx/meta"));
        std::env::set_var("PRIECO_VECTOR", root.join("idx/vectors"));
        std::env::set_var("PRIECO_BLOB", root.join("idx/blob"));
        std::env::set_var("PRIECO_WORKERS", "1");
        std::env::set_var("PRIECO_ZSTD_DICT", root.join("idx/no_dictionary.dict"));
    }

    let fresh_hits = Arc::new(AtomicUsize::new(0));
    let (port, stop, server_handle) = start_server(Arc::clone(&fresh_hits));
    let dead_port = closed_port();

    let now = OffsetDateTime::now_utc().unix_timestamp();
    let stale_ts = 100i64;

    let make = |url: String, name: &str, body: &str, fetched_at: i64| Goggle {
        id: if url.is_empty() {
            999_999
        } else {
            url_to_id(&url)
        },
        name: name.to_string(),
        url,
        fetched_at,
        content_hash: url_to_id(body),
        ..Default::default()
    };

    let g_404 = make(
        format!("http://127.0.0.1:{port}/gone404"),
        "G404",
        "",
        stale_ts,
    );
    let g_410 = make(
        format!("http://127.0.0.1:{port}/gone410"),
        "G410",
        "",
        stale_ts,
    );
    let g_unchanged = make(
        format!("http://127.0.0.1:{port}/unchanged"),
        "Unchanged",
        UNCHANGED_BODY,
        stale_ts,
    );
    let g_modified = make(
        format!("http://127.0.0.1:{port}/modified"),
        "OldName",
        MODIFIED_BODY_OLD,
        stale_ts,
    );
    let g_500 = make(
        format!("http://127.0.0.1:{port}/err500"),
        "G500",
        UNCHANGED_BODY,
        stale_ts,
    );
    let g_closed = make(
        format!("http://127.0.0.1:{dead_port}/dead"),
        "GClosed",
        UNCHANGED_BODY,
        stale_ts,
    );
    let g_fresh = make(
        format!("http://127.0.0.1:{port}/fresh"),
        "GFresh",
        UNCHANGED_BODY,
        now,
    );
    let g_empty_url = make(String::new(), "EmptyUrl", "", stale_ts);

    for g in [
        &g_404,
        &g_410,
        &g_unchanged,
        &g_modified,
        &g_500,
        &g_closed,
        &g_fresh,
        &g_empty_url,
    ] {
        put(g);
    }

    let before_refresh = OffsetDateTime::now_utc().unix_timestamp();
    refresh_stale_goggles().await;

    stop.store(true, Ordering::Relaxed);
    server_handle.join().unwrap();

    // 404 and 410 removed
    assert!(get(g_404.id).is_none(), "404 goggle must be deleted");
    assert!(get(g_410.id).is_none(), "410 goggle must be deleted");

    // 200 unchanged: kept, fetched_at updated, hash & name unchanged
    let unchanged_after = get(g_unchanged.id).expect("unchanged goggle missing");
    assert!(unchanged_after.fetched_at >= before_refresh);
    assert_eq!(unchanged_after.content_hash, g_unchanged.content_hash);
    assert_eq!(unchanged_after.name, "Unchanged");

    // 200 modified: kept, hash/name/rules/fetched_at updated
    let modified_after = get(g_modified.id).expect("modified goggle missing");
    assert!(modified_after.fetched_at >= before_refresh);
    assert_eq!(modified_after.content_hash, url_to_id(MODIFIED_BODY_NEW));
    assert_eq!(modified_after.name, "UpdatedName");
    assert_eq!(
        modified_after
            .rules
            .boost
            .get(&domain_str_to_id("new.example")),
        Some(&3.0)
    );

    // 500 and closed port: kept intact with original fetched_at
    let g500_after = get(g_500.id).expect("500 goggle must remain");
    assert_eq!(g500_after.fetched_at, stale_ts);
    let gclosed_after = get(g_closed.id).expect("closed-port goggle must remain");
    assert_eq!(gclosed_after.fetched_at, stale_ts);

    // Fresh goggle skipped completely (never fetched)
    assert!(get(g_fresh.id).is_some());
    assert_eq!(fresh_hits.load(Ordering::SeqCst), 0);

    // Empty-URL goggle skipped completely
    let empty_after = get(g_empty_url.id).expect("empty-URL goggle must remain");
    assert_eq!(empty_after.fetched_at, stale_ts);
}
