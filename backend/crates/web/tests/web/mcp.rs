//! Tests for src/routes/mcp.rs

use rocket::{http::Status, routes};

use crate::support::client;
use crate::web::routes::mcp::mcp_get;

#[test]
fn mcp_get_returns_method_not_allowed() {
    let c = client(routes![mcp_get]);
    let r = c.get("/mcp").dispatch();
    assert_eq!(r.status(), Status::MethodNotAllowed);
}
