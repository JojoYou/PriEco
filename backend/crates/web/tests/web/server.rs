//! Tests for src/server.rs: UserAgent request guard

use rocket::{get, http::Header, local::blocking::Client, routes};

use crate::support::client;
use crate::web::server::UserAgent;

#[get("/ua")]
fn ua_route(agent: UserAgent<'_>) -> String {
    agent.0.to_string()
}

fn ua_client() -> Client {
    client(routes![ua_route])
}

#[test]
fn user_agent_guard_reads_header() {
    let client = ua_client();
    let res = client
        .get("/ua")
        .header(Header::new("User-Agent", "Mozilla/5.0 Test"))
        .dispatch();
    assert_eq!(res.into_string().unwrap(), "Mozilla/5.0 Test");
}

#[test]
fn user_agent_guard_defaults_to_unknown() {
    let client = ua_client();
    let res = client.get("/ua").dispatch();
    assert_eq!(res.into_string().unwrap(), "unknown");
}

#[test]
fn user_agent_guard_keeps_empty_header_value() {
    let client = ua_client();
    let res = client
        .get("/ua")
        .header(Header::new("User-Agent", ""))
        .dispatch();
    assert_eq!(res.into_string().unwrap(), "");
}
