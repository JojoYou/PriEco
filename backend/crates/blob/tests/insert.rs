//! Tests for `prieco_blob::run` with a temp import directory and temp storages.

use std::{
    fs,
    path::{Path, PathBuf},
};

use flate2::{Compression, write::GzEncoder};
use prieco_core_meta::PRIECO_BLOBS;

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tar_gz(path: &Path, entries: &[(String, Vec<u8>)]) {
    let file = fs::File::create(path).unwrap();
    let mut builder = tar::Builder::new(GzEncoder::new(file, Compression::default()));
    for (name, data) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, name, data.as_slice())
            .unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap();
}

#[test]
fn run_imports_archives_into_blob_storage() {
    let root = std::env::temp_dir().join(format!("prieco_blob_insert_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    std::env::set_current_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());
    let import = root.join("import");

    // SAFETY: only test in this binary, set before any Lazy global initializes.
    unsafe {
        std::env::set_var("PRIECO_IP", "127.0.0.1");
        std::env::set_var("PRIECO_PORT", "8080");
        std::env::set_var("PRIECO_TANTIVY", root.join("idx/tantivy"));
        std::env::set_var("PRIECO_META", root.join("idx/meta"));
        std::env::set_var("PRIECO_VECTOR", root.join("idx/vectors"));
        std::env::set_var("PRIECO_BLOB", root.join("idx/blob"));
        std::env::set_var("PRIECO_WORKERS", "1");
        std::env::set_var("PRIECO_ZSTD_DICT", root.join("idx/no_dictionary.dict"));
        std::env::set_var("PRIECO_BLOB_IMPORT", &import);
    }

    prieco_blob::run();
    assert!(import.is_dir());

    let text: Vec<u8> = (0..300u32).map(|i| (i * 7919 % 251) as u8).collect();
    let compressed: Vec<u8> = text.iter().rev().copied().collect();
    let dir = import.join("a");
    fs::create_dir_all(&dir).unwrap();
    tar_gz(
        &dir.join("one.tar.gz"),
        &[
            (String::from("11.txt"), text.clone()),
            (String::from("12.zst"), compressed.clone()),
            (String::from("13.html"), text.clone()),
        ],
    );
    fs::write(dir.join("readme.md"), "not an archive").unwrap();
    prieco_blob::run();
    let blob = |id: u64| {
        PRIECO_BLOBS
            .blobs_ks
            .get(id.to_le_bytes())
            .unwrap()
            .map(|v| v.to_vec())
    };
    assert_eq!(blob(11), Some([&[0u8][..], &text].concat()));
    assert_eq!(blob(12), Some([&[1u8][..], &compressed].concat()));
    assert_eq!(blob(13), None);
    assert!(!dir.exists());

    let dir = import.join("b");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("tiny.tar.gz"), [b'x'; 10]).unwrap();
    prieco_blob::run();
    assert!(!dir.exists());

    let dir = import.join("c");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("hundred.tar.gz"), [b'x'; 100]).unwrap();
    prieco_blob::run();
    assert!(dir.join("hundred.tar.gz").exists());
    fs::remove_dir_all(&dir).unwrap();

    let dir = import.join("d");
    fs::create_dir_all(&dir).unwrap();
    let entries: Vec<(String, Vec<u8>)> = (1..=1000)
        .map(|id| (format!("{}.txt", 1000 + id), vec![b'a']))
        .collect();
    tar_gz(&dir.join("many.tar.gz"), &entries);
    prieco_blob::run();
    assert!(dir.join("many.tar.gz").exists());
}
