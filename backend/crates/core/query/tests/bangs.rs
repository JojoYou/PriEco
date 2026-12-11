//! Dedicated binary verifying BANGS parsing from `{STATIC_DIR}/js/unduck/bangs.js`.

use std::{fs, path::Path, path::PathBuf};

use prieco_core_base::STATIC_DIR;
use prieco_core_query::BANGS;

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn bangs_parses_valid_entries_and_skips_incomplete_ones() {
    let root = std::env::temp_dir().join(format!("prieco_query_bangs_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    std::env::set_current_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());

    let bangs_path = Path::new(STATIC_DIR).join("js/unduck/bangs.js");
    fs::create_dir_all(bangs_path.parent().unwrap()).unwrap();

    // Mix valid entries with blocks missing t, d, or u.
    let js = concat!(
        r#"export const bangs = ["#,
        r#"{c:"Tech",d:"github.com",r:0,s:"GitHub",sc:"Coding",t:"gh",u:"https://github.com/search?q={{{s}}}"},"#,
        r#"{d:"missing-t.example",u:"https://missing-t.example/?q={{{s}}}"},"#,
        r#"{t:"nod",u:"https://missing-d.example/?q={{{s}}}"},"#,
        r#"{t:"nou",d:"missing-u.example"},"#,
        r#"{d:"en.wikipedia.org",t:"w",u:"https://en.wikipedia.org/w/index.php?search={{{s}}}"}"#,
        r#"];"#,
    );
    fs::write(&bangs_path, js).unwrap();

    assert_eq!(BANGS.len(), 2);

    let gh = BANGS.get("gh").expect("gh bang missing");
    assert_eq!(gh.t, "gh");
    assert_eq!(gh.d, "github.com");
    assert_eq!(gh.u, "https://github.com/search?q={{{s}}}");

    let wiki = BANGS.get("w").expect("w bang missing");
    assert_eq!(wiki.t, "w");
    assert_eq!(wiki.d, "en.wikipedia.org");
    assert_eq!(
        wiki.u,
        "https://en.wikipedia.org/w/index.php?search={{{s}}}"
    );

    assert!(!BANGS.contains_key("nod"));
    assert!(!BANGS.contains_key("nou"));
}
