//! Tests for rendered pages in src/routes/pages.rs:
//! archive blobs (`view_blob`), blog & RSS (`blog`, `blog_post`, `rss_feed`),
//! and Handlebars template-rendered pages mounted against the real `frontend/templates`.

use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use prieco_core::{ANALYTICS, BLOG_POSTS_DIR, PRIECO_BLOBS, Stage, TEMPLATES_DIR};
use rocket::{
    http::{ContentType, Cookie, Header, Status},
    routes,
};

use crate::support::{
    WithHost, async_client_with_templates, client, client_with_template_dir, client_with_templates,
    init, templates_dir, unique_u64,
};
use crate::web::routes::pages::{
    architecture, blog, blog_post, ext_privacy, goggles, index, privacy, roadmap, rss_feed,
    settings_htmls, stats, submit, thanks, view_blob,
};

static BLOG_LOCK: Mutex<()> = Mutex::new(());

/* ───────────────────────────── archive blobs (view_blob) ───────────────────────────── */

fn encode_blob_payload(tags: &[(u8, &[&[u8]])]) -> Vec<u8> {
    let mut buf = Vec::new();
    for (tag, tokens) in tags {
        buf.push(*tag);
        for tok in *tokens {
            buf.push(tok.len() as u8);
            buf.extend_from_slice(tok);
        }
        buf.extend_from_slice(&[255, 255, 255, 255]);
    }
    buf
}

struct BlobCleanup(Vec<u64>);

impl Drop for BlobCleanup {
    fn drop(&mut self) {
        for id in &self.0 {
            let _ = PRIECO_BLOBS.blobs_ks.remove(id.to_le_bytes());
        }
    }
}

#[test]
fn view_blob_missing_id_is_not_found() {
    let c = client(routes![view_blob]);
    let missing = unique_u64();
    let r = c.get(format!("/archive/{}", missing)).dispatch();
    assert_eq!(r.status(), Status::NotFound);
}

#[test]
fn view_blob_renders_uncompressed_and_zstd_compressed_html() {
    init();
    let payload = encode_blob_payload(&[
        (b'1', &[b"Hi", b"1!"]),
        (b'p', &[b"foo", b"bar"]),
        (b'i', &[b"a.c", b"om"]),
        (b'h', &[b"x.o", b"rg"]),
    ]);

    let mut raw_blob = vec![0u8];
    raw_blob.extend_from_slice(&payload);

    let mut zstd_blob = vec![1u8];
    zstd_blob.extend_from_slice(&zstd::stream::encode_all(Cursor::new(&payload), 0).unwrap());

    let raw_id = unique_u64();
    let zstd_id = unique_u64();
    let _cleanup = BlobCleanup(vec![raw_id, zstd_id]);

    PRIECO_BLOBS
        .blobs_ks
        .insert(raw_id.to_le_bytes(), &raw_blob)
        .unwrap();
    PRIECO_BLOBS
        .blobs_ks
        .insert(zstd_id.to_le_bytes(), &zstd_blob)
        .unwrap();

    let c = client(routes![view_blob]);
    let mut rendered_bodies = Vec::new();
    for id in [raw_id, zstd_id] {
        let r = c.get(format!("/archive/{}", id)).dispatch();
        assert_eq!(r.status(), Status::Ok);
        assert_eq!(r.content_type(), Some(ContentType::HTML));
        let html = r.into_string().unwrap();

        assert!(
            html.contains(&format!("<title>PriEco Document: {}</title>", id)),
            "{}",
            html
        );
        assert!(
            html.contains("<div><strong>[h1]</strong><br><span>Hi 1!</span></div>"),
            "{}",
            html
        );
        assert!(
            html.contains("<div><strong>[p]</strong><br><span>foo bar</span></div>"),
            "{}",
            html
        );
        assert!(
            html.contains(
                "<div><strong>[img_src]</strong><br><img src=\"/proxy?u=a.com\" /></div>"
            ),
            "{}",
            html
        );
        assert!(
            html.contains(
                "<div><strong>[a_href]</strong><a href=\"x.org\" target=\"_blank\">x.org</a></div>"
            ),
            "{}",
            html
        );

        let body_start = html.find("<body>").unwrap();
        rendered_bodies.push(html[body_start..].to_string());
    }

    assert_eq!(rendered_bodies[0], rendered_bodies[1]);
}

/* ───────────────────────────── blog & RSS ───────────────────────────── */

struct SandboxTemplatesGuard(PathBuf);

impl Drop for SandboxTemplatesGuard {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn setup_sandbox_blog() -> (SandboxTemplatesGuard, PathBuf) {
    let root = init();
    let sandbox_tpl_root = root.join(TEMPLATES_DIR);
    let _ = fs::remove_dir_all(root.join("frontend"));
    let blog_posts_path = root.join(BLOG_POSTS_DIR);
    fs::create_dir_all(&blog_posts_path).unwrap();

    // Copy real layout & blog index templates from repo into sandbox
    let real_tpl = templates_dir();
    for rel in [
        "shared/header.html.hbs",
        "shared/footer.html.hbs",
        "web/blog/index.html.hbs",
        "web/blog/post.html.hbs",
    ] {
        let dst = sandbox_tpl_root.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::copy(real_tpl.join(rel), dst).unwrap();
    }

    fs::write(
        blog_posts_path.join("alpha.md"),
        r#"---
title: Older Post
date: 2026-01-10
desc: First post description
image: /static/img/blog/alpha.png
---

## Alpha intro

Alpha body content

## Custom anchor {#alpha-custom}

Second **section**
"#,
    )
    .unwrap();

    fs::write(
        blog_posts_path.join("beta.md"),
        "---\r\ntitle: Newer Post\r\ndate: 2026-09-20\r\ndesc: Second post description\r\n---\r\n\r\nBeta main body\r\n",
    )
    .unwrap();

    fs::write(blog_posts_path.join("no_meta.md"), "No metadata body").unwrap();

    // Non-.md files must be ignored by both /blog and /blog/rss.xml
    fs::write(blog_posts_path.join("notes.txt"), "not a blog post").unwrap();
    fs::write(blog_posts_path.join("old.html.hbs"), "old template post").unwrap();
    // File name outside the slug allowlist must be skipped
    fs::write(blog_posts_path.join("bad.name.md"), "Bad name body").unwrap();

    (
        SandboxTemplatesGuard(root.join("frontend")),
        sandbox_tpl_root,
    )
}

#[test]
fn blog_rss_feed_formats_orders_and_renders_markdown() {
    let _lock = BLOG_LOCK.lock().unwrap();
    let (_cleanup, _tpl_dir) = setup_sandbox_blog();

    let c = client(routes![rss_feed]);
    let r = c.get("/blog/rss.xml").dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::XML));
    let xml = r.into_string().unwrap();

    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    assert!(xml.contains("<rss version=\"2.0\""));
    assert!(xml.contains("<title>PriEco Blog</title>"));
    assert!(xml.contains("<link>https://prieco.net/blog/beta</link>"));
    assert!(xml.contains("<link>https://prieco.net/blog/alpha</link>"));
    assert!(xml.contains("<title><![CDATA[Untitled]]></title>"));
    assert!(xml.contains("<description><![CDATA[Empty description]]></description>"));
    assert!(!xml.contains("notes.txt"), "non-.md should be skipped");
    assert!(
        !xml.contains("old template post"),
        "non-.md should be skipped"
    );
    assert!(!xml.contains("Bad name body"), "bad slug should be skipped");

    // Descending date order: 2026-09-20 (beta) before 2026-01-10 (alpha)
    let beta_pos = xml.find("<title><![CDATA[Newer Post]]></title>").unwrap();
    let alpha_pos = xml.find("<title><![CDATA[Older Post]]></title>").unwrap();
    assert!(beta_pos < alpha_pos, "RSS items not sorted newest first");

    // Full rendered Markdown, CRLF front matter parsed
    assert!(xml.contains("<p>Alpha body content</p>"), "{}", xml);
    assert!(xml.contains("<strong>section</strong>"), "{}", xml);
    assert!(xml.contains("<p>Beta main body</p>"), "{}", xml);
    assert!(xml.contains("<p>No metadata body</p>"), "{}", xml);
    assert!(!xml.contains("title: Newer Post"), "{}", xml);
}

#[test]
fn blog_index_and_post_routes_render_and_handle_missing_or_traversal() {
    let _lock = BLOG_LOCK.lock().unwrap();
    let (_cleanup, tpl_dir) = setup_sandbox_blog();

    let c = client_with_template_dir(&tpl_dir, routes![blog, blog_post]);

    // GET /blog
    let r = c.get("/blog").with_host("prieco.net").dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::HTML));
    let html = r.into_string().unwrap();
    assert!(html.contains("PriEco Blog"));
    assert!(html.contains("Untitled"));
    assert!(!html.contains("notes.txt"));
    let beta_pos = html.find("Newer Post").unwrap();
    let alpha_pos = html.find("Older Post").unwrap();
    assert!(beta_pos < alpha_pos, "blog index not sorted newest first");

    // GET /blog/alpha
    let r = c.get("/blog/alpha").with_host("prieco.net").dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::HTML));
    let post_html = r.into_string().unwrap();
    assert!(post_html.contains("<h1>Older Post</h1>"));
    assert!(post_html.contains("2026-01-10 &mdash; First post description"));
    assert!(post_html.contains("<p>Alpha body content</p>"));
    assert!(post_html.contains(r#"src="/static/img/blog/alpha.png""#));
    assert!(post_html.contains(r#"<h2 id="alpha-intro">Alpha intro</h2>"#));
    assert!(post_html.contains(r#"<h2 id="alpha-custom">Custom anchor</h2>"#));
    assert!(post_html.contains(r##"<a href="#alpha-intro">&rsaquo; Alpha intro</a>"##));
    assert!(post_html.contains(r##"<a href="#alpha-custom">&rsaquo; Custom anchor</a>"##));
    assert!(!post_html.contains("title: Older Post"));

    // No image, no headings: no hero, no sidebar
    let r = c.get("/blog/beta").with_host("prieco.net").dispatch();
    assert_eq!(r.status(), Status::Ok);
    let post_html = r.into_string().unwrap();
    assert!(post_html.contains("<h1>Newer Post</h1>"));
    assert!(!post_html.contains("hero-image"));
    assert!(!post_html.contains("content-sidebar"));

    // GET /blog/<missing>
    let r = c
        .get("/blog/does-not-exist")
        .with_host("prieco.net")
        .dispatch();
    assert_eq!(r.status(), Status::NotFound);
    assert_eq!(r.into_string().unwrap(), "Blog post not found");

    // Path traversal probes must never succeed
    for probe in [
        "/blog/..%2Findex",
        "/blog/..%2F..%2Fetc%2Fpasswd",
        "/blog/..%5Cgoggles",
        "/blog/bad.name",
        "/blog/alpha%00",
        "/blog/old.html.hbs",
    ] {
        let r = c.get(probe).with_host("prieco.net").dispatch();
        assert_ne!(
            r.status(),
            Status::Ok,
            "traversal probe succeeded: {}",
            probe
        );
    }
}

/* ───────────────────────────── template-rendered pages ───────────────────────────── */

#[test]
fn index_records_visitor() {
    init();
    let c = client_with_templates(routes![index]);

    ANALYTICS.flush();
    let (visitors_before, _, pageviews_before, _) = ANALYTICS.visitor_stats();
    let unique_ip = format!("198.51.100.{}", (unique_u64() % 250) + 1);

    let r = c
        .get("/")
        .with_host("prieco.net")
        .header(Header::new("CF-Connecting-IP", unique_ip))
        .header(Header::new(
            "User-Agent",
            "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
        ))
        .cookie(Cookie::new("loc", "sk"))
        .dispatch();
    assert_eq!(r.status(), Status::Ok);

    ANALYTICS.flush();
    let (visitors_after, _, pageviews_after, _) = ANALYTICS.visitor_stats();
    assert!(
        pageviews_after > pageviews_before,
        "pageviews did not increment: {} -> {}",
        pageviews_before,
        pageviews_after
    );
    assert!(
        visitors_after > visitors_before,
        "visitors did not increment: {} -> {}",
        visitors_before,
        visitors_after
    );
}

#[test]
fn index_requires_client_ip_and_renders_shortcuts_and_no_js_settings() {
    let c = client_with_templates(routes![index]);

    // Without ClientIp -> 400
    let r = c.get("/").with_host("prieco.net").dispatch();
    assert_eq!(r.status(), Status::BadRequest);

    // Shortcuts cookie: skips index 0, decodes name/url, truncates >10 chars (incl. Unicode) to 7 + "...",
    // renders /proxy?u=... favicon, and ignores malformed entries without '='
    let raw_shortcuts = [
        "dummy=dummy".to_string(),
        format!(
            "{}={}",
            urlencoding::encode("Short"),
            urlencoding::encode("https://example.org/path")
        ),
        format!(
            "{}={}",
            urlencoding::encode("Žluťoučký12"),
            urlencoding::encode("https://unicode.example/")
        ),
        format!(
            "{}={}",
            urlencoding::encode("1234567890"),
            urlencoding::encode("https://exactten.example/")
        ),
        "malformed_without_equals".to_string(),
    ]
    .join(",");

    let r = c
        .get("/")
        .with_host("prieco.net")
        .header(Header::new("CF-Connecting-IP", "8.8.8.8"))
        .cookie(Cookie::new(
            "shortcuts",
            urlencoding::encode(&raw_shortcuts).into_owned(),
        ))
        .dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::HTML));
    let html = r.into_string().unwrap();

    // Default JS mode uses placeholder div
    assert!(html.contains(r#"<div id="js_load_settings"></div>"#));
    assert!(!html.contains("dummy=dummy"));
    assert!(!html.contains("malformed_without_equals"));
    assert!(html.contains(r#"<p class="sh_txt">Short</p>"#));
    assert!(html.contains(r#"<p class="sh_txt">Žluťouč...</p>"#));
    assert!(html.contains(r#"<p class="sh_txt">1234567890</p>"#));
    // Handlebars HTML-escapes `=` in `{{this.icon}}` to `&#x3D;`
    assert!(
        html.contains(
            "/proxy?u&#x3D;https%3A%2F%2Ffav.prieco.net%2Ficon%3Furl%3Dexample.org%26size%3D32"
        ),
        "proxied favicon missing from rendered HTML"
    );

    // No-JS mode renders inline settings partial instead of JS loader
    let r = c
        .get("/")
        .with_host("prieco.net")
        .header(Header::new("CF-Connecting-IP", "8.8.8.8"))
        .cookie(Cookie::new("js", "1"))
        .dispatch();
    assert_eq!(r.status(), Status::Ok);
    let no_js_html = r.into_string().unwrap();
    assert!(!no_js_html.contains(r#"<div id="js_load_settings"></div>"#));
    assert!(no_js_html.contains(r#"<form action="/settings_update" method="POST">"#));
    assert!(no_js_html.contains(r#"class="settings-save""#));
}

#[test]
fn settings_htmls_computes_prieco_user_stats() {
    let c = client_with_templates(routes![settings_htmls]);

    // Default (no cookies): 1 / 1 * 100 = 100.00
    let r = c.get("/settings_html").with_host("prieco.net").dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert!(r.into_string().unwrap().contains(">100.00 %<"));

    // 3 / 4 * 100 = 75.00
    let r = c
        .get("/settings_html")
        .with_host("prieco.net")
        .cookie(Cookie::new("prieco_searches", "3"))
        .cookie(Cookie::new("all_searches", "4"))
        .dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert!(r.into_string().unwrap().contains(">75.00 %<"));

    // `index` cookie forces 100.0 regardless of search counters
    let r = c
        .get("/settings_html")
        .with_host("prieco.net")
        .cookie(Cookie::new("index", "1"))
        .cookie(Cookie::new("prieco_searches", "1"))
        .cookie(Cookie::new("all_searches", "10"))
        .dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert!(r.into_string().unwrap().contains(">100.0 %<"));

    // Malformed numeric cookies fall back to 1 / 1 * 100 = 100.00
    let r = c
        .get("/settings_html")
        .with_host("prieco.net")
        .cookie(Cookie::new("prieco_searches", "notanumber"))
        .cookie(Cookie::new("all_searches", "also_bad"))
        .dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert!(r.into_string().unwrap().contains(">100.00 %<"));
}

#[test]
fn stats_page_renders_seeded_analytics() {
    let c = client_with_templates(routes![stats]);

    ANALYTICS.record_query();
    ANALYTICS.record_api_request();
    ANALYTICS.record_latency(Stage::Core, Duration::from_millis(12));
    ANALYTICS.count("p2p_served");
    ANALYTICS.record_worker_batch("203.0.113.10", 15, 4096);
    ANALYTICS.flush();

    let r = c
        .get("/stats")
        .with_host("prieco.net")
        .header(Header::new("CF-Connecting-IP", "8.8.8.8"))
        .dispatch();
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::HTML));
    let html = r.into_string().unwrap();
    assert!(html.contains("<title>Stats</title>"));
    assert!(html.contains("searches today"));
    assert!(html.contains("Engagement rate"));
    assert!(html.contains("Mini crawler"));

    // Missing ClientIp -> 400
    let r = c.get("/stats").with_host("prieco.net").dispatch();
    assert_eq!(r.status(), Status::BadRequest);
}

#[test]
fn static_template_pages_render_successfully() {
    let c = client_with_templates(routes![
        privacy,
        ext_privacy,
        submit,
        roadmap,
        thanks,
        architecture,
    ]);

    let cases: &[(&str, &str)] = &[
        ("/privacy", "We give you full control"),
        ("/privacy-ext", "PriEco Web Discovery"),
        ("/submit", r#"<form action="/submit" method="POST">"#),
        ("/roadmap", "<h1 class=\"title\">Roadmap</h1>"),
        ("/thanks", "THANK YOU"),
        ("/architecture", "<title>Architecture</title>"),
    ];

    for &(path, needle) in cases {
        let r = c.get(path).with_host("prieco.net").dispatch();
        assert_eq!(r.status(), Status::Ok, "{}", path);
        assert_eq!(r.content_type(), Some(ContentType::HTML), "{}", path);
        let body = r.into_string().unwrap();
        assert!(body.contains(needle), "{} missing {:?}", path, needle);
    }
}

#[tokio::test]
async fn goggles_page_renders_through_async_client() {
    let c = async_client_with_templates(routes![goggles]).await;

    let r = c.get("/goggles").with_host("prieco.net").dispatch().await;
    assert_eq!(r.status(), Status::Ok);
    assert_eq!(r.content_type(), Some(ContentType::HTML));
    let body = r.into_string().await.unwrap();
    assert!(body.contains("<h1 class=\"title\">Goggles</h1>"));
    assert!(body.contains(r#"action="/goggles/apply""#));
    assert!(body.contains(r#"<script src="/static/js/goggles.js"></script>"#));

    let r = c
        .get("/goggles")
        .with_host("prieco.net")
        .cookie(Cookie::new("js", "1"))
        .dispatch()
        .await;
    assert_eq!(r.status(), Status::Ok);
    let no_js_body = r.into_string().await.unwrap();
    assert!(no_js_body.contains("Apply Goggles"));
    assert!(!no_js_body.contains(r#"<script src="/static/js/goggles.js"></script>"#));
}

// Keep unused Path import check clean by asserting templates_dir exists
#[test]
fn templates_dir_helper_points_to_real_templates() {
    assert!(Path::new(&templates_dir()).join("home.html.hbs").is_file());
}
