//! What the server does on the wire: who may connect, and the two generations of the MCP
//! protocol (the 2026-07-28 revision without a handshake, and the older `initialize` handshake).

use crate::common::*;
use serde_json::json;
use std::net::TcpStream;

// ------------------------------------------------------------ who may connect

#[test]
fn a_request_without_the_key_is_refused() {
    let (_st, server) = start();
    let h = host(server.port());
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[("Host", &h), ("Content-Type", "application/json")],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    );
    assert_eq!(r.status, 401);
    assert!(r
        .header("WWW-Authenticate")
        .unwrap_or("")
        .starts_with("Bearer"));
}

#[test]
fn a_request_with_a_wrong_key_is_refused() {
    let (_st, server) = start();
    let h = host(server.port());
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Authorization", "Bearer not-the-key"),
            ("Content-Type", "application/json"),
        ],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    );
    assert_eq!(r.status, 401);
}

#[test]
fn a_request_from_a_web_page_on_another_site_is_refused() {
    let (_st, server) = start();
    let h = host(server.port());
    let auth = format!("Bearer {KEY}");
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Origin", "https://evil.example"),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
        ],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    );
    assert_eq!(r.status, 403);
}

#[test]
fn a_request_addressed_to_another_host_name_is_refused() {
    // DNS rebinding: a web page reaches 127.0.0.1 under its own host name
    let (_st, server) = start();
    let auth = format!("Bearer {KEY}");
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[
            ("Host", "evil.example:1234"),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
        ],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    );
    assert_eq!(r.status, 403);
}

#[test]
fn only_post_is_allowed() {
    let (_st, server) = start();
    let h = host(server.port());
    let auth = format!("Bearer {KEY}");
    for method in ["GET", "DELETE"] {
        let r = http(
            server.port(),
            method,
            "/mcp",
            &[("Host", &h), ("Authorization", &auth)],
            None,
        );
        assert_eq!(r.status, 405, "{method}");
    }
}

#[test]
fn other_paths_do_not_exist() {
    let (_st, server) = start();
    let h = host(server.port());
    let auth = format!("Bearer {KEY}");
    let r = http(
        server.port(),
        "POST",
        "/other",
        &[
            ("Host", &h),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
        ],
        Some("{}"),
    );
    assert_eq!(r.status, 404);
}

#[test]
fn text_that_is_not_json_is_a_parse_error() {
    let (_st, server) = start();
    let h = host(server.port());
    let auth = format!("Bearer {KEY}");
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
        ],
        Some("{not json"),
    );
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"]["code"], -32700);
}

#[test]
fn stopping_the_server_closes_the_port() {
    let (_st, server) = start();
    let port = server.port();
    assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
    server.stop();
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_err(),
        "nothing should be listening after stop"
    );
}

// ------------------------------------------------------------ older clients (initialize handshake)

#[test]
fn an_older_client_can_do_the_initialize_handshake() {
    let (_st, server) = start();
    let h = host(server.port());
    let auth = format!("Bearer {KEY}");
    let body = json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "old-client", "version": "1" } } })
    .to_string();
    // no MCP-Protocol-Version header on the first request
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ],
        Some(&body),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r
        .header("Content-Type")
        .unwrap_or("")
        .starts_with("application/json"));
    let v = r.json();
    assert_eq!(v["id"], 0);
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
    assert!(v["result"]["capabilities"]["tools"].is_object());
    assert_eq!(v["result"]["serverInfo"]["name"], "caelbit");
    assert!(v["result"]["instructions"].as_str().unwrap_or("").len() > 40);
    assert!(
        r.header("Mcp-Session-Id").is_none(),
        "the server keeps no sessions"
    );
}

#[test]
fn an_older_client_asking_for_an_unknown_version_gets_the_newest_older_one() {
    let (_st, server) = start();
    let r = legacy(
        server.port(),
        "initialize",
        json!({ "protocolVersion": "2024-01-01", "capabilities": {}, "clientInfo": { "name": "x", "version": "1" } }),
    );
    assert_eq!(r.json()["result"]["protocolVersion"], "2025-11-25");
}

#[test]
fn a_notification_is_accepted_without_a_body() {
    let (_st, server) = start();
    let h = host(server.port());
    let auth = format!("Bearer {KEY}");
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            ("MCP-Protocol-Version", "2025-06-18"),
        ],
        Some(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
    );
    assert_eq!(r.status, 202);
    assert_eq!(r.body, "");
}

#[test]
fn an_older_client_can_ping_and_list_tools() {
    let (_st, server) = start();
    let r = legacy(server.port(), "ping", json!({}));
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["result"], json!({}));

    let r = legacy(server.port(), "tools/list", json!({}));
    let v = r.json();
    let tools = v["result"]["tools"].as_array().expect("tools");
    assert!(tools.iter().any(|t| t["name"] == "caelbit_status"));
    assert!(
        v["result"].get("resultType").is_none(),
        "older clients don't know resultType"
    );
}

#[test]
fn an_older_client_gets_method_not_found_for_things_caelbit_does_not_offer() {
    let (_st, server) = start();
    let r = legacy(server.port(), "resources/list", json!({}));
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["error"]["code"], -32601);
}

// ------------------------------------------------------------ 2026-07-28 clients (no handshake)

#[test]
fn discover_tells_a_new_client_what_the_server_speaks() {
    let (_st, server) = start();
    let r = modern(server.port(), "server/discover", json!({}));
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    let res = &v["result"];
    assert_eq!(res["resultType"], "complete");
    let versions: Vec<&str> = res["supportedVersions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(versions.contains(&"2026-07-28"));
    assert!(versions.contains(&"2025-06-18"));
    assert!(res["capabilities"]["tools"].is_object());
    assert_eq!(
        res["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "caelbit"
    );
    // 2026-07-28: answers a client may keep for a while have to say for how long, and whether
    // they are the same for everyone (the official client refuses the answer without these)
    assert!(res["ttlMs"].as_u64().is_some(), "{res}");
    assert_eq!(res["cacheScope"], "public");
}

#[test]
fn a_new_client_can_list_tools_without_any_handshake() {
    let (_st, server) = start();
    let r = modern(server.port(), "tools/list", json!({}));
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["result"]["resultType"], "complete");
    assert!(
        v["result"]["ttlMs"].as_u64().is_some(),
        "the tool list has to say how long it may be kept"
    );
    assert_eq!(v["result"]["cacheScope"], "public");
    let tools = v["result"]["tools"].as_array().unwrap();
    assert!(tools.len() >= 15, "only {} tools", tools.len());
    for t in tools {
        let name = t["name"].as_str().unwrap();
        assert!(name.starts_with("caelbit_"), "{name}");
        assert!(
            t["description"].as_str().unwrap().len() > 20,
            "{name} needs a description"
        );
        assert_eq!(t["inputSchema"]["type"], "object", "{name}");
        assert!(
            t["annotations"]["readOnlyHint"].is_boolean(),
            "{name} needs annotations"
        );
    }
}

#[test]
fn a_version_the_server_does_not_speak_is_refused_with_the_list_it_does() {
    let (_st, server) = start();
    let h = host(server.port());
    let auth = format!("Bearer {KEY}");
    let body = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list", "params": { "_meta": {
        "io.modelcontextprotocol/protocolVersion": "2030-01-01", "io.modelcontextprotocol/clientCapabilities": {} } } })
    .to_string();
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            ("MCP-Protocol-Version", "2030-01-01"),
            ("Mcp-Method", "tools/list"),
        ],
        Some(&body),
    );
    assert_eq!(r.status, 400);
    let v = r.json();
    assert_eq!(v["id"], 7);
    assert_eq!(v["error"]["code"], -32022);
    assert_eq!(v["error"]["data"]["requested"], "2030-01-01");
    assert!(v["error"]["data"]["supported"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x == "2026-07-28"));
}

#[test]
fn headers_that_disagree_with_the_body_are_refused() {
    let (_st, server) = start();
    let h = host(server.port());
    let auth = format!("Bearer {KEY}");
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": modern_meta() } }).to_string();
    // the header names a different method than the body
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            ("MCP-Protocol-Version", MODERN),
            ("Mcp-Method", "tools/call"),
        ],
        Some(&body),
    );
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"]["code"], -32020);
    // the Mcp-Method header is missing
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            ("MCP-Protocol-Version", MODERN),
        ],
        Some(&body),
    );
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"]["code"], -32020);
}

#[test]
fn a_tool_call_must_name_the_tool_in_the_header_too() {
    let (_st, server) = start();
    let h = host(server.port());
    let auth = format!("Bearer {KEY}");
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "caelbit_status", "arguments": {}, "_meta": modern_meta() } }).to_string();
    let base = [
        ("Host", h.as_str()),
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json"),
        ("MCP-Protocol-Version", MODERN),
        ("Mcp-Method", "tools/call"),
    ];

    let mut wrong = base.to_vec();
    wrong.push(("Mcp-Name", "caelbit_detach"));
    let r = http(server.port(), "POST", "/mcp", &wrong, Some(&body));
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"]["code"], -32020);

    // "caelbit_status" in the Base64 form the protocol allows
    let mut encoded = base.to_vec();
    encoded.push(("Mcp-Name", "=?base64?Y2FlbGJpdF9zdGF0dXM=?="));
    let r = http(server.port(), "POST", "/mcp", &encoded, Some(&body));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["result"]["resultType"], "complete");
}

#[test]
fn a_new_request_without_client_capabilities_is_malformed() {
    let (_st, server) = start();
    let h = host(server.port());
    let auth = format!("Bearer {KEY}");
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": MODERN } } }).to_string();
    let r = http(
        server.port(),
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            ("MCP-Protocol-Version", MODERN),
            ("Mcp-Method", "tools/list"),
        ],
        Some(&body),
    );
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"]["code"], -32602);
}

#[test]
fn a_method_caelbit_does_not_offer_is_not_found_for_new_clients() {
    let (_st, server) = start();
    let r = modern(server.port(), "resources/list", json!({}));
    assert_eq!(r.status, 404);
    assert_eq!(r.json()["error"]["code"], -32601);
}

// ------------------------------------------------------------ tools, in general

#[test]
fn an_unknown_tool_is_a_protocol_error() {
    let (_st, server) = start();
    let r = modern(
        server.port(),
        "tools/call",
        json!({ "name": "caelbit_nope", "arguments": {} }),
    );
    assert_eq!(r.json()["error"]["code"], -32602);
}

#[test]
fn status_says_when_no_program_is_chosen() {
    let (_st, server) = start();
    let out = ok(server.port(), "caelbit_status", json!({}));
    assert_eq!(out["attached"], json!(null));
    assert_eq!(out["table"]["entries"], 0);
    assert!(out["caelbit_version"].as_str().is_some());
}

#[test]
fn status_and_the_table_listing_say_which_version_of_a_table_is_open() {
    let (st, server) = start();
    // a table without a version says so
    assert_eq!(
        ok(server.port(), "caelbit_status", json!({}))["table"]["version"],
        json!(null)
    );
    assert_eq!(
        ok(server.port(), "caelbit_table_list", json!({}))["version"],
        json!(null)
    );
    // version 3 of a table
    st.table_set_info("Wrath".into(), None, None, Some(3));
    let out = ok(server.port(), "caelbit_status", json!({}));
    assert_eq!(
        (
            out["table"]["name"].as_str(),
            out["table"]["version"].as_u64()
        ),
        (Some("Wrath"), Some(3))
    );
    assert_eq!(
        ok(server.port(), "caelbit_table_list", json!({}))["version"],
        3
    );
}

#[test]
fn a_tool_that_cannot_work_explains_itself_instead_of_breaking_the_protocol() {
    let (_st, server) = start();
    let msg = err(
        server.port(),
        "caelbit_scan_first",
        json!({ "value_type": "i32", "scan_type": "exact", "value": "5" }),
    );
    assert!(
        msg.to_lowercase().contains("program"),
        "should say to choose a program first: {msg}"
    );
}

#[test]
fn a_tool_call_with_a_missing_argument_says_which_one() {
    let (_st, server) = start();
    let msg = err(
        server.port(),
        "caelbit_table_set_value",
        json!({ "value": "5" }),
    );
    assert!(msg.contains("ids"), "{msg}");
}

#[test]
fn an_older_client_can_call_tools_too() {
    let (_st, server) = start();
    let r = legacy(
        server.port(),
        "tools/call",
        json!({ "name": "caelbit_status", "arguments": {} }),
    );
    assert_eq!(r.status, 200);
    let v = r.json();
    assert_eq!(v["result"]["isError"], false);
    assert!(v["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("attached"));
    assert!(v["result"].get("resultType").is_none());
}
