//! Tests for crates/crawler/src/meta.rs (extract_metadata and its helpers)
//!
//! URLs use IP hosts (no domain -> no DNS lookup) or domains pre-seeded in
//! DOMAIN_COUNTRY_CACHE, so these tests never touch the network.

use prieco_mini_crawler::{
    meta::{DOMAIN_COUNTRY_CACHE, extract_metadata},
    mini_crawler::{HTMLResultData, WorkerBatchResponse},
    tag_data::extract_tag_data,
};
use scraper::Html;

const URL: &str = "http://127.0.0.1/page";

fn meta_at(html: &str, url: &str) -> HTMLResultData {
    let doc = Html::parse_document(html);
    let tags = extract_tag_data(&doc);
    extract_metadata(&doc, url, 0.42, &tags)
}

fn meta(html: &str) -> HTMLResultData {
    meta_at(html, URL)
}

fn page(head: &str, body: &str) -> String {
    format!("<html><head>{}</head><body>{}</body></html>", head, body)
}

/* ───────────────────────────── pass-through fields ───────────────────────────── */

#[test]
fn url_and_loading_time_are_passed_through() {
    let m = meta(&page("<title>T</title>", ""));
    assert_eq!(m.url, URL);
    assert_eq!(m.loading_time, 0.42);
}

#[test]
fn unused_fields_are_empty() {
    let m = meta(&page("<title>T</title>", ""));
    assert!(m.html.is_empty());
    assert!(m.vector.is_empty());
    assert!(m.points.is_empty());
}

#[test]
fn date_of_crawling_is_today_yymmdd() {
    let fmt = time::macros::format_description!("[year repr:last_two][month][day]");
    let before = time::OffsetDateTime::now_utc().format(fmt).unwrap();
    let m = meta(&page("<title>T</title>", ""));
    let after = time::OffsetDateTime::now_utc().format(fmt).unwrap();
    assert_eq!(m.date_of_crawling.len(), 6);
    assert!(m.date_of_crawling.chars().all(|c| c.is_ascii_digit()));
    assert!(
        m.date_of_crawling == before || m.date_of_crawling == after,
        "date {} was neither {} nor {}",
        m.date_of_crawling,
        before,
        after
    );
}

#[test]
fn tag_data_is_copied_into_result() {
    let m = meta(&page("", "<h1>Head</h1><p>Para</p>"));
    assert_eq!(m.tag_data.get("h1").unwrap(), &vec!["Head".to_string()]);
    assert_eq!(m.tag_data.get("p").unwrap(), &vec!["Para".to_string()]);
}

/* ───────────────────────────── title ───────────────────────────── */

#[test]
fn title_prefers_title_tag_over_og_site_name() {
    // og:site_name is the whole site's name: every YouTube video would be titled "YouTube"
    let m = meta(&page(
        "<meta property='og:site_name' content='Site Name'><title>Page Title</title>",
        "",
    ));
    assert_eq!(m.title, "Page Title");
}

#[test]
fn title_uses_og_site_name_without_title_tag() {
    let m = meta(&page(
        "<meta property='og:site_name' content='Site Name'>",
        "<h1>Heading</h1>",
    ));
    assert_eq!(m.title, "Site Name");
}

#[test]
fn title_empty_og_site_name_falls_back() {
    let m = meta(&page(
        "<meta property='og:site_name' content=''>",
        "<h2>Heading</h2>",
    ));
    assert_eq!(m.title, "Heading");
}

#[test]
fn title_empty_title_tag_falls_back() {
    let m = meta(&page("<title>   </title>", "<h1>Heading</h1>"));
    assert_eq!(m.title, "Heading");
}

#[test]
fn title_newlines_are_collapsed() {
    let m = meta(&page("<title>Line one\n  Line two</title>", ""));
    assert_eq!(m.title, "Line one Line two");
}

#[test]
fn title_og_site_name_without_content_falls_back() {
    let m = meta(&page(
        "<meta property='og:site_name'><title>Page Title</title>",
        "",
    ));
    assert_eq!(m.title, "Page Title");
}

#[test]
fn title_from_title_tag_is_trimmed() {
    let m = meta(&page("<title>  Hello World  </title>", ""));
    assert_eq!(m.title, "Hello World");
}

#[test]
fn title_falls_back_to_h2() {
    let m = meta(&page("", "<h2>Second</h2><h3>Third</h3>"));
    assert_eq!(m.title, "Second");
}

#[test]
fn title_falls_back_to_lower_headings_in_order() {
    let m = meta(&page("", "<h6>Six</h6><h4>Four</h4>"));
    assert_eq!(m.title, "Four");
}

#[test]
fn title_falls_back_to_h1() {
    let m = meta(&page("", "<h1>Main heading</h1>"));
    assert_eq!(m.title, "Main heading");
}

#[test]
fn title_empty_first_h1_falls_through_to_h2() {
    let m = meta(&page("", "<h1>   </h1><h2>Fallback H2</h2>"));
    assert_eq!(m.title, "Fallback H2");
}

#[test]
fn title_empty_when_nothing_available() {
    let m = meta(&page("", "<p>text</p>"));
    assert_eq!(m.title, "");
}

#[test]
fn title_of_exactly_60_chars_is_kept() {
    let t = "a".repeat(60);
    let m = meta(&page(&format!("<title>{}</title>", t), ""));
    assert_eq!(m.title, t);
}

#[test]
fn title_longer_than_60_is_truncated_to_57_plus_ellipsis() {
    let t = "b".repeat(61);
    let m = meta(&page(&format!("<title>{}</title>", t), ""));
    assert_eq!(m.title, format!("{}...", "b".repeat(57)));
    assert_eq!(m.title.chars().count(), 60);
}

#[test]
fn title_truncation_is_utf8_safe() {
    let t = "é".repeat(80);
    let m = meta(&page(&format!("<title>{}</title>", t), ""));
    assert_eq!(m.title, format!("{}...", "é".repeat(57)));
}

#[test]
fn short_multibyte_title_gets_no_ellipsis() {
    let t = "é".repeat(31);
    let m = meta(&page(&format!("<title>{}</title>", t), ""));
    assert_eq!(m.title, t);
}

#[test]
fn title_multibyte_emoji_truncation_boundaries() {
    let t59 = "🦀".repeat(59);
    assert_eq!(
        meta(&page(&format!("<title>{}</title>", t59), "")).title,
        t59
    );

    let t60 = "🦀".repeat(60);
    assert_eq!(
        meta(&page(&format!("<title>{}</title>", t60), "")).title,
        t60
    );

    let t61 = "🦀".repeat(61);
    let m = meta(&page(&format!("<title>{}</title>", t61), ""));
    assert_eq!(m.title, format!("{}...", "🦀".repeat(57)));
    assert_eq!(m.title.chars().count(), 60);
}

/* ───────────────────────────── description ───────────────────────────── */

#[test]
fn description_prefers_og_description() {
    let m = meta(&page(
        "<meta property='og:description' content='OG desc'><meta name='description' content='Meta desc'>",
        "<p>Para</p>",
    ));
    assert_eq!(m.description, "OG desc");
}

#[test]
fn description_from_meta_description() {
    let m = meta(&page(
        "<meta name='description' content='Meta desc'>",
        "<p>Para</p>",
    ));
    assert_eq!(m.description, "Meta desc");
}

#[test]
fn description_falls_back_to_first_paragraph() {
    let m = meta(&page(
        "<title>T</title>",
        "<p>  First paragraph with enough words in it  </p><p>Second paragraph, also long enough</p>",
    ));
    assert_eq!(m.description, "First paragraph with enough words in it");
}

#[test]
fn description_skips_short_and_navigation_paragraphs() {
    let m = meta(&page(
        "<title>T</title>",
        "<p>Contents</p><p>Short</p><p>This is the real first paragraph of the article.</p>",
    ));
    assert_eq!(
        m.description,
        "This is the real first paragraph of the article."
    );
}

#[test]
fn description_empty_og_description_falls_back() {
    let m = meta(&page(
        "<meta property='og:description' content='  '><meta name='description' content='Meta desc'>",
        "",
    ));
    assert_eq!(m.description, "Meta desc");
}

#[test]
fn description_equal_to_title_is_skipped() {
    let m = meta(&page(
        "<title>Same</title><meta property='og:description' content='Same'>",
        "<p>Other paragraph that is long enough to be used</p>",
    ));
    assert_eq!(
        m.description,
        "Other paragraph that is long enough to be used"
    );
}

#[test]
fn description_empty_when_only_title_like_paragraph() {
    let m = meta(&page("<title>Same</title>", "<p>Same</p>"));
    assert_eq!(m.description, "");
}

#[test]
fn description_longer_than_160_is_truncated() {
    let d = "d".repeat(200);
    let m = meta(&page(
        &format!("<meta name='description' content='{}'>", d),
        "",
    ));
    assert_eq!(m.description, format!("{}...", "d".repeat(157)));
}

#[test]
fn description_of_exactly_160_is_kept() {
    let d = "d".repeat(160);
    let m = meta(&page(
        &format!("<meta name='description' content='{}'>", d),
        "",
    ));
    assert_eq!(m.description, d);
}

#[test]
fn description_multibyte_truncation_boundaries() {
    for ch in ["é", "🦀"] {
        let d159 = ch.repeat(159);
        assert_eq!(
            meta(&page(
                &format!("<meta name='description' content='{}'>", d159),
                ""
            ))
            .description,
            d159
        );

        let d160 = ch.repeat(160);
        assert_eq!(
            meta(&page(
                &format!("<meta name='description' content='{}'>", d160),
                ""
            ))
            .description,
            d160
        );

        let d161 = ch.repeat(161);
        let m = meta(&page(
            &format!("<meta name='description' content='{}'>", d161),
            "",
        ));
        assert_eq!(m.description, format!("{}...", ch.repeat(157)));
        assert_eq!(m.description.chars().count(), 160);
    }
}

#[test]
fn description_meta_equal_to_title_falls_back_to_paragraph() {
    let m = meta(&page(
        "<title>Same Title</title><meta name='description' content='Same Title'>",
        "<p>Fallback paragraph with more than thirty characters.</p>",
    ));
    assert_eq!(
        m.description,
        "Fallback paragraph with more than thirty characters."
    );
}

#[test]
fn description_paragraph_30_char_skipped_31_char_kept_ascii_and_multibyte() {
    let p30_ascii = "a".repeat(30);
    let p31_ascii = "b".repeat(31);
    let m = meta(&page(
        "<title>T</title>",
        &format!("<p>{}</p><p>{}</p>", p30_ascii, p31_ascii),
    ));
    assert_eq!(m.description, p31_ascii);

    // 30 two-byte chars (60 bytes) is still <= 30 chars and must be skipped.
    let p30_utf8 = "é".repeat(30);
    let p31_utf8 = "ž".repeat(31);
    let m_utf8 = meta(&page(
        "<title>T</title>",
        &format!("<p>{}</p><p>{}</p>", p30_utf8, p31_utf8),
    ));
    assert_eq!(m_utf8.description, p31_utf8);
}

#[test]
fn description_ignores_viewport_meta() {
    let m = meta(&page(
        "<meta name='viewport' content='width=device-width'><meta name='description' content='Real'>",
        "",
    ));
    assert_eq!(m.description, "Real");
}

#[test]
fn description_found_after_charset_meta() {
    let m = meta(&page(
        "<meta charset='utf-8'><meta name='description' content='Real'>",
        "<p>Fallback</p>",
    ));
    assert_eq!(m.description, "Real");
}

/* ───────────────────────────── content text ───────────────────────────── */

#[test]
fn text_comes_from_headings_and_paragraphs() {
    let m = meta(&page(
        "",
        "<h2>Head</h2><p>Body text</p><span>not content</span>",
    ));
    assert!(m.text.contains("Head"));
    assert!(m.text.contains("Body text"));
    assert!(!m.text.contains("not content"));
}

#[test]
fn text_excludes_h1() {
    let m = meta(&page("", "<h1>Only h1</h1>"));
    assert_eq!(m.text, "");
}

#[test]
fn text_whitespace_is_collapsed_and_trimmed() {
    let m = meta(&page("", "<p>  a \n\n b\t\tc  </p>"));
    assert_eq!(m.text, "a b c");
}

#[test]
fn text_is_limited_to_about_500_chars() {
    let long = "word ".repeat(1000);
    let m = meta(&page("", &format!("<p>{}</p><p>{}</p>", long, long)));
    assert!(m.text.chars().count() <= 501, "{}", m.text.chars().count());
    assert!(m.text.chars().count() >= 400);
}

#[test]
fn text_limit_is_char_based_for_multibyte() {
    let long = "ž".repeat(2000);
    let m = meta(&page("", &format!("<p>{}</p>", long)));
    assert!(m.text.chars().count() <= 501);
}

#[test]
fn text_follows_selector_order_h2_to_h6_then_p_up_to_500_chars() {
    let m = meta(&page(
        "",
        "<p>PARAGRAPH</p><h6>H6</h6><h5>H5</h5><h4>H4</h4><h3>H3</h3><h2>H2</h2>",
    ));
    assert_eq!(m.text, "H2 H3 H4 H5 H6 PARAGRAPH");

    // When h2 already fills the 500-char budget, subsequent p content is not appended.
    let big_h2 = "x".repeat(500);
    let m_capped = meta(&page(
        "",
        &format!("<p>SHOULD_NOT_APPEAR</p><h2>{}</h2>", big_h2),
    ));
    assert_eq!(m_capped.text, big_h2);
    assert!(!m_capped.text.contains("SHOULD_NOT_APPEAR"));
}

/* ───────────────────────────── keywords / favicon / image ───────────────────────────── */

#[test]
fn keywords_from_meta_keywords() {
    let m = meta(&page(
        "<meta name='keywords' content='rust, search, privacy'>",
        "",
    ));
    assert_eq!(m.keywords, "rust, search, privacy");
}

#[test]
fn keywords_empty_when_missing() {
    assert_eq!(meta(&page("", "")).keywords, "");
}

#[test]
fn favicon_from_link_icon_trimmed() {
    let m = meta(&page("<link rel='icon' href='  /favicon.ico  '>", ""));
    assert_eq!(m.favicon, "/favicon.ico");
}

#[test]
fn favicon_priority_icon_then_shortcut_then_apple() {
    let all = "<link rel='apple-touch-icon' href='/apple.png'>\
               <link rel='shortcut icon' href='/short.ico'>\
               <link rel='icon' href='/icon.ico'>";
    assert_eq!(meta(&page(all, "")).favicon, "/icon.ico");
    let two = "<link rel='apple-touch-icon' href='/apple.png'><link rel='shortcut icon' href='/short.ico'>";
    assert_eq!(meta(&page(two, "")).favicon, "/short.ico");
    let one = "<link rel='apple-touch-icon' href='/apple.png'>";
    assert_eq!(meta(&page(one, "")).favicon, "/apple.png");
}

#[test]
fn favicon_empty_when_missing_or_without_href() {
    assert_eq!(meta(&page("", "")).favicon, "");
    assert_eq!(meta(&page("<link rel='icon'>", "")).favicon, "");
}

#[test]
fn image_is_first_absolute_image() {
    let m = meta(&page(
        "",
        "<img src='/relative.png'><img src='https://cdn.example.com/first.png'><img src='https://cdn.example.com/second.png'>",
    ));
    assert!(
        m.img.starts_with("https://cdn.example.com/first.png"),
        "{}",
        m.img
    );
}

#[test]
fn image_empty_when_no_absolute_images() {
    let m = meta(&page("", "<img src='/a.png'><img src='b.png'>"));
    assert_eq!(m.img, "");
}

#[test]
fn custom_tag_data_img_src_filters_unsafe_and_relative_urls() {
    let doc = Html::parse_document(&page("<title>T</title>", ""));

    // Only invalid / non-http entries -> img stays empty.
    let mut bad_only = ahash::AHashMap::new();
    bad_only.insert(
        "img_src".to_string(),
        vec![
            "javascript:alert(1)".to_string(),
            "data:image/png;base64,AAAA".to_string(),
            "/relative/logo.png".to_string(),
            "images/pic.jpg".to_string(),
        ],
    );
    let m_empty = extract_metadata(&doc, URL, 0.1, &bad_only);
    assert_eq!(m_empty.img, "");

    // Invalid entries preceding a valid https URL are skipped cleanly.
    let mut mixed = bad_only;
    mixed
        .get_mut("img_src")
        .unwrap()
        .push("https://cdn.example/valid.png".to_string());
    let m_valid = extract_metadata(&doc, URL, 0.1, &mixed);
    assert_eq!(m_valid.img, "https://cdn.example/valid.png");
}

/* ───────────────────────────── language ───────────────────────────── */

#[test]
fn english_page_is_detected() {
    let m = meta(&page(
        "",
        "<p>This is a long English sentence about search engines and privacy on the internet.</p>",
    ));
    assert_eq!(m.language, "en");
}

#[test]
fn german_page_is_detected() {
    let m = meta(&page(
        "",
        "<p>Dies ist ein langer deutscher Satz über Suchmaschinen und den Datenschutz im Internet.</p>",
    ));
    assert_eq!(m.language, "de");
}

#[test]
fn language_detected_when_first_text_is_long() {
    let long_english = "This is a long English paragraph about the weather, the city, the people and the river. \
        It keeps going for a while so that it is clearly longer than two hundred bytes of text in total, \
        which is very common for normal articles on the web.";
    assert!(long_english.len() > 200);
    let m = meta(&page(
        "<title>T</title>",
        &format!("<p>{}</p>", long_english),
    ));
    assert_eq!(m.language, "en");
}

#[test]
fn page_without_text_has_no_language() {
    assert_eq!(meta(&page("", "")).language, "");
}

#[test]
fn unsupported_language_maps_to_empty() {
    // Vietnamese is detected by whatlang but not mapped by PriEco
    let m = meta(&page(
        "",
        "<p>Đây là một câu tiếng Việt khá dài về công cụ tìm kiếm và quyền riêng tư trên mạng.</p>",
    ));
    assert_eq!(m.language, "");
}

#[test]
fn hebrew_page_uses_he_code() {
    let m = meta(&page(
        "",
        "<p>זהו משפט ארוך בעברית על מנועי חיפוש ועל פרטיות באינטרנט ועל הרבה דברים אחרים.</p>",
    ));
    assert_eq!(m.language, "he");
}

#[test]
fn language_mapping_covers_ja_ko_ru_ar_sk() {
    let cases = [
        (
            "ja",
            "これはインターネット上の検索エンジンとプライバシーに関する長い日本語の文章です。",
        ),
        (
            "ko",
            "이것은 인터넷의 검색 엔진과 개인정보 보호에 관한 긴 한국어 문장입니다.",
        ),
        (
            "ru",
            "Это длинное русское предложение о поисковых системах и конфиденциальности в интернете.",
        ),
        (
            "ar",
            "هذه جملة عربية طويلة حول محركات البحث والخصوصية على شبكة الإنترنت وحماية البيانات.",
        ),
        (
            "sk",
            "Toto je dlhá slovenská veta o vyhľadávačoch, súkromí na internete a ochrane osobných údajov každého používateľa.",
        ),
    ];
    for (expected, sentence) in cases {
        let m = meta(&page("", &format!("<p>{}</p>", sentence)));
        assert_eq!(m.language, expected, "sentence: {}", sentence);
    }
}

#[test]
fn language_detection_truncates_multibyte_text_over_199_bytes_safely() {
    let long_samples = [
        (
            "ru",
            "Это очень длинный русский текст о поисковых технологиях, алгоритмах индексации и конфиденциальности пользователей в современном интернете, который гарантированно превышает двести байт в кодировке UTF-8.",
        ),
        (
            "ja",
            "これは現代のインターネットにおける検索エンジン技術、インデックス作成アルゴリズム、およびユーザーのプライバシー保護に関する非常に長い日本語の文章であり、二百バイトを確実に超えています。",
        ),
        (
            "ar",
            "هذا نص عربي طويل جدا يتحدث عن محركات البحث الحديثة وخوارزميات الفهرسة وحماية خصوصية المستخدمين على شبكة الإنترنت العالمية وهو يتجاوز مائتي بايت بالتأكيد في ترميز النصوص.",
        ),
        (
            "de",
            "Über größere öffentliche Bücherläden, ältere Gebäude und vielfältige Prüfungen lässt sich sehr ausführlich berichten, sodass dieser deutsche Satz mit vielen Umlauten zweihundert Bytes überschreitet.",
        ),
    ];
    for (expected, text) in long_samples {
        assert!(
            text.len() > 199,
            "sample for {} must exceed 199 bytes",
            expected
        );
        let m = meta(&page("", &format!("<p>{}</p>", text)));
        assert_eq!(m.language, expected, "text: {}", text);
    }
}

#[test]
fn language_detection_stops_at_199_byte_boundary_across_tags() {
    // h1 fits within 199 bytes with strong English text; a later <p> in Japanese that would
    // overflow the 199-byte budget triggers the boundary break and is not mixed in.
    let h1 = "This is a clear English headline about search engines, privacy, indexing, and open web standards for everyone reading.";
    let p_ja = "これは非常に長い日本語の段落であり、最初の見出しの後に続きますが、合計バイト数が百九十九バイトを超えるため言語検出バッファには追加されません。";
    assert!(h1.len() < 199 && h1.len() + p_ja.len() > 199);
    let m = meta(&page("", &format!("<h1>{}</h1><p>{}</p>", h1, p_ja)));
    assert_eq!(m.language, "en");
}

/* ───────────────────────────── location ───────────────────────────── */

#[test]
fn ip_hosts_have_no_location() {
    assert_eq!(meta(&page("<title>T</title>", "")).location, "");
}

#[test]
fn location_uses_domain_cache_without_www() {
    DOMAIN_COUNTRY_CACHE.insert("prieco-cache-test.example".to_string(), "sk".to_string());
    let m = meta_at(
        &page("<title>T</title>", ""),
        "https://www.prieco-cache-test.example/x",
    );
    assert_eq!(m.location, "sk");
}

#[test]
fn location_domain_cache_normalizes_case_port_and_keeps_subdomain() {
    DOMAIN_COUNTRY_CACHE.insert("prieco-norm.example".to_string(), "de".to_string());
    DOMAIN_COUNTRY_CACHE.insert("sub.prieco-norm.example".to_string(), "fr".to_string());

    for url in [
        "https://PRIECO-NORM.EXAMPLE/path",
        "https://WWW.PRIECO-NORM.EXAMPLE:8443/path",
        "http://prieco-norm.example:8080/a?b=1",
    ] {
        assert_eq!(
            meta_at(&page("<title>T</title>", ""), url).location,
            "de",
            "{}",
            url
        );
    }

    assert_eq!(
        meta_at(
            &page("<title>T</title>", ""),
            "https://SUB.PRIECO-NORM.EXAMPLE:443/page"
        )
        .location,
        "fr"
    );
}

#[test]
fn location_empty_and_malformed_urls_skip_dns() {
    for url in [
        "",
        "not-a-url",
        "://missing-scheme",
        "http://127.0.0.1:8080/",
    ] {
        assert_eq!(
            meta_at(&page("<title>T</title>", ""), url).location,
            "",
            "{:?}",
            url
        );
    }
}

#[test]
fn location_domain_cache_concurrent_reads() {
    DOMAIN_COUNTRY_CACHE.insert("prieco-concurrent.example".to_string(), "cz".to_string());
    let handles: Vec<_> = (0..8)
        .map(|i| {
            std::thread::spawn(move || {
                let url = format!("https://www.prieco-concurrent.example/item/{}", i);
                let m = meta_at(&page("<title>T</title>", ""), &url);
                assert_eq!(m.location, "cz");
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
}

/* ───────────────────────────── NSFW ───────────────────────────── */

#[test]
fn clean_page_is_safe() {
    let m = meta(&page(
        "<title>Cooking</title>",
        "<p>How to bake bread at home</p>",
    ));
    assert!(!m.safe_search);
}

#[test]
fn bad_word_in_url_flags_page() {
    let m = meta_at(&page("<title>T</title>", ""), "http://127.0.0.1/porn/");
    assert!(m.safe_search);
}

#[test]
fn three_bad_words_in_content_flag_page() {
    let m = meta(&page("", "<p>sex fetish bondage</p>"));
    assert!(m.safe_search);
}

#[test]
fn two_bad_words_in_content_are_not_enough() {
    let m = meta(&page("", "<p>sex fetish</p>"));
    assert!(!m.safe_search);
}

#[test]
fn repeated_bad_word_counts_once() {
    let m = meta(&page("", "<p>sex sex sex sex</p>"));
    assert!(!m.safe_search);
}

#[test]
fn bad_words_are_case_insensitive() {
    let m = meta(&page("", "<p>SEX Fetish BONDAGE</p>"));
    assert!(m.safe_search);
}

#[test]
fn scientific_context_overrides_bad_words() {
    let m = meta(&page(
        "",
        "<p>sex fetish bondage anatomy biology medical research university</p>",
    ));
    assert!(!m.safe_search);
}

#[test]
fn url_bad_word_overrides_scientific_context() {
    let m = meta_at(
        &page(
            "<title>T</title>",
            "<p>anatomy biology medical research university physics chemistry genetics</p>",
        ),
        "http://127.0.0.1/porn/article",
    );
    assert!(m.safe_search);
}

#[test]
fn scientific_term_threshold_is_five_not_four() {
    // 4 unique science terms + 3 bad words -> still NSFW
    let four = meta(&page(
        "",
        "<p>sex fetish bondage anatomy biology medical research</p>",
    ));
    assert!(four.safe_search);

    // 5 unique science terms + 3 bad words -> safe
    let five = meta(&page(
        "",
        "<p>sex fetish bondage anatomy biology medical research university</p>",
    ));
    assert!(!five.safe_search);
}

#[test]
fn bad_words_spread_across_multiple_tag_data_keys_flag_page() {
    let m = meta(&page("", "<h1>sex</h1><p>fetish</p><span>bondage</span>"));
    assert!(m.safe_search);
}

#[test]
fn innocent_urls_are_not_flagged() {
    for url in [
        "http://127.0.0.1/classes/",
        "http://127.0.0.1/assets/main",
        "http://127.0.0.1/passport",
        "http://127.0.0.1/massachusetts",
    ] {
        let m = meta_at(&page("<title>T</title>", ""), url);
        assert!(!m.safe_search, "{} flagged as NSFW", url);
    }
}

#[test]
fn uppercase_entries_in_bad_word_list_can_match() {
    // sadism + masochism = 2 bad words, "bdsm" is the 3rd
    let m = meta(&page("", "<p>bdsm sadism masochism</p>"));
    assert!(m.safe_search);
}

#[test]
fn bad_word_in_url_is_case_insensitive() {
    for url in ["http://127.0.0.1/PORN/", "http://127.0.0.1/Nude"] {
        let m = meta_at(&page("<title>T</title>", ""), url);
        assert!(m.safe_search, "{} not flagged", url);
    }
}

#[test]
fn bad_word_between_url_separators_flags_page() {
    for url in [
        "http://127.0.0.1/free-porn-videos",
        "http://127.0.0.1/a_nude_b",
        "http://127.0.0.1/x.porn.html",
        "http://127.0.0.1/search?q=porn",
        "http://127.0.0.1/page#naked",
    ] {
        let m = meta_at(&page("<title>T</title>", ""), url);
        assert!(m.safe_search, "{} not flagged", url);
    }
}

#[test]
fn bad_word_url_check_ignores_scheme_and_ip() {
    let m = meta_at(&page("<title>T</title>", ""), "https://127.0.0.1/");
    assert!(!m.safe_search);
}

#[test]
fn same_bad_word_in_different_case_counts_once() {
    let m = meta(&page("", "<p>SEX sex Sex</p>"));
    assert!(
        !m.safe_search,
        "one word in three spellings flagged the page"
    );
}

#[test]
fn bad_words_followed_by_punctuation_are_counted() {
    let m = meta(&page("", "<p>sex, fetish; bondage.</p>"));
    assert!(m.safe_search);
}

/* ───────────────────────────── serde of crawler payloads ───────────────────────────── */

#[test]
fn html_result_bincode_roundtrip() {
    let m = meta(&page(
        "<title>T</title><meta name='keywords' content='k'>",
        "<p>Body</p>",
    ));
    let bytes =
        bincode_next::serde::encode_to_vec(vec![m], bincode_next::config::standard()).unwrap();
    let (back, _): (Vec<HTMLResultData>, usize) =
        bincode_next::serde::decode_from_slice(&bytes, bincode_next::config::standard()).unwrap();
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].title, "T");
    assert_eq!(back[0].keywords, "k");
    assert_eq!(back[0].tag_data.get("p").unwrap()[0], "Body");
}

#[test]
fn worker_batch_response_bincode_roundtrip() {
    let r = WorkerBatchResponse {
        batch_id: "b1".into(),
        urls: vec!["https://a.com".into(), "https://b.com".into()],
    };
    let bytes = bincode_next::serde::encode_to_vec(&r, bincode_next::config::standard()).unwrap();
    let (back, read): (WorkerBatchResponse, usize) =
        bincode_next::serde::decode_from_slice(&bytes, bincode_next::config::standard()).unwrap();
    assert_eq!(read, bytes.len());
    assert_eq!(back.batch_id, "b1");
    assert_eq!(back.urls, r.urls);
}

#[test]
fn html_result_bincode_rejects_truncated_input() {
    let m = meta(&page("<title>T</title>", "<p>Body</p>"));
    let bytes = bincode_next::serde::encode_to_vec(&m, bincode_next::config::standard()).unwrap();
    let r: Result<(HTMLResultData, usize), _> = bincode_next::serde::decode_from_slice(
        &bytes[..bytes.len() / 2],
        bincode_next::config::standard(),
    );
    assert!(r.is_err());
}

#[test]
fn html_result_batch_bincode_zstd_level3_roundtrip() {
    use std::io::Write;

    let batch = vec![
        meta(&page(
            "<title>First</title><meta name='keywords' content='a,b'>",
            "<h2>Sub</h2><p>This is a clear English paragraph for roundtrip testing.</p>",
        )),
        meta(&page(
            "<title>Second</title><meta name='description' content='Desc 2'>",
            "<p>Another body</p><img src='https://cdn.example/img.png'>",
        )),
    ];

    let serialized =
        bincode_next::serde::encode_to_vec(&batch, bincode_next::config::standard()).unwrap();
    let mut compressed = Vec::new();
    let mut encoder = zstd::stream::Encoder::new(&mut compressed, 3).unwrap();
    encoder.write_all(&serialized).unwrap();
    encoder.finish().unwrap();

    let decompressed = zstd::stream::decode_all(&compressed[..]).unwrap();
    let (decoded, read): (Vec<HTMLResultData>, usize) =
        bincode_next::serde::decode_from_slice(&decompressed, bincode_next::config::standard())
            .unwrap();

    assert_eq!(read, decompressed.len());
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded[0].title, "First");
    assert_eq!(decoded[0].keywords, "a,b");
    assert_eq!(decoded[0].language, "en");
    assert_eq!(decoded[1].title, "Second");
    assert_eq!(decoded[1].description, "Desc 2");
    assert_eq!(decoded[1].img, "https://cdn.example/img.png");
}
