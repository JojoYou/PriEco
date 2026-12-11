//! Dedicated binary verifying DAILY_SALT_FILE reuse when valid for today.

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
fn daily_salt_file_for_today_is_reused_without_overwriting() {
    let root = std::env::temp_dir().join(format!("prieco_daily_salt_reuse_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    std::env::set_current_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());

    let today = OffsetDateTime::now_utc().date();
    let fixed_hex = "0123456789abcdef".repeat(4);
    let expected_content = format!("{}:{}", today, fixed_hex);

    if let Some(parent) = Path::new(DAILY_SALT_FILE).parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(DAILY_SALT_FILE, &expected_content).unwrap();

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

    // Initializing ANALYTICS loads the salt via generate_analytics_salt(today).
    ANALYTICS.record_visitor("203.0.113.9", "UA-salt", "prieco.net", None);

    let after = fs::read_to_string(DAILY_SALT_FILE).unwrap();
    assert_eq!(
        after, expected_content,
        "valid today salt file must be reused verbatim"
    );
}
