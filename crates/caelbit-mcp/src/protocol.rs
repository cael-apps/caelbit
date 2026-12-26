//! The MCP messages.
//!
//! Two generations of the protocol are answered on the same endpoint:
//!
//! * **2026-07-28** has no handshake. Every request carries its protocol version and the client's
//!   capabilities in `params._meta`, mirrored in HTTP headers that have to agree with the body.
//! * **2025-03-26 to 2025-11-25** start with an `initialize` request; later requests carry no
//!   such metadata.
//!
//! The server keeps no sessions in either case: each request is answered on its own, with one
//! JSON object.
//!
//! The same messages arrive two ways: over HTTP (the server inside CaelBit), and over the input
//! and output of the `caelbit-claude` helper program, where there are no headers and everything
//! is in the message itself.

use crate::{Reply, LEGACY_VERSIONS, MODERN_VERSIONS};
use base64::Engine;
use serde_json::{json, Value};

const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPS_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_INFO_KEY: &str = "io.modelcontextprotocol/serverInfo";

// JSON-RPC and MCP error codes
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_VERSION: i64 = -32022;

/// How long a client may keep the tool list before asking again: five minutes.
const KEEP_MS: u64 = 5 * 60 * 1000;

/// What the model is told about this server.
const INSTRUCTIONS: &str = "CaelBit is a memory editor for single-player PC games, running on the user's PC. These tools act on the same CaelBit window the user is looking at, so the user sees what you do.\n\nTypical flow: caelbit_list_programs, then caelbit_attach, then caelbit_scan_first with a number the user can see in the game. Ask the user to change that number in the game, then caelbit_scan_next with the new number. Repeat until few addresses are left, then caelbit_table_add, and caelbit_table_set_value or caelbit_table_freeze. A freeze can work one way only: with way \"no_drop\" the value may rise but is put back when it falls, which suits health; \"no_rise\" is the reverse.\n\nAddresses are hexadecimal text. If a value you write is changed straight back by the game, that address is only a copy for the screen: look for the number it is worked out from instead (many games store damage taken, and show maximum health minus damage).\n\nA table can come with extensions: scripts that find the game's values and give its entries their addresses. caelbit_table_open opens a table, caelbit_extension_list shows its extensions and caelbit_extension_set turns one on. When entries show no value, look there and in caelbit_log first.\n\nOnly use this with single-player games, and tell the user before you change values or open another table.";

/// The MCP request headers that mirror the body (2026-07-28).
pub(crate) struct Headers {
    pub version: Option<String>,
    pub method: Option<String>,
    pub name: Option<String>,
}

pub(crate) fn error(id: Value, code: i64, message: &str) -> Value {
    if id.is_null() {
        json!({ "jsonrpc": "2.0", "error": { "code": code, "message": message } })
    } else {
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
    }
}

fn result(id: &Value, result: Value) -> Reply {
    Reply::json(
        200,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

fn fail(status: u16, id: &Value, code: i64, message: &str) -> Reply {
    Reply::json(status, &error(id.clone(), code, message))
}

fn server_info() -> Value {
    json!({ "name": "caelbit", "title": "CaelBit", "version": env!("CARGO_PKG_VERSION") })
}

fn all_versions() -> Vec<&'static str> {
    MODERN_VERSIONS
        .iter()
        .chain(LEGACY_VERSIONS.iter())
        .copied()
        .collect()
}

fn unsupported(id: &Value, requested: &str) -> Reply {
    let mut body = error(
        id.clone(),
        UNSUPPORTED_VERSION,
        "Unsupported protocol version",
    );
    body["error"]["data"] = json!({ "supported": all_versions(), "requested": requested });
    Reply::json(400, &body)
}

/// Is this a version name from 2026-07-28 or later (so: a version without a handshake)?
fn looks_modern(version: &str) -> bool {
    let date_like = version.len() == 10
        && version.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    date_like && version >= MODERN_VERSIONS[MODERN_VERSIONS.len() - 1]
}

/// `Mcp-Name` may be plain, or Base64 in the form `=?base64?...?=`.
fn decode_name(value: &str) -> Option<String> {
    match value
        .strip_prefix("=?base64?")
        .and_then(|v| v.strip_suffix("?="))
    {
        Some(b64) => base64::engine::general_purpose::STANDARD
            .decode(b64)
            .ok()
            .and_then(|b| String::from_utf8(b).ok()),
        None => Some(value.to_string()),
    }
}

/// The tools on offer, and how to run one. Inside CaelBit this is the tools themselves; in the
/// helper program it is the running CaelBit, asked over its local connection.
pub(crate) trait ToolSet {
    /// The tool descriptions, as `tools/list` returns them.
    fn list(&self) -> Vec<Value>;
    /// Run a tool by name with its arguments. `None`: there is no such tool. `Err`: the tool
    /// ran but couldn't do what was asked; the sentence is for the model.
    fn call(&self, name: &str, args: &Value) -> Option<Result<Value, String>>;
}

type Tools<'a> = &'a dyn ToolSet;

/// Answer one message. `headers` are the MCP headers of an HTTP request; `None` when the message
/// didn't come over HTTP (then the reply's HTTP status means nothing and only its body counts).
pub(crate) fn handle(tools: Tools, headers: Option<&Headers>, body: &str) -> Reply {
    let msg: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => {
            return fail(
                400,
                &Value::Null,
                PARSE_ERROR,
                &format!("That isn't valid JSON: {e}"),
            )
        }
    };
    if !msg.is_object() {
        return fail(
            400,
            &Value::Null,
            INVALID_REQUEST,
            "Send one JSON-RPC message per request.",
        );
    }
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        if msg.get("result").is_some() || msg.get("error").is_some() {
            return Reply::empty(202); // a response from an older client: nothing to do with it
        }
        return fail(400, &id, INVALID_REQUEST, "The message has no method.");
    };
    if id.is_null() {
        return Reply::empty(202); // a notification
    }
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
    let body_version = params
        .get("_meta")
        .and_then(|m| m.get(VERSION_KEY))
        .and_then(Value::as_str);

    if method == "initialize" && body_version.is_none() {
        return initialize(&id, &params);
    }
    let modern = body_version.is_some()
        || headers
            .and_then(|h| h.version.as_deref())
            .map(looks_modern)
            .unwrap_or(false);
    if modern {
        modern_request(tools, headers, &id, method, &params, body_version)
    } else {
        legacy_request(tools, headers, &id, method, &params)
    }
}

// ------------------------------------------------------------ older clients

fn initialize(id: &Value, params: &Value) -> Reply {
    let asked = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    let version = if LEGACY_VERSIONS.contains(&asked) {
        asked
    } else {
        LEGACY_VERSIONS[0]
    };
    result(
        id,
        json!({ "protocolVersion": version, "capabilities": { "tools": {} }, "serverInfo": server_info(), "instructions": INSTRUCTIONS }),
    )
}

fn legacy_request(
    tools: Tools,
    headers: Option<&Headers>,
    id: &Value,
    method: &str,
    params: &Value,
) -> Reply {
    if let Some(v) = headers.and_then(|h| h.version.as_deref()) {
        if !LEGACY_VERSIONS.contains(&v) {
            return unsupported(id, v);
        }
    }
    match method {
        "ping" => result(id, json!({})),
        "tools/list" => result(id, json!({ "tools": tools.list() })),
        "tools/call" => match call_tool(tools, params) {
            Ok(r) => result(id, r),
            Err(message) => fail(200, id, INVALID_PARAMS, &message),
        },
        _ => fail(
            200,
            id,
            METHOD_NOT_FOUND,
            &format!("CaelBit doesn't offer \"{method}\". It offers tools only."),
        ),
    }
}

// ------------------------------------------------------------ 2026-07-28 clients

fn modern_request(
    tools: Tools,
    headers: Option<&Headers>,
    id: &Value,
    method: &str,
    params: &Value,
    body_version: Option<&str>,
) -> Reply {
    let no_version = || {
        fail(
            400,
            id,
            INVALID_PARAMS,
            &format!("params._meta[\"{VERSION_KEY}\"] is missing."),
        )
    };
    // over HTTP the headers repeat what the message says, and the two have to agree
    if let Some(headers) = headers {
        let Some(header_version) = headers.version.as_deref() else {
            return fail(
                400,
                id,
                HEADER_MISMATCH,
                "Header mismatch: the MCP-Protocol-Version header is missing.",
            );
        };
        let Some(version) = body_version else {
            return no_version();
        };
        if header_version != version {
            return fail(400, id, HEADER_MISMATCH, &format!("Header mismatch: MCP-Protocol-Version header value '{header_version}' does not match body value '{version}'."));
        }
        match headers.method.as_deref() {
            None => return fail(400, id, HEADER_MISMATCH, "Header mismatch: the Mcp-Method header is missing."),
            Some(m) if m != method => return fail(400, id, HEADER_MISMATCH, &format!("Header mismatch: Mcp-Method header value '{m}' does not match body value '{method}'.")),
            Some(_) => {}
        }
    }
    let Some(version) = body_version else {
        return no_version();
    };
    if !MODERN_VERSIONS.contains(&version) {
        return unsupported(id, version);
    }
    if !params
        .get("_meta")
        .and_then(|m| m.get(CAPS_KEY))
        .map(Value::is_object)
        .unwrap_or(false)
    {
        return fail(
            400,
            id,
            INVALID_PARAMS,
            &format!("params._meta[\"{CAPS_KEY}\"] is missing."),
        );
    }
    let complete = |mut r: Value| {
        r["resultType"] = json!("complete");
        r["_meta"] = json!({ SERVER_INFO_KEY: server_info() });
        result(id, r)
    };
    // Answers a client may keep ("cacheable results") have to say for how long, and whether they
    // are the same for everyone. CaelBit's are fixed for as long as this version runs.
    let keepable = |mut r: Value| {
        r["ttlMs"] = json!(KEEP_MS);
        r["cacheScope"] = json!("public");
        complete(r)
    };
    match method {
        "server/discover" => keepable(
            json!({ "supportedVersions": all_versions(), "capabilities": { "tools": {} }, "instructions": INSTRUCTIONS }),
        ),
        "ping" => complete(json!({})),
        "tools/list" => keepable(json!({ "tools": tools.list() })),
        "tools/call" => {
            if let Some(headers) = headers {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                match headers.name.as_deref().map(decode_name) {
                    None => return fail(400, id, HEADER_MISMATCH, "Header mismatch: the Mcp-Name header is missing."),
                    Some(None) => return fail(400, id, HEADER_MISMATCH, "Header mismatch: the Mcp-Name header can't be decoded."),
                    Some(Some(n)) if n != name => return fail(400, id, HEADER_MISMATCH, &format!("Header mismatch: Mcp-Name header value '{n}' does not match body value '{name}'.")),
                    Some(Some(_)) => {}
                }
            }
            match call_tool(tools, params) {
                Ok(r) => complete(r),
                Err(message) => fail(200, id, INVALID_PARAMS, &message),
            }
        }
        _ => fail(
            404,
            id,
            METHOD_NOT_FOUND,
            &format!("CaelBit doesn't offer \"{method}\". It offers tools only."),
        ),
    }
}

// ------------------------------------------------------------ both

/// Run a tool. `Err` is a protocol error (unknown tool, malformed call); a tool that runs but
/// can't do what was asked comes back as a normal result with `isError: true`, so the model can
/// read the reason and try something else.
fn call_tool(tools: Tools, params: &Value) -> Result<Value, String> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or("tools/call needs a tool name.")?;
    let no_args = json!({});
    let args = match params.get("arguments") {
        None | Some(Value::Null) => &no_args,
        Some(a) if a.is_object() => a,
        Some(_) => return Err("The tool's arguments have to be a JSON object.".into()),
    };
    match tools.call(name, args) {
        None => Err(format!("Unknown tool: {name}")),
        Some(Ok(value)) => Ok(
            json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": false }),
        ),
        Some(Err(message)) => {
            Ok(json!({ "content": [{ "type": "text", "text": message }], "isError": true }))
        }
    }
}
