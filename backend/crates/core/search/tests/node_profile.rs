//! Dedicated binary testing decentralized::build_node_profile() FTS keyword bloom df filter (5..=50).

use std::{fs, path::PathBuf};

use prieco_core_base::url_to_id;
use prieco_core_index::{TANTIVY_INDEX, TANTIVY_READER, TANTIVY_WRITER};
use prieco_core_search::decentralized::build_node_profile;

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn build_node_profile_inserts_only_terms_with_doc_freq_between_5_and_50() {
    let root = std::env::temp_dir().join(format!("prieco_node_profile_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    std::env::set_current_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());

    // SAFETY: only test in this dedicated binary, set before global index statics initialize.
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

    let schema = TANTIVY_INDEX.schema();
    let doc_id_f = schema.get_field("doc_id").unwrap();
    let domain_id_f = schema.get_field("domain_id").unwrap();
    let title_f = schema.get_field("title").unwrap();
    let desc_f = schema.get_field("description").unwrap();
    let content_f = schema.get_field("content").unwrap();
    let kw_f = schema.get_field("keywords").unwrap();
    let lang_f = schema.get_field("lang").unwrap();
    let loc_f = schema.get_field("loc").unwrap();
    let date_f = schema.get_field("date").unwrap();
    let safe_f = schema.get_field("safe_s").unwrap();
    let intent_f = schema.get_field("intent").unwrap();

    // Index 51 docs in one commit so everything lives in a single segment:
    // - "df4token":  df = 4  (excluded, < 5)
    // - "df5token":  df = 5  (included, == 5)
    // - "df50token": df = 50 (included, == 50)
    // - "df51token": df = 51 (excluded, > 50)
    {
        let mut writer = TANTIVY_WRITER.lock();
        for i in 0..51u64 {
            let mut words = vec!["df51token"];
            if i < 50 {
                words.push("df50token");
            }
            if i < 5 {
                words.push("df5token");
            }
            if i < 4 {
                words.push("df4token");
            }
            let content = words.join(" ");
            writer
                .add_document(tantivy::doc!(
                    doc_id_f => i + 1,
                    domain_id_f => 1u64,
                    title_f => "",
                    desc_f => "",
                    content_f => content,
                    kw_f => "",
                    lang_f => "en",
                    loc_f => "us",
                    date_f => 260101i64,
                    safe_f => false,
                    intent_f => 5u64
                ))
                .unwrap();
        }
        writer.commit().unwrap();
    }

    // Merge if multi-threaded writer produced >1 segment, then reload reader.
    let segs = TANTIVY_INDEX.searchable_segment_ids().unwrap();
    if segs.len() > 1 {
        TANTIVY_WRITER.lock().merge(&segs).wait().unwrap();
    }
    TANTIVY_READER.reload().unwrap();
    assert_eq!(TANTIVY_READER.searcher().segment_readers().len(), 1);

    let profile = build_node_profile([42; 32]);
    assert_eq!(profile.node_id, [42; 32]);

    assert!(
        profile.keyword.contains(url_to_id("df5token")),
        "df=5 boundary term must be included in bloom"
    );
    assert!(
        profile.keyword.contains(url_to_id("df50token")),
        "df=50 boundary term must be included in bloom"
    );
    assert!(
        !profile.keyword.contains(url_to_id("df4token")),
        "df=4 term must be excluded from bloom"
    );
    assert!(
        !profile.keyword.contains(url_to_id("df51token")),
        "df=51 term must be excluded from bloom"
    );

    // Exactly 2 terms inserted -> at most 6 bits set in the 4096-bit bloom filter
    let ones: u32 = profile.keyword.bits.iter().map(|b| b.count_ones()).sum();
    assert!(
        (2..=6).contains(&ones),
        "unexpected bloom bit count: {ones}"
    );
}
