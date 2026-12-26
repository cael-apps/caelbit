//! `caelbit-claude`: the small helper program the Claude desktop app starts.
//!
//! The Claude desktop app doesn't connect to a web address on the PC; it starts a program and
//! talks to it through that program's input and output, one JSON message per line. The helper
//! answers the general questions itself (so Claude always sees CaelBit's tools) and passes tool
//! calls on to the running CaelBit.

use crate::common::{self, free_port, one_at_a_time};
use caelbit_app::state::ClaudeSettings;
use caelbit_app::AppState;
use caelbit_mcp::Manager;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A running helper, spoken to the way the Claude desktop app does.
struct Helper {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    next_id: u64,
}

impl Helper {
    fn start(settings: &Path) -> Helper {
        let mut child = Command::new(env!("CARGO_BIN_EXE_caelbit-claude"))
            .arg("--settings")
            .arg(settings)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Helper {
            child,
            stdin,
            lines,
            next_id: 0,
        }
    }

    fn write_line(&mut self, text: &str) {
        let stdin = self.stdin.as_mut().expect("the helper's input is open");
        stdin.write_all(text.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    fn read(&mut self) -> Value {
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(20))
            .expect("the helper answers");
        serde_json::from_str(&line).unwrap_or_else(|e| {
            panic!("the helper wrote something that isn't one JSON message ({e}): {line:?}")
        })
    }

    /// A request the way older clients send it; returns the whole answer.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.write_line(
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string(),
        );
        let answer = self.read();
        assert_eq!(answer["id"], id, "{answer}");
        answer
    }

    /// The handshake older clients start with.
    fn handshake(&mut self) -> Value {
        let answer = self.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "helper-tests", "version": "0" } }));
        self.write_line(
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
        );
        answer
    }

    /// Call a tool; returns (is_error, structured result, text).
    fn tool(&mut self, name: &str, args: Value) -> (bool, Value, String) {
        let answer = self.request("tools/call", json!({ "name": name, "arguments": args }));
        let result = &answer["result"];
        assert!(
            result.is_object(),
            "tools/call {name} gave no result: {answer}"
        );
        (
            result["isError"].as_bool().unwrap_or(false),
            result["structuredContent"].clone(),
            result["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        )
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A CaelBit with its settings file in a fresh folder, as the app has after it starts.
fn caelbit() -> (Arc<AppState>, Manager, tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("settings.json");
    let st = Arc::new(AppState::new());
    st.load_settings(settings.clone());
    (st, Manager::new(), dir, settings)
}

#[test]
fn claude_sees_caelbits_tools_even_when_caelbit_is_not_running() {
    let _one = one_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let mut h = Helper::start(&dir.path().join("settings.json"));
    let hello = h.handshake();
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(hello["result"]["serverInfo"]["name"], "caelbit");
    assert!(hello["result"]["capabilities"]["tools"].is_object());

    let list = h.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().expect("tools");
    assert!(tools.len() >= 20, "only {} tools", tools.len());
    assert!(tools.iter().any(|t| t["name"] == "caelbit_scan_first"));
    assert_eq!(h.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn a_tool_call_explains_what_to_do_when_caelbit_has_never_been_set_up() {
    let _one = one_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let mut h = Helper::start(&dir.path().join("settings.json"));
    h.handshake();
    let (is_error, _, text) = h.tool("caelbit_status", json!({}));
    assert!(is_error, "{text}");
    assert!(
        text.contains("Let Claude use CaelBit"),
        "it names the switch: {text}"
    );
    assert!(text.contains("Settings"), "{text}");
}

#[test]
fn a_tool_call_explains_what_to_do_when_the_switch_is_off() {
    let _one = one_at_a_time();
    let (st, m, _dir, settings) = caelbit();
    st.set_claude_settings(ClaudeSettings {
        enabled: false,
        port: free_port(),
        token: "some-old-key".into(),
    });
    m.apply(&st);
    let mut h = Helper::start(&settings);
    h.handshake();
    let (is_error, _, text) = h.tool("caelbit_status", json!({}));
    assert!(is_error, "{text}");
    assert!(text.contains("Let Claude use CaelBit"), "{text}");
}

#[test]
fn a_tool_call_explains_what_to_do_when_caelbit_is_closed() {
    let _one = one_at_a_time();
    // switched on in Settings, but CaelBit itself isn't running
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("settings.json");
    std::fs::write(
        &settings,
        json!({ "claude": { "enabled": true, "port": free_port(), "token": "a-key" } }).to_string(),
    )
    .unwrap();
    let mut h = Helper::start(&settings);
    h.handshake();
    let (is_error, _, text) = h.tool("caelbit_status", json!({}));
    assert!(is_error, "{text}");
    assert!(
        text.to_lowercase().contains("start caelbit"),
        "it says to start CaelBit: {text}"
    );
}

#[test]
fn tool_calls_reach_the_running_caelbit() {
    let _one = one_at_a_time();
    let (st, m, _dir, settings) = caelbit();
    let info = m.set_enabled(&st, true, Some(free_port()));
    assert!(info.running, "{:?}", info.error);
    st.entry_add_address(
        0x1234,
        caelbit_core::value::ValueType::U32,
        Some("Gold"),
        None,
    );

    let mut h = Helper::start(&settings);
    h.handshake();
    let (is_error, out, text) = h.tool("caelbit_status", json!({}));
    assert!(!is_error, "{text}");
    assert_eq!(out["table"]["entries"], 1);
    assert!(out["caelbit_version"].is_string());

    let (is_error, out, text) = h.tool("caelbit_table_list", json!({}));
    assert!(!is_error, "{text}");
    assert_eq!(out["entries"][0]["name"], "Gold");

    // a tool that can't do its job passes CaelBit's own explanation on
    let (is_error, _, text) = h.tool(
        "caelbit_scan_first",
        json!({ "value_type": "u32", "scan_type": "exact", "value": "5" }),
    );
    assert!(is_error);
    assert!(text.to_lowercase().contains("program"), "{text}");

    // and what Claude did shows up in CaelBit: the window is told to reload
    let before = st.status().external_rev;
    let id = out["entries"][0]["id"].clone();
    let (is_error, _, text) = h.tool("caelbit_table_update", json!({ "id": id, "name": "Coins" }));
    assert!(!is_error, "{text}");
    assert_eq!(st.table_get().entries[0].entry.name, "Coins");
    assert!(st.status().external_rev > before);
}

#[test]
fn the_helper_finds_caelbit_when_it_is_switched_on_later() {
    let _one = one_at_a_time();
    let (st, m, _dir, settings) = caelbit();
    let mut h = Helper::start(&settings);
    h.handshake();
    assert!(
        h.tool("caelbit_status", json!({})).0,
        "off: the call can't work yet"
    );

    let info = m.set_enabled(&st, true, Some(free_port()));
    assert!(info.running, "{:?}", info.error);
    let (is_error, _, text) = h.tool("caelbit_status", json!({}));
    assert!(
        !is_error,
        "switched on, without restarting the helper: {text}"
    );

    // a new key in Settings needs nothing from Claude either: the helper reads it itself
    m.new_key(&st);
    let (is_error, _, text) = h.tool("caelbit_status", json!({}));
    assert!(!is_error, "{text}");
}

#[test]
fn the_helper_offers_whatever_tools_the_running_caelbit_has() {
    let _one = one_at_a_time();
    // The helper is installed into Claude once and stays there while CaelBit gets updates. So it
    // asks the running CaelBit for its tools; its own list is only for when CaelBit is closed.
    // Here "CaelBit" is a stand-in with a tool this helper has never heard of.
    let newer = tiny_http::Server::http(("127.0.0.1", 0)).unwrap();
    let port = newer.server_addr().to_ip().unwrap().port();
    std::thread::spawn(move || {
        for mut rq in newer.incoming_requests() {
            let mut body = String::new();
            std::io::Read::read_to_string(rq.as_reader(), &mut body).unwrap();
            let msg: Value = serde_json::from_str(&body).unwrap();
            let answer = match msg["method"].as_str().unwrap_or("") {
                "tools/list" => {
                    json!({ "result": { "tools": [{ "name": "caelbit_future_tool", "description": "Something a later CaelBit can do.", "inputSchema": { "type": "object" } }] } })
                }
                "tools/call" if msg["params"]["name"] == "caelbit_future_tool" => {
                    json!({ "result": { "content": [{ "type": "text", "text": "{\"answer\":42}" }], "structuredContent": { "answer": 42 }, "isError": false } })
                }
                _ => json!({ "error": { "code": -32602, "message": "Unknown tool" } }),
            };
            let mut answer = answer;
            answer["jsonrpc"] = json!("2.0");
            answer["id"] = msg["id"].clone();
            let _ = rq.respond(tiny_http::Response::from_string(answer.to_string()));
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("settings.json");
    std::fs::write(
        &settings,
        json!({ "claude": { "enabled": true, "port": port, "token": "a-key" } }).to_string(),
    )
    .unwrap();

    let mut h = Helper::start(&settings);
    h.handshake();
    let list = h.request("tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["caelbit_future_tool"]);

    let (is_error, out, text) = h.tool("caelbit_future_tool", json!({}));
    assert!(!is_error, "{text}");
    assert_eq!(out["answer"], 42);

    // a tool neither of them has is still a protocol error
    let answer = h.request(
        "tools/call",
        json!({ "name": "caelbit_make_coffee", "arguments": {} }),
    );
    assert_eq!(answer["error"]["code"], -32602, "{answer}");
}

#[test]
fn an_unknown_tool_is_a_protocol_error() {
    let _one = one_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let mut h = Helper::start(&dir.path().join("settings.json"));
    h.handshake();
    let answer = h.request(
        "tools/call",
        json!({ "name": "caelbit_make_coffee", "arguments": {} }),
    );
    assert_eq!(answer["error"]["code"], -32602, "{answer}");
}

#[test]
fn things_caelbit_does_not_offer_get_method_not_found() {
    let _one = one_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let mut h = Helper::start(&dir.path().join("settings.json"));
    h.handshake();
    assert_eq!(
        h.request("resources/list", json!({}))["error"]["code"],
        -32601
    );
}

#[test]
fn a_line_that_is_not_json_gets_an_error_and_the_helper_carries_on() {
    let _one = one_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let mut h = Helper::start(&dir.path().join("settings.json"));
    h.write_line("this is not json");
    assert_eq!(h.read()["error"]["code"], -32700);
    h.write_line(""); // blank lines are skipped
    assert_eq!(h.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn clients_without_a_handshake_work_too() {
    let _one = one_at_a_time();
    // protocol 2026-07-28: every request says which version it speaks; there are no headers on
    // this kind of connection, so everything is in the message
    let (st, m, _dir, settings) = caelbit();
    let info = m.set_enabled(&st, true, Some(free_port()));
    assert!(info.running, "{:?}", info.error);
    let mut h = Helper::start(&settings);
    let meta = common::modern_meta();

    let found = h.request("server/discover", json!({ "_meta": meta }));
    let res = &found["result"];
    assert_eq!(res["resultType"], "complete", "{found}");
    assert!(res["supportedVersions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "2026-07-28"));
    assert!(res["ttlMs"].is_u64());

    let list = h.request("tools/list", json!({ "_meta": meta }));
    assert_eq!(list["result"]["resultType"], "complete");
    assert!(list["result"]["tools"].as_array().unwrap().len() >= 20);

    let call = h.request(
        "tools/call",
        json!({ "name": "caelbit_status", "arguments": {}, "_meta": meta }),
    );
    assert_eq!(call["result"]["resultType"], "complete", "{call}");
    assert_eq!(call["result"]["isError"], false);
    assert!(call["result"]["structuredContent"]["caelbit_version"].is_string());

    // a version CaelBit doesn't know is refused the way that protocol says
    let mut wrong = common::modern_meta();
    wrong["io.modelcontextprotocol/protocolVersion"] = json!("2027-01-01");
    let refused = h.request("tools/list", json!({ "_meta": wrong }));
    assert_eq!(refused["error"]["code"], -32022, "{refused}");
}

#[test]
fn two_calls_at_once_are_both_answered() {
    let _one = one_at_a_time();
    let (st, m, _dir, settings) = caelbit();
    assert!(m.set_enabled(&st, true, Some(free_port())).running);
    let mut h = Helper::start(&settings);
    h.handshake();
    h.write_line(&json!({ "jsonrpc": "2.0", "id": "a", "method": "tools/call", "params": { "name": "caelbit_status", "arguments": {} } }).to_string());
    h.write_line(&json!({ "jsonrpc": "2.0", "id": "b", "method": "tools/call", "params": { "name": "caelbit_table_list", "arguments": {} } }).to_string());
    let mut ids = vec![
        h.read()["id"].as_str().unwrap().to_string(),
        h.read()["id"].as_str().unwrap().to_string(),
    ];
    ids.sort();
    assert_eq!(ids, ["a", "b"]);
}

#[test]
fn the_helper_stops_when_claude_closes_it() {
    let _one = one_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let mut h = Helper::start(&dir.path().join("settings.json"));
    h.handshake();
    h.stdin.take(); // Claude closes the helper's input to say it is done
    let start = Instant::now();
    loop {
        if let Some(status) = h.child.try_wait().unwrap() {
            assert!(status.success(), "{status}");
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "the helper is still running"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_answer_that_is_asked_for_just_before_closing_is_still_written() {
    let _one = one_at_a_time();
    // e.g. a script that pipes one request in and reads the answer
    let dir = tempfile::tempdir().unwrap();
    let mut h = Helper::start(&dir.path().join("settings.json"));
    h.write_line(&json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": "caelbit_status", "arguments": {} } }).to_string());
    h.stdin.take();
    let answer = h.read();
    assert_eq!(answer["id"], 7);
    assert_eq!(answer["result"]["isError"], true);
}

#[test]
fn the_settings_are_in_the_folder_the_cael_apps_share() {
    // the app itself asks the same function (app/src/main.rs), so the helper finds what it saves
    let path =
        caelbit_mcp::helper::default_settings_path().expect("this computer has a settings folder");
    let folders = if cfg!(windows) {
        ["Cael", "CaelBit"]
    } else {
        ["cael", "caelbit"]
    };
    assert!(
        path.ends_with(Path::new(folders[0]).join(folders[1]).join("settings.json")),
        "{}",
        path.display()
    );
}
