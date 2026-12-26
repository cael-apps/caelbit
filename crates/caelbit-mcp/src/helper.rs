//! The work of `caelbit-claude`, the small helper program the Claude desktop app starts.
//!
//! The Claude desktop app doesn't connect to an address on the PC. It starts a program and talks
//! to it through that program's input and output, one JSON message per line ("stdio"). This
//! helper is that program. It answers the general questions itself, so Claude sees CaelBit's
//! tools even while CaelBit is closed. The tool list and the tool calls come from the running
//! CaelBit, over its local connection, so the helper keeps working when CaelBit is updated.
//!
//! The helper needs no setup: it reads the port and the key from CaelBit's own settings file,
//! each time it passes a call on. So switching the connection on later, or making a new key,
//! needs nothing from Claude.

use crate::{protocol, tools, PATH};
use caelbit_app::state::ClaudeSettings;
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The name of the switch in CaelBit's Settings, as the user sees it.
const SWITCH: &str = "Let Claude use CaelBit";

/// How long the helper waits for CaelBit to answer one call. CaelBit's own tools give up waiting
/// for a scan well before this.
const CALL_TIMEOUT: Duration = Duration::from_secs(90);

/// Where CaelBit keeps its settings: on Windows `%APPDATA%\Cael\CaelBit\settings.json`, in the
/// folder it shares with the other Cael apps. The app and this helper both ask here, so the helper
/// always reads the file the app writes.
pub fn default_settings_path() -> Option<PathBuf> {
    let (family, app) = if cfg!(windows) {
        ("Cael", "CaelBit")
    } else {
        ("cael", "caelbit")
    };
    dirs::config_dir().map(|d| d.join(family).join(app).join("settings.json"))
}

/// Read messages from `input` and write the answers to `output` until the input closes.
pub fn run(settings: PathBuf, input: impl BufRead, output: impl Write + Send + 'static) {
    let output = Arc::new(Mutex::new(output));
    let settings = Arc::new(settings);
    let mut calls = Vec::new();
    for line in input.lines() {
        let Ok(line) = line else { break };
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        if line.contains("tools/call") {
            // a tool call can take a while (a scan); don't hold up the next message
            let (settings, output) = (Arc::clone(&settings), Arc::clone(&output));
            calls.push(std::thread::spawn(move || {
                answer(&settings, &line, &output)
            }));
            calls.retain(|c| !c.is_finished());
        } else {
            answer(&settings, &line, &output);
        }
    }
    // the input closed: Claude is done. Give calls that are still running a moment to answer.
    let deadline = Instant::now() + Duration::from_secs(3);
    while calls.iter().any(|c| !c.is_finished()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn answer(settings: &Path, line: &str, output: &Mutex<impl Write>) {
    let reply = protocol::handle(&Remote(settings), None, line);
    if let Some(body) = reply.body {
        let mut out = output.lock().unwrap();
        // one message per line, and nothing else, ever, on the output
        let _ = out
            .write_all(body.as_bytes())
            .and_then(|_| out.write_all(b"\n"))
            .and_then(|_| out.flush());
    }
}

/// The tools of the CaelBit that is running on this PC.
struct Remote<'a>(&'a Path);

impl protocol::ToolSet for Remote<'_> {
    /// The running CaelBit's own list, so a newer CaelBit's tools show up without reinstalling the
    /// helper. While CaelBit can't be reached: the list this helper was built with.
    fn list(&self) -> Vec<Value> {
        match ask(self.0, "tools/list", json!({})) {
            Ok(reply) => reply["result"]["tools"]
                .as_array()
                .cloned()
                .unwrap_or_else(tools::list),
            Err(_) => tools::list(),
        }
    }

    fn call(&self, name: &str, args: &Value) -> Option<Result<Value, String>> {
        let reply = match ask(
            self.0,
            "tools/call",
            json!({ "name": name, "arguments": args }),
        ) {
            Ok(reply) => reply,
            // CaelBit can't be reached: say why, if it is a tool CaelBit is known to have
            Err(why) => return tools::exists(name).then_some(Err(why)),
        };
        if let Some(result) = reply.get("result") {
            if result
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                return Some(Err(result["content"][0]["text"]
                    .as_str()
                    .unwrap_or("CaelBit couldn't do that.")
                    .to_string()));
            }
            return Some(Ok(result
                .get("structuredContent")
                .cloned()
                .unwrap_or(Value::Null)));
        }
        let message = reply["error"]["message"]
            .as_str()
            .unwrap_or("CaelBit couldn't do that.");
        if message.starts_with("Unknown tool") {
            return None;
        }
        Some(Err(message.to_string()))
    }
}

fn read_settings(path: &Path) -> Option<ClaudeSettings> {
    let text = std::fs::read_to_string(path).ok()?;
    let all: Value = serde_json::from_str(&text).ok()?;
    serde_json::from_value(all.get("claude")?.clone()).ok()
}

/// Send one request to the running CaelBit and return its answer (a JSON-RPC response). `Err` is
/// a sentence for the model saying why CaelBit couldn't be reached and what the user can do.
fn ask(settings: &Path, method: &str, params: Value) -> Result<Value, String> {
    let Some(cfg) = read_settings(settings).filter(|c| c.enabled && !c.token.is_empty()) else {
        return Err(format!("CaelBit's connection for Claude is switched off. Ask the user to open CaelBit, click Settings, and turn on \"{SWITCH}\". Then try again."));
    };
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
    let (status, text) = match post(cfg.port, &cfg.token, &body) {
        Ok(reply) => reply,
        Err(Problem::NotThere) => {
            return Err(format!("CaelBit isn't running. Ask the user to start CaelBit, then try again. (If CaelBit is open, its Settings will say why \"{SWITCH}\" couldn't start.)"));
        }
        Err(Problem::NoAnswer) => {
            return Err(
                "CaelBit took too long to answer. Call caelbit_status to see what it is doing."
                    .into(),
            )
        }
    };
    if status == 401 {
        return Err(format!("Something on this PC answers on CaelBit's port ({}) but refuses CaelBit's key. Another program may be using that port: ask the user to choose a different port in CaelBit's Settings.", cfg.port));
    }
    serde_json::from_str(&text)
        .map_err(|_| format!("CaelBit's answer couldn't be read (HTTP status {status})."))
}

enum Problem {
    /// Nothing is listening: CaelBit is closed, or its connection didn't start.
    NotThere,
    /// Connected, but no (complete) answer came.
    NoAnswer,
}

/// One HTTP POST to the CaelBit on this PC. Written by hand: it is the only request the helper
/// ever makes, and this keeps the helper small.
fn post(port: u16, token: &str, body: &str) -> Result<(u16, String), Problem> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream =
        TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|_| Problem::NotThere)?;
    let _ = stream.set_read_timeout(Some(CALL_TIMEOUT));
    let request = format!(
        "POST {PATH} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nAccept: application/json\r\nMCP-Protocol-Version: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        crate::LEGACY_VERSIONS[0],
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|_| Problem::NoAnswer)?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|_| Problem::NoAnswer)?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").ok_or(Problem::NoAnswer)?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or(Problem::NoAnswer)?;
    Ok((status, body.to_string()))
}
