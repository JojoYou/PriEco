/* ───────────────────────────── get_domain: www, ports, IDN ───────────────────────────── */

use prieco_core_base::get_domain;

#[test]
fn get_domain_keeps_www_when_not_removing() {
    assert_eq!(
        get_domain("https://www.example.com/a", false),
        "www.example.com"
    );
}

#[test]
fn get_domain_removes_www() {
    assert_eq!(get_domain("https://www.example.com/a", true), "example.com");
}

#[test]
fn get_domain_only_removes_leading_www_label() {
    assert_eq!(get_domain("https://wwwexample.com", true), "wwwexample.com");
    assert_eq!(
        get_domain("https://a.www.example.com", true),
        "a.www.example.com"
    );
    assert_eq!(
        get_domain("https://www.www.example.com", true),
        "www.example.com"
    );
}

#[test]
fn get_domain_lowercases_and_drops_port_and_path() {
    assert_eq!(
        get_domain("https://WWW.Example.COM:8080/x?y#z", true),
        "example.com"
    );
}

#[test]
fn get_domain_idn_is_punycode() {
    assert_eq!(get_domain("https://bücher.de/", true), "xn--bcher-kva.de");
}

#[test]
fn get_domain_ip_and_invalid_inputs_are_empty() {
    for u in [
        "",
        "not a url",
        "http://127.0.0.1/",
        "http://[::1]/",
        "mailto:a@b.c",
        "example.com",
    ] {
        assert_eq!(get_domain(u, true), "", "{:?}", u);
        assert_eq!(get_domain(u, false), "", "{:?}", u);
    }
}
