//! Helpers shared by the tests: a tiny HTTP client (so the tests see exactly what goes over the
//! wire), and shortcuts for the two ways a Claude client can talk to the server.
#![allow(dead_code)]

use caelbit_app::AppState;
use caelbit_mcp::{Config, Server};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

/// Tests that pick a free port and then start something on it take this first. Otherwise two
/// tests running at the same moment can be handed the same port, and one of them finds it taken.
pub fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A port that is free right now.
pub fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

pub const KEY: &str = "test-key-123";
pub const MODERN: &str = "2026-07-28";

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {:?}", self.body))
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// One HTTP request, written by hand. `headers` are sent exactly as given (plus Content-Length
/// and Connection: close).
pub fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Reply {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let body = body.unwrap_or("");
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap_or("")
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Reply {
        status,
        headers,
        body: body.to_string(),
    }
}

pub fn host(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

fn bearer() -> String {
    format!("Bearer {KEY}")
}

/// A request the way clients from before 2026-07-28 send it (after their `initialize` handshake).
pub fn legacy(port: u16, method: &str, params: Value) -> Reply {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
    let h = host(port);
    let auth = bearer();
    http(
        port,
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
            ("MCP-Protocol-Version", "2025-06-18"),
        ],
        Some(&body),
    )
}

/// The `_meta` block every 2026-07-28 request carries.
pub fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MODERN,
        "io.modelcontextprotocol/clientInfo": { "name": "caelbit-tests", "version": "0" },
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

/// A request the way 2026-07-28 clients send it: no handshake, everything in each request.
pub fn modern(port: u16, method: &str, mut params: Value) -> Reply {
    params["_meta"] = modern_meta();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
    let h = host(port);
    let auth = bearer();
    let mut headers: Vec<(&str, &str)> = vec![
        ("Host", &h),
        ("Authorization", &auth),
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
        ("MCP-Protocol-Version", MODERN),
        ("Mcp-Method", method),
    ];
    let name = params["name"].as_str().map(|s| s.to_string());
    if let Some(n) = &name {
        headers.push(("Mcp-Name", n));
    }
    http(port, "POST", "/mcp", &headers, Some(&body))
}

/// Call a tool (the modern way) and return (is_error, structured result, text).
pub fn tool(port: u16, name: &str, args: Value) -> (bool, Value, String) {
    let r = modern(
        port,
        "tools/call",
        json!({ "name": name, "arguments": args }),
    );
    assert_eq!(r.status, 200, "tools/call {name}: {}", r.body);
    let v = r.json();
    let result = &v["result"];
    assert!(
        result.is_object(),
        "tools/call {name} gave no result: {}",
        r.body
    );
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    (
        result["isError"].as_bool().unwrap_or(false),
        result["structuredContent"].clone(),
        text,
    )
}

/// Call a tool that is expected to work, and return its structured result.
pub fn ok(port: u16, name: &str, args: Value) -> Value {
    let (is_error, out, text) = tool(port, name, args);
    assert!(!is_error, "{name} failed: {text}");
    out
}

/// Call a tool that is expected to fail, and return the message.
pub fn err(port: u16, name: &str, args: Value) -> String {
    let (is_error, _, text) = tool(port, name, args);
    assert!(is_error, "{name} should have failed but gave: {text}");
    text
}

pub fn start() -> (Arc<AppState>, Server) {
    let st = Arc::new(AppState::new());
    let server = {
        let _guard = one_at_a_time();
        Server::start(
            st.clone(),
            Config {
                port: 0,
                token: KEY.into(),
            },
        )
        .expect("server starts")
    };
    (st, server)
}
