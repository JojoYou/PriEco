//! Dedicated binary verifying DAILY_SALT_FILE regeneration when corrupt or stale.

use std::{fs, path::Path, path::PathBuf};

use prieco_core_analytics::ANALYTICS;
use prieco_core_base::DAILY_SALT_FILE;
use time::OffsetDateTime;

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn corrupt_daily_salt_file_is_regenerated_with_valid_hex() {
    let root = std::env::temp_dir().join(format!("prieco_daily_salt_regen_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    std::env::set_current_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());

    let today = OffsetDateTime::now_utc().date();
    let corrupt_content = format!("{}:not_valid_hex_zzzz", today);

    if let Some(parent) = Path::new(DAILY_SALT_FILE).parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(DAILY_SALT_FILE, &corrupt_content).unwrap();

    // SAFETY: only test in this dedicated binary, set before ANALYTICS initializes.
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

    ANALYTICS.record_visitor("203.0.113.10", "UA-regen", "prieco.net", None);

    let after = fs::read_to_string(DAILY_SALT_FILE).unwrap();
    assert_ne!(after, corrupt_content);
    let (date, hex) = after.split_once(':').expect("salt file missing ':'");
    assert_eq!(date, today.to_string());
    assert_eq!(hex.len(), 64);
    assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
}
