//! # Tag Data
//!
//! Extracts text, meta tags and links from html into one map.
//!
//! ## Keys
//!
//! * **Text:** 'h1'..'h6', 'span', 'p', 'a', 'li', 'label'.
//! * **Meta:** 'meta', values are 'name=content' and 'property=content'.
//! * **Links:** 'a_href' (max 20 unique, ending with '/'), 'img_src'.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-06-16
//! * Last Modified: 2026-11-21
//!
//! ## Planned Improvements
//!
//! - [ ] None

use ahash::{AHashMap, AHashSet};
use scraper::{Html, Selector};

use crate::mini_crawler::{PARSER_SELECTORS, is_valid_url};

/// Extracts tag data from html.
///
/// 'a' and 'a_href' are limited to first 20 unique values.
///
/// # Arguments
///
/// * `document` - Parsed html.
///
/// # Returns
///
/// Map of key → values, see [module docs][self].
pub fn extract_tag_data(document: &Html) -> AHashMap<String, Vec<String>> {
    /*
      Description: tag_data is a very important variable. It provides organized, extracted access to important data from the html.
      Keys:
        Text: h1-h6, span, p, a, li, label
        Meta: meta_name, meta_property
        Link: a_href, img_src
    */
    let mut tag_data: AHashMap<String, Vec<String>> = AHashMap::new();
    let selectors = &**PARSER_SELECTORS;

    // Extract h1..h6 tags
    for (i, h_selector) in selectors.h_selectors.iter().enumerate() {
        let tag_name = format!("h{}", i + 1);
        extract_data(
            document,
            &mut tag_data,
            h_selector,
            &tag_name,
            "text",
            false,
        );
    }

    // Extract text from these tags
    let tags = ["span", "p", "a", "li", "label"];
    for (selector, &tag_name) in selectors.text_selectors.iter().zip(tags.iter()) {
        extract_data(document, &mut tag_data, selector, tag_name, "text", false);
    }

    // Extract meta data
    extract_data(
        document,
        &mut tag_data,
        &selectors.meta_selector,
        "meta",
        "meta_name",
        false,
    );
    extract_data(
        document,
        &mut tag_data,
        &selectors.meta_selector,
        "meta",
        "meta_property",
        false,
    );

    // Extract links such as <img> and <a>
    extract_data(
        document,
        &mut tag_data,
        &selectors.img_selector,
        "img",
        "src",
        false,
    );
    extract_data(
        document,
        &mut tag_data,
        &selectors.a_selector,
        "a",
        "href",
        true,
    );

    // Limit to first 20 unique <a> URLs
    for key in ["a", "a_href"] {
        if let Some(values) = tag_data.get_mut(key) {
            let mut seen = AHashSet::with_capacity(100);
            let mut limited = Vec::with_capacity(25);
            for v in values.iter() {
                if seen.insert(v) {
                    limited.push(v.clone());
                }
                if limited.len() >= 20 {
                    break;
                }
            }
            *values = limited;
        }
    }

    tag_data
}

/// Extracts one kind of data and adds it to `tag_data`.
///
/// # Arguments
///
/// * `document` - Parsed html.
/// * `tag_data` - Map to add to.
/// * `selector` - Elements to read.
/// * `tag` - Tag name, used as key.
/// * `keyword` - What to read.
///     * 'text' - All text of the element, whitespace collapsed, key is `tag`.
///     * 'meta_name' / 'meta_property' - 'name=content', key is `tag`.
///     * Anything else - Attribute value, only valid URLs, unique, key is '`tag`_`keyword`'.
/// * `add_slash` - Add '/' to the end of URLs.
///
/// # Returns
///
/// None
fn extract_data(
    document: &Html,
    tag_data: &mut AHashMap<String, Vec<String>>,
    selector: &Selector,
    tag: &str,
    keyword: &str,
    add_slash: bool,
) {
    let mut seen_url = AHashSet::new(); // Filter duplicate urls from <a> and <img> tags

    //Extract data by keyword
    let data: Vec<String> = document
        .select(selector)
        .filter_map(|element| match keyword {
            "text" => {
                // All text nodes of the element (also inside <b>, <a>...), whitespace collapsed
                let cleaned = element
                    .text()
                    .flat_map(str::split_whitespace)
                    .collect::<Vec<_>>()
                    .join(" ");
                (!cleaned.is_empty()).then_some(cleaned)
            } // Extract inner text from element
            "meta_name" => {
                if let Some(content) = element.value().attr("content")
                    && let Some(name) = element.value().attr("name")
                {
                    return Some(format!("{}={}", name, content));
                }
                None
            } // Extract content from meta tags
            "meta_property" => {
                if let Some(content) = element.value().attr("content")
                    && let Some(property) = element.value().attr("property")
                {
                    return Some(format!("{}={}", property, content));
                }
                None
            } // Extract property from meta tags
            _ => element
                .value()
                .attr(keyword)
                .map(|attr| {
                    if !is_valid_url(attr) {
                        return String::new();
                    }

                    // Get the substring from the protocol onwards
                    let cleaned_url = attr.trim();

                    if add_slash && !cleaned_url.ends_with('/') {
                        format!("{}/", cleaned_url)
                    } else {
                        cleaned_url.to_string()
                    }
                })
                .filter(|attr| {
                    if !attr.is_empty() {
                        seen_url.insert(attr.clone())
                    } else {
                        false
                    }
                }), // Extract data from different value in tag. Used for a href and img src
        })
        .collect();

    // Insert data to tag_data, this checks if keyword is any (the last extraction) or predefined one
    if !data.is_empty() {
        if !keyword.is_empty()
            && keyword != "text"
            && keyword != "meta_name"
            && keyword != "meta_property"
        {
            tag_data.insert(format!("{}_{}", tag, keyword), data);
        } else {
            tag_data.entry(tag.to_string()).or_default().extend(data);
        }
    }
}
