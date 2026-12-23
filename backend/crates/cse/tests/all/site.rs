//! Tests for src/site.rs: run, owners, secrets, settings, pins, query, theme, touch.

use prieco_cse::{Pin, Site, delete, get, of_owner, pinned, run, search_query, theme_css, touch};

use crate::support::{init, unique};

/// Valid whole web draft.
fn web() -> Site {
    Site {
        name: String::from("Name"),
        web: true,
        theme: String::from("system"),
        lang: String::from("all"),
        loc: String::from("all"),
        per_page: 20,
        ..Default::default()
    }
}

/// Valid draft of `hosts`.
fn sites(hosts: &[&str]) -> Site {
    Site {
        hosts: hosts.iter().map(|h| h.to_string()).collect(),
        web: false,
        ..web()
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/* ───────────────────────────── run / of_owner / delete ───────────────────────────── */

#[test]
fn first_run_creates_site_with_random_slug() {
    init();
    let owner = unique("owner");

    let (site, new_urls) = run(
        &owner,
        sites(&["https://www.Example.com/path", "", "example.com"]),
    )
    .unwrap();
    assert_eq!(site.slug.len(), 10);
    assert!(
        site.slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    );
    assert_eq!(site.owner, owner);
    assert_eq!(site.hosts, vec!["example.com"]);
    assert_eq!(new_urls, vec!["https://example.com/"]);
    assert!((now() - site.last_used).abs() < 60);
    assert_eq!(get(&site.slug), Some(site.clone()));
    assert_eq!(of_owner(&owner), Some(site));
}

#[test]
fn empty_owner_creates_site_with_new_secret() {
    init();

    let (site, _) = run("", web()).unwrap();
    assert_eq!(site.owner.len(), 32);
    assert_eq!(of_owner(&site.owner), Some(site.clone()));
    assert_ne!(run("", web()).unwrap().0.owner, site.owner);
}

#[test]
fn owner_has_one_site_and_later_runs_update_it() {
    init();
    let owner = unique("owner");

    let (first, _) = run(&owner, sites(&["a.com"])).unwrap();
    let (second, new_urls) = run(
        &owner,
        Site {
            name: String::from("New"),
            ..sites(&["a.com", "b.com"])
        },
    )
    .unwrap();

    assert_eq!(second.slug, first.slug);
    assert_eq!(second.name, "New");
    assert_eq!(new_urls, vec!["https://b.com/"]);
}

#[test]
fn owners_get_their_own_slugs() {
    init();
    assert_ne!(
        run(&unique("owner"), web()).unwrap().0.slug,
        run(&unique("owner"), web()).unwrap().0.slug
    );
}

#[test]
fn draft_cannot_choose_slug_or_owner() {
    init();
    let owner = unique("owner");
    let (site, _) = run(
        &owner,
        Site {
            slug: String::from("chosen"),
            owner: String::from("thief"),
            ..web()
        },
    )
    .unwrap();
    assert_ne!(site.slug, "chosen");
    assert_eq!(site.owner, owner);
}

#[test]
fn bad_draft_saves_nothing() {
    init();
    let owner = unique("owner");
    assert!(run(&owner, sites(&[])).is_err());
    assert_eq!(of_owner(&owner), None);
}

#[test]
fn delete_removes_only_owners_site() {
    init();
    let (owner, other) = (unique("owner"), unique("owner"));
    let (mine, _) = run(&owner, web()).unwrap();
    let (theirs, _) = run(&other, web()).unwrap();

    delete(&owner);
    assert_eq!(get(&mine.slug), None);
    assert!(get(&theirs.slug).is_some());
}

/* ───────────────────────────── settings checks ───────────────────────────── */

#[test]
fn run_cleans_valid_settings_and_keeps_identity() {
    init();
    let owner = unique("owner");
    let (first, _) = run(&owner, web()).unwrap();

    let (site, _) = run(
        &owner,
        Site {
            slug: String::from("other"),
            owner: String::from("thief"),
            last_used: 5,
            name: String::from("  My Site  "),
            logo: String::from("https://example.com/logo.png"),
            hosts: vec![
                String::from("Blog.example.com"),
                String::from("docs.example.com"),
            ],
            accent: String::from("#1A73E8"),
            lang: String::from("en"),
            per_page: 10,
            newtab: true,
            rules: String::from("$boost=2,site=docs.example.com"),
            pins: String::from("price | https://example.com/p | Prices\n\n"),
            ..web()
        },
    )
    .unwrap();

    assert_eq!(
        (&site.slug, &site.owner, site.last_used),
        (&first.slug, &owner, first.last_used)
    );
    assert_eq!(site.name, "My Site");
    assert_eq!(site.hosts, vec!["blog.example.com", "docs.example.com"]);
    assert_eq!(site.accent, "#1a73e8");
    assert_eq!(site.per_page, 10);
    assert!(site.newtab);
    assert_eq!(site.pins, "price | https://example.com/p | Prices");
}

#[test]
fn run_rejects_bad_values_and_changes_nothing() {
    init();
    let owner = unique("owner");
    let (original, _) = run(
        &owner,
        Site {
            name: String::from("Old"),
            ..sites(&["example.com"])
        },
    )
    .unwrap();

    let cases = vec![
        Site {
            name: String::new(),
            ..web()
        },
        Site {
            name: "x".repeat(61),
            ..web()
        },
        Site {
            name: String::from("<b>"),
            ..web()
        },
        Site {
            logo: String::from("http://example.com/logo.png"),
            ..web()
        },
        Site {
            logo: String::from("javascript:alert(1)"),
            ..web()
        },
        sites(&[]),
        sites(&["localhost"]),
        sites(&["exa mple.com"]),
        Site {
            hosts: (0..51).map(|i| format!("h{i}.example.com")).collect(),
            ..web()
        },
        Site {
            theme: String::from("neon"),
            ..web()
        },
        Site {
            accent: String::from("red"),
            ..web()
        },
        Site {
            background: String::from("#fff"),
            ..web()
        },
        Site {
            text: String::from("#000;}body{x"),
            ..web()
        },
        Site {
            lang: String::from("english"),
            ..web()
        },
        Site {
            loc: String::from("u1"),
            ..web()
        },
        Site {
            per_page: 15,
            ..web()
        },
        Site {
            rules: "x".repeat(20_001),
            ..web()
        },
        Site {
            pins: String::from("keyword only"),
            ..web()
        },
        Site {
            pins: String::from("k | javascript:alert(1)"),
            ..web()
        },
        Site {
            pins: String::from("k | https://a.com | <b>"),
            ..web()
        },
        Site {
            pins: (0..51)
                .map(|i| format!("k{i} | https://a.com"))
                .collect::<Vec<_>>()
                .join("\n"),
            ..web()
        },
    ];

    for case in cases {
        assert!(run(&owner, case.clone()).is_err(), "{case:?}");
        assert_eq!(of_owner(&owner), Some(original.clone()), "{case:?}");
    }
}

/* ───────────────────────────── query / pins / theme ───────────────────────────── */

#[test]
fn site_mode_adds_site_operator_for_every_host() {
    assert_eq!(
        search_query(&sites(&["example.com", "blog.example.com"]), "  rust  "),
        "site:example.com site:blog.example.com rust"
    );
    assert_eq!(
        search_query(
            &Site {
                hosts: vec![String::from("a.com")],
                ..web()
            },
            "rust"
        ),
        "rust"
    );
}

#[test]
fn pinned_matches_keyword_in_query() {
    let site = Site {
        pins: String::from("pricing | https://a.com/p | Prices\ndocs | https://a.com/d"),
        ..Default::default()
    };

    assert_eq!(
        pinned(&site, "Pricing plans"),
        vec![Pin {
            title: String::from("Prices"),
            url: String::from("https://a.com/p")
        }]
    );
    assert_eq!(pinned(&site, "docs")[0].title, "https://a.com/d");
    assert!(pinned(&site, "other").is_empty());
}

#[test]
fn theme_css_uses_only_set_colors() {
    assert_eq!(theme_css(&Site::default()), "");

    let css = theme_css(&Site {
        accent: String::from("#1a73e8"),
        ..Default::default()
    });
    assert!(css.contains("color:#1a73e8;}"));
    assert!(!css.contains("background"));
    assert!(!css.contains("drop-shadow"));
}

/* ───────────────────────────── touch ───────────────────────────── */

#[test]
fn touch_of_fresh_site_keeps_time() {
    init();
    let (site, _) = run(&unique("owner"), web()).unwrap();

    touch(&site.slug);
    assert_eq!(get(&site.slug).unwrap().last_used, site.last_used);
}
