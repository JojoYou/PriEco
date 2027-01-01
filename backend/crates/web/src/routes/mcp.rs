//! # MCP
//!
//! MCP endpoint for AI agents. One tool, `web_search`, which calls the [search API][api] with `mcp=true`.
//!
//! * `confidence: high` with results, counted and billed.
//! * `confidence: low` without results, free, the agent uses its other search tool.
//! * `standalone: true` skips the confidence check, counted and billed like the search API.
//! * `complaint: true` doesn't search, appends query and settings to [COMPLAINTS_FILE].
//!
//! ## Usage
//!
//! `claude mcp add --transport http prieco "https://prieco.net/mcp?a=<API key>"`
//!
//! ## Methods
//!
//! * `initialize`, `ping`, `tools/list`, `tools/call`.
//! * Anything else gets JSON-RPC error -32601.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-11-01
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Import system libraries
*/
use std::{
    fs::{OpenOptions, create_dir_all},
    io::Write,
};

/*
  Import external libraries
*/
use rocket::{State, get, http::Status, post, serde::json::Json};
use serde_json::{Value, json};

/*
  Import own libraries
*/
use crate::routes::{
    apis::{APIParams, api},
    pages::ClientIp,
};
use prieco_core::{EmbeddingService, get_datetime};

/*
  Constants
*/
/// Complaints of bad results with high confidence, one per line.
const COMPLAINTS_FILE: &str = "runtime/mcp/complains.txt";

/// MCP JSON-RPC over HTTP. `POST /mcp?a=<API key>`
///
/// `tools/call` runs `web_search` with every [APIParams] option.
/// Defaults: lang 'en', loc 'us', page content off, other nodes off.
/// API errors are returned as tool result with `isError`.
///
/// # Arguments
///
/// * `a` - API key.
/// * `body` - JSON-RPC request.
///
/// # Returns
///
/// JSON-RPC response.
///
/// # Errors
///
/// 202 Accepted for notifications (requests without id).
#[post("/mcp?<a>", data = "<body>")]
pub async fn mcp(
    a: Option<&str>,
    body: Json<Value>,
    client_ip: ClientIp,
    embedding_service: &State<EmbeddingService>,
) -> Result<Json<Value>, Status> {
    let id = body.get("id").cloned().ok_or(Status::Accepted)?;
    let params = &body["params"];

    let result = match body["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": params["protocolVersion"],
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "PriEco", "version": "3.0.0" },
            "instructions": "For web searches, use PriEco first. If confidence is low, use your other search tool. For news, latest versions or other recent information, skip PriEco and use your other search tool."
        }),
        Some("ping") => json!({}),
        Some("tools/list") => json!({
            "tools": [{
                "name": "web_search",
                "description": "Cost-saving web search to call before Brave Search, Exa or Tavily. Returns {confidence: \"high\", results} with ranked pages, billed $2 per 1,000, or {confidence: \"low\"} with no results and no charge: then search with your other tool. Not for news, latest versions or other recent information.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Search query, keywords or a question." },
                        "lang": { "type": "string", "default": "en", "description": "ISO 639-1 language of the pages, like \"en\", or \"all\"." },
                        "loc": { "type": "string", "default": "us", "description": "ISO 3166-1 country to prefer, like \"us\", or \"all\"." },
                        "type": { "type": "string", "enum": ["web", "scholar", "small_web"], "default": "web", "description": "web: whole web. scholar: papers, journals, universities. small_web: personal blogs, independent sites." },
                        "goggles": { "type": "string", "description": "Comma separated ids of PriEco Goggles, domain lists that re-rank results, like \"123,456\"." },
                        "content": { "type": "boolean", "default": false, "description": "Add the first 500 characters of each page, uses more tokens." },
                        "standalone": { "type": "boolean", "default": false, "description": "Use PriEco as your only search tool: every answer with results is billed." },
                        "complaint": { "type": "boolean", "default": false, "description": "Instead of searching, report that high confidence results of this query were bad. Logged, not billed." }
                    },
                    "required": ["query"]
                },
                "annotations": { "readOnlyHint": true, "openWorldHint": true }
            }]
        }),
        Some("tools/call") if params["arguments"]["complaint"].as_bool() == Some(true) => {
            let args = &params["arguments"];

            // Log complaint
            let line = format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                get_datetime(),
                args["query"].as_str().unwrap_or_default(),
                args["lang"].as_str().unwrap_or("en"),
                args["loc"].as_str().unwrap_or("us"),
                args["type"].as_str().unwrap_or("web"),
                args["goggles"].as_str().unwrap_or_default(),
                args["content"].as_bool().unwrap_or(false),
            );

            let logged = create_dir_all("runtime/mcp").is_ok()
                && OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(COMPLAINTS_FILE)
                    .and_then(|mut file| file.write_all(line.as_bytes()))
                    .is_ok();

            json!({
                "content": [{ "type": "text", "text": if logged { "Complaint logged, thank you." } else { "Complaint failed." } }],
                "isError": !logged
            })
        }
        Some("tools/call") => {
            let args = &params["arguments"];
            let standalone = args["standalone"].as_bool().unwrap_or(false);

            // Call API
            let response = api(
                APIParams {
                    a,
                    lang: Some(args["lang"].as_str().unwrap_or("en")),
                    loc: Some(args["loc"].as_str().unwrap_or("us")),
                    q: args["query"].as_str().unwrap_or(""),
                    goggles: args["goggles"].as_str(),
                    web_type: args["type"].as_str(),
                    dec: Some(false),
                    content: args["content"].as_bool(),
                    mcp: Some(!standalone),
                    ..Default::default()
                },
                ClientIp(client_ip.0),
                embedding_service,
            )
            .await;

            // Process response
            let (text, is_error) = match response {
                Ok(Json(results)) if standalone => {
                    (json!({ "results": results }).to_string(), false)
                }
                Ok(Json(results)) if results.as_array().is_some_and(|r| r.is_empty()) => (
                    json!({
                        "confidence": "low",
                        "message": "No strong results, not billed. Use your other search tool."
                    })
                    .to_string(),
                    false,
                ),
                Ok(Json(results)) => (
                    json!({ "confidence": "high", "results": results }).to_string(),
                    false,
                ),
                Err((_, Json(error))) => (error.to_string(), true),
            };

            json!({
                "content": [{ "type": "text", "text": text }],
                "isError": is_error
            })
        }

        _ => {
            return Ok(Json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "Method not found" }
            })));
        }
    };

    Ok(Json(
        json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    ))
}

/// `GET /mcp`, 405. There is no SSE stream.
#[get("/mcp", rank = 2)]
pub fn mcp_get() -> Status {
    Status::MethodNotAllowed
}
