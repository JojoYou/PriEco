//! Tests for search helpers: search_endpoint::UserQtPrefs, discover, news and yadore API guards.

use std::{fs, hash::Hasher};

use aes_gcm::{
    Aes256Gcm, Key, Nonce,
    aead::{Aead, KeyInit},
};
use prieco_core::{IMG_CACHE_DIR, PRIECO_META, favicon_url, url_to_domain_id, url_to_id};
use rocket::{
    get,
    http::{Cookie, CookieJar},
    routes,
};
use twox_hash::XxHash64;

use crate::support::{client, init, unique, unique_u64};
use crate::web::functions::{
    additional::discover::discover_and_ping_domains,
    remote_api::{img, news, yadore},
    search_endpoint::{UserQtPrefs, get_user_qt_prefs},
};

/* ───────────────────────────── UserQtPrefs ───────────────────────────── */

fn prefs(boost: &[&str], downrank: &[&str], discard: &[&str]) -> UserQtPrefs {
    UserQtPrefs {
        boost: boost.iter().map(|s| s.to_string()).collect(),
        downrank: downrank.iter().map(|s| s.to_string()).collect(),
        discard: discard.iter().map(|s| s.to_string()).collect(),
    }
}

fn did(d: &str) -> u64 {
    url_to_domain_id(&format!("https://{}/", d))
}

#[test]
fn qt_empty_prefs_give_empty_rules() {
    let r = UserQtPrefs::default().into_goggle_rules();
    assert!(r.boost.is_empty() && r.downrank.is_empty() && r.discard.is_empty());
    assert!(r.important.is_empty() && r.path.is_empty());
    assert!(!r.discard_by_default);
}

#[test]
fn qt_boost_adds_apex_and_www() {
    let r = prefs(&["example.com"], &[], &[]).into_goggle_rules();
    assert_eq!(r.boost.len(), 2);
    assert_eq!(r.boost[&did("example.com")], 3.0);
    assert_eq!(r.boost[&did("www.example.com")], 3.0);
}

#[test]
fn qt_www_domain_is_not_doubled() {
    let r = prefs(&["www.example.com"], &[], &[]).into_goggle_rules();
    assert_eq!(r.boost.len(), 1);
    assert!(r.boost.contains_key(&did("www.example.com")));
}

#[test]
fn qt_downrank_and_discard() {
    let r = prefs(&[], &["slow.com"], &["spam.com"]).into_goggle_rules();
    assert_eq!(r.downrank[&did("slow.com")], 3.0);
    assert_eq!(r.downrank[&did("www.slow.com")], 3.0);
    assert!(r.discard.contains(&did("spam.com")));
    assert!(r.discard.contains(&did("www.spam.com")));
    assert!(r.boost.is_empty());
}

#[test]
fn qt_invalid_domains_map_to_zero_id() {
    // Documents current behaviour: garbage entries collapse onto domain id 0
    let r = prefs(&["not a domain"], &[], &[]).into_goggle_rules();
    assert!(r.boost.contains_key(&0));
}

#[test]
fn qt_serde_defaults() {
    let p: UserQtPrefs = serde_json::from_str("{}").unwrap();
    assert!(p.boost.is_empty() && p.downrank.is_empty() && p.discard.is_empty());
    let p: UserQtPrefs = serde_json::from_str(r#"{"boost":["a.com"]}"#).unwrap();
    assert_eq!(p.boost, vec!["a.com"]);
    let s = serde_json::to_string(&prefs(&["a"], &["b"], &["c"])).unwrap();
    let back: UserQtPrefs = serde_json::from_str(&s).unwrap();
    assert_eq!(
        (back.boost, back.downrank, back.discard),
        (
            vec!["a".to_string()],
            vec!["b".to_string()],
            vec!["c".to_string()]
        )
    );
}

#[get("/qt")]
fn qt_route(jar: &CookieJar<'_>) -> String {
    let p = get_user_qt_prefs(jar);
    format!("{:?}|{:?}|{:?}", p.boost, p.downrank, p.discard)
}

#[test]
fn qt_prefs_from_cookie() {
    let c = client(routes![qt_route]);
    let json = r#"{"boost":["a.com"],"downrank":["b.com"],"discard":["c.com"]}"#;

    // raw json cookie (as written by /quick_tune_update)
    let r = c
        .get("/qt")
        .cookie(Cookie::new("prieco_qt_prefs", json))
        .dispatch();
    assert_eq!(r.into_string().unwrap(), r#"["a.com"]|["b.com"]|["c.com"]"#);

    // url encoded json cookie
    let enc = urlencoding::encode(json).into_owned();
    let r = c
        .get("/qt")
        .cookie(Cookie::new("prieco_qt_prefs", enc))
        .dispatch();
    assert_eq!(r.into_string().unwrap(), r#"["a.com"]|["b.com"]|["c.com"]"#);
}

#[test]
fn qt_prefs_missing_or_invalid_cookie_is_default() {
    let c = client(routes![qt_route]);
    assert_eq!(c.get("/qt").dispatch().into_string().unwrap(), "[]|[]|[]");
    for bad in ["garbage", "%ZZ", "%FF%FE", "[1,2]", r#"{"boost":"x"}"#] {
        let r = c
            .get("/qt")
            .cookie(Cookie::new("prieco_qt_prefs", bad))
            .dispatch();
        assert_eq!(r.into_string().unwrap(), "[]|[]|[]", "{:?}", bad);
    }
}

/* ───────────────────────────── discover ───────────────────────────── */

#[tokio::test]
async fn discover_empty_queries_do_nothing() {
    init();
    for q in ["", "   ", "\"\"", "''", " \" ' \t"] {
        assert!(discover_and_ping_domains(q).await.is_empty(), "{:?}", q);
    }
}

const DISCOVER_TLDS: &[&str] = &[
    ".com",
    ".net",
    ".org",
    ".info",
    ".biz",
    ".co",
    ".io",
    ".dev",
    ".app",
    ".ai",
    ".tech",
    ".xyz",
    ".cloud",
    ".software",
    ".network",
    ".digital",
    ".me",
    ".tv",
    ".blog",
    ".design",
    ".art",
    ".media",
    ".video",
    ".news",
    ".shop",
    ".store",
    ".agency",
    ".global",
    ".online",
    ".site",
    ".pro",
    ".company",
    ".uk",
    ".de",
    ".fr",
    ".nl",
    ".eu",
    ".it",
    ".es",
    ".pl",
    ".ch",
    ".se",
    ".no",
    ".dk",
    ".fi",
    ".us",
    ".ca",
    ".mx",
    ".br",
    ".jp",
    ".cn",
    ".in",
    ".au",
    ".nz",
    ".sg",
];

struct MetaCleanup(Vec<[u8; 8]>);

impl Drop for MetaCleanup {
    fn drop(&mut self) {
        for key in &self.0 {
            let _ = PRIECO_META.meta_ks.remove(key);
        }
    }
}

#[tokio::test]
async fn discover_skips_already_indexed_domains_across_all_url_variants() {
    init();
    let base = format!("disc{}", unique_u64());
    let mut inserted_keys = Vec::with_capacity(DISCOVER_TLDS.len());

    for (i, tld) in DISCOVER_TLDS.iter().enumerate() {
        let domain = format!("{}{}", base, tld);
        let url = match i % 4 {
            0 => format!("https://{}/", domain),
            1 => format!("https://www.{}/", domain),
            2 => format!("http://{}/", domain),
            _ => format!("http://www.{}/", domain),
        };
        let key = url_to_id(&url).to_be_bytes();
        PRIECO_META.meta_ks.insert(key, b"1").unwrap();
        inserted_keys.push(key);
    }
    let _cleanup = MetaCleanup(inserted_keys);

    // Mixed case, quotes, and spaces normalize to `base` -> all 55 TLDs hit the index
    let query = format!("  \"'{}'\"  ", base.to_uppercase());
    let results = discover_and_ping_domains(&query).await;
    assert!(results.is_empty());
}

/* ───────────────────────────── img cache hit ───────────────────────────── */

fn encrypt_img_cache(query: &str, plaintext: &str) -> Vec<u8> {
    let mut key_bytes = [0u8; 32];
    let bytes = query.as_bytes();
    for i in 0..4 {
        let mut h = XxHash64::with_seed(i as u64);
        h.write(bytes);
        key_bytes[i * 8..(i + 1) * 8].copy_from_slice(&h.finish().to_le_bytes());
    }
    let key = Key::<Aes256Gcm>::try_from(&key_bytes[..]).unwrap();
    let cipher = Aes256Gcm::new(&key);
    let nonce_bytes = [7u8; 12];
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher.encrypt(&nonce, plaintext.as_bytes()).unwrap();
    let mut out = nonce_bytes.to_vec();
    out.extend_from_slice(&ciphertext);
    out
}

struct ImgCacheCleanup(String);

impl Drop for ImgCacheCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[tokio::test]
async fn img_run_reads_and_formats_encrypted_cache() {
    init();
    fs::create_dir_all(IMG_CACHE_DIR).unwrap();
    let query = unique("img_cache_query");
    let cache_path = format!("{}/{}.bin", IMG_CACHE_DIR, url_to_id(&query));
    let _cleanup = ImgCacheCleanup(cache_path.clone());

    let bing_payload = serde_json::json!({
        "results": [
            {
                "url": "https://www.example.org/gallery/sunset",
                "title": "Sunset Photo",
                "thumbnail": { "src": "https://api.resulti.org/thumb/1.jpg" },
                "properties": { "url": "https://api.resulti.org/full/1.jpg" }
            },
            {
                "title": "Missing URL item should be skipped",
                "thumbnail": { "src": "https://api.resulti.org/thumb/2.jpg" }
            },
            {
                "url": "https://photos.example.net/2",
                "thumbnail": { "src": "https://cdn.example.net/t2.png" },
                "properties": { "url": "https://cdn.example.net/f2.png" }
            }
        ]
    });
    let encrypted = encrypt_img_cache(&query, &bing_payload.to_string());
    fs::write(&cache_path, encrypted).unwrap();

    let results = img::run(&query).await;
    assert_eq!(results.len(), 2);

    assert_eq!(results[0].title, "Sunset Photo");
    assert_eq!(
        results[0].site_url,
        "https://www.example.org/gallery/sunset"
    );
    assert_eq!(results[0].site_domain, "example.org");
    assert_eq!(results[0].thumbnail, "https://proxy.prieco.net/thumb/1.jpg");
    assert_eq!(results[0].image, "https://proxy.prieco.net/full/1.jpg");
    assert_eq!(
        results[0].favicon,
        favicon_url("https://www.example.org/gallery/sunset")
    );

    assert_eq!(results[1].title, "");
    assert_eq!(results[1].site_domain, "photos.example.net");
    assert_eq!(results[1].thumbnail, "https://cdn.example.net/t2.png");
    assert_eq!(results[1].image, "https://cdn.example.net/f2.png");
    assert_eq!(
        results[1].favicon,
        favicon_url("https://photos.example.net/2")
    );
}

/* ───────────────────────────── external API guards ───────────────────────────── */

#[tokio::test]
async fn news_without_api_key_is_empty() {
    init();
    assert!(news::run("rust", "en", 10).await.is_empty());
}

#[tokio::test]
async fn yadore_without_api_key_is_an_error() {
    init();
    assert!(yadore::run("shoes", "de").await.is_err());
}

#[tokio::test]
async fn yadore_error_names_the_right_variable() {
    init();
    let err = yadore::run("shoes", "de")
        .await
        .err()
        .expect("expected an error");
    assert!(err.to_string().contains("YADORE_API_KEY"), "{}", err);
}

#[test]
fn news_alterlab_format() {
    let r: news::NewsResponse = serde_json::from_str(
        r#"{"object":"news_list","count":6,"items":[
            {"headline":"H1","url":"https://www.bbc.com/news/1","source":"bbc","source_name":"BBC News",
             "published_at":"2026-11-24T10:00:00Z","author":null,"image":"https://img.example/a.jpg?x=1&y=2",
             "snippet":"S1","category":"technology","language":"en"},
            {"headline":"H2","url":"https://npr.org/2","published_at":"bad","image":null},
            {"headline":"H3","url":"https://example.org/now","published_at":"2026-11-24T12:30:00Z","image":""},
            {"headline":"H4","url":"https://example.org/future","published_at":"2026-11-24T13:00:00Z"},
            {"headline":"H5","url":"https://example.org/59m","published_at":"2026-11-24T11:31:00Z"},
            {"headline":"H6","url":"https://example.org/days","published_at":"2026-11-21T12:00:00Z"}
        ]}"#,
    )
    .unwrap();
    let now = time::macros::datetime!(2026-11-24 12:30 UTC);
    let a = news::format_news(r, now);

    assert_eq!(a.len(), 6);
    assert_eq!(a[0].title, "H1");
    assert_eq!(a[0].domain, "BBC News");
    assert_eq!(a[0].published, "2 h ago");
    assert_eq!(a[0].description, "S1");
    assert_eq!(a[0].favicon, favicon_url("https://www.bbc.com/news/1"));
    assert_eq!(
        a[0].image,
        "/proxy?u=https%3A%2F%2Fimg.example%2Fa.jpg%3Fx%3D1%26y%3D2"
    );

    assert_eq!(a[1].domain, "npr.org");
    assert_eq!(a[1].favicon, favicon_url("https://npr.org/2"));
    assert!(a[1].published.is_empty());
    assert!(a[1].image.is_empty());
    assert!(a[1].description.is_empty());

    assert_eq!(a[2].published, "0 min ago");
    assert!(
        a[2].image.is_empty(),
        "empty image string must not be proxied"
    );

    assert_eq!(a[3].published, "0 min ago", "future timestamp clamps to 0");
    assert_eq!(a[4].published, "59 min ago");
    assert_eq!(a[5].published, "3 days ago");

    let empty: news::NewsResponse = serde_json::from_str(r#"{"object":"news_list"}"#).unwrap();
    assert!(empty.items.is_empty());
}
