//! Tests for src/functions/additional/ip_widget.rs

use std::net::IpAddr;

use maxminddb::geoip2::Country;
use prieco_core::{COUNTRY_TO_LANG, GEOIP_READER};

use crate::support::init;
use crate::web::functions::additional::ip_widget::get_ip_widget;

fn expected_geo(ip: IpAddr) -> (Option<String>, Option<String>, Option<String>) {
    let record: Option<Country> = GEOIP_READER
        .lookup(ip)
        .and_then(|r| r.decode())
        .ok()
        .flatten();
    let country = record
        .as_ref()
        .and_then(|rec| rec.country.names.english.map(str::to_string));
    let code = record
        .as_ref()
        .and_then(|rec| rec.country.iso_code.map(str::to_string));
    let lang = code
        .as_deref()
        .and_then(|c| COUNTRY_TO_LANG.get(c.to_ascii_lowercase().as_str()))
        .map(|l| l.to_string());
    (country, code, lang)
}

#[test]
fn ip_widget_matches_all_eight_triggers_case_insensitive_and_trimmed() {
    init();
    let ip: IpAddr = "8.8.8.8".parse().unwrap();
    let triggers = [
        "ip",
        "my ip",
        "ip address",
        "my ip address",
        "what is my ip",
        "what's my ip",
        "whats my ip",
        "what is my ip address",
        "  WHAT IS MY IP  ",
        "\tMy Ip Address\n",
        "What's My IP",
    ];

    for q in triggers {
        let widget = get_ip_widget(q, ip).unwrap_or_else(|| panic!("expected widget for {:?}", q));
        assert_eq!(widget["ip"], "8.8.8.8", "{:?}", q);
    }
}

#[test]
fn ip_widget_ignores_non_trigger_queries() {
    init();
    let ip: IpAddr = "8.8.8.8".parse().unwrap();
    for q in [
        "",
        "   ",
        "ip config",
        "what is my ip?",
        "show my ip",
        "my ip please",
        "rust programming",
        "ipv6",
    ] {
        assert!(
            get_ip_widget(q, ip).is_none(),
            "unexpected widget for {:?}",
            q
        );
    }
}

#[test]
fn ip_widget_rejects_non_public_ipv4_and_ipv6() {
    init();
    for addr in [
        // IPv4: loopback, private, link-local, unspecified
        "127.0.0.1",
        "10.0.0.1",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "0.0.0.0",
        // IPv6: loopback, unspecified, ULA (fc00::/7), link-local (fe80::/10)
        "::1",
        "::",
        "fc00::1",
        "fd12:3456::1",
        "fe80::1",
    ] {
        let ip: IpAddr = addr.parse().unwrap();
        assert!(
            get_ip_widget("my ip", ip).is_none(),
            "non-public IP {} should be rejected",
            addr
        );
    }
}

#[test]
fn ip_widget_public_ipv4_and_ipv6_match_geoip_and_country_to_lang() {
    init();
    for addr in ["8.8.8.8", "2001:4860:4860::8888"] {
        let ip: IpAddr = addr.parse().unwrap();
        let (country, code, lang) = expected_geo(ip);
        let widget = get_ip_widget("what is my ip", ip).unwrap();

        assert_eq!(widget["ip"].as_str(), Some(addr));
        assert_eq!(
            widget["country"].as_str().map(str::to_string),
            country,
            "{}",
            addr
        );
        assert_eq!(
            widget["code"].as_str().map(str::to_string),
            code,
            "{}",
            addr
        );
        assert_eq!(
            widget["lang"].as_str().map(str::to_string),
            lang,
            "{}",
            addr
        );
    }
}
