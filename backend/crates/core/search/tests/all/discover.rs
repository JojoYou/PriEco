//! Tests for discover: empty queries never send a request.

use prieco_core_search::discover::discover;

#[tokio::test]
async fn discover_empty_queries_do_nothing() {
    for q in ["", "   ", "\t\n"] {
        assert!(discover(q).await.is_empty(), "{:?}", q);
    }
}
