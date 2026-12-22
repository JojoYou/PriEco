//! Shared helpers: sandbox.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Once,
        atomic::{AtomicU64, Ordering},
    },
};

static INIT: Once = Once::new();
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Removes temp dirs left behind by earlier test runs: a sandbox can't be deleted by the
/// run that created it (global DB handles stay open until exit) and a crash skips Drop.
/// Only dirs whose process is gone are touched, so parallel `cargo test` runs are safe.
fn sweep_stale() {
    // Without /proc there is no way to tell whether a pid is still alive
    if !Path::new("/proc/self").exists() {
        return;
    }
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    let own_pid = std::process::id().to_string();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("prieco_") {
            continue;
        }
        // Every PriEco test dir is named prieco_<tag>_<pid>[_...]
        let Some(pid) = name
            .split('_')
            .find(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        if pid != own_pid && !Path::new("/proc").join(pid).exists() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Moves the test process into a private temp directory and answers the PriEco set up
/// wizard through env vars, so PRIECO_CONFIG / PRIECO_META / TANTIVY are all
/// created inside the sandbox. Call it first in every test.
pub fn init() -> PathBuf {
    let root = std::env::temp_dir().join(format!("prieco_cse_sandbox_{}", std::process::id()));
    INIT.call_once(|| {
        sweep_stale();
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        std::env::set_current_dir(&root).unwrap();

        // SAFETY: executed once before any PriEco global reads the environment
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
    });
    root
}

pub fn unique(tag: &str) -> String {
    format!("{}_{}", tag, COUNTER.fetch_add(1, Ordering::Relaxed))
}
