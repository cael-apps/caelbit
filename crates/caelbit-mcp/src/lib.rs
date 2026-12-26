//! Lets Claude use a running CaelBit.
//!
//! This is a small MCP server (Model Context Protocol: the standard way an app offers its actions
//! to Claude). It lives inside the CaelBit program and works on the same [`AppState`] as the
//! window, so Claude and the user see the same program, scan and table.
//!
//! Safety:
//! * it listens on 127.0.0.1 only, so other computers can't reach it;
//! * every request needs the key from Settings;
//! * requests that come from a web page on another site are refused;
//! * it is off unless the user switches it on (see [`Manager`]).
//!
//! * [`Server`] – the listener: who may connect, and reading and answering HTTP requests
//! * `protocol` – the MCP messages, for clients with and without the `initialize` handshake
//! * `tools` – the actions offered to Claude; each is a thin wrapper around `caelbit_app::api`
//! * [`Manager`] – switching the server on and off from Settings
//! * [`helper`] – the work of `caelbit-claude`, the small program the Claude desktop app starts:
//!   it passes Claude's requests on to the server above

pub mod helper;
mod manager;
mod protocol;
mod tools;

pub use manager::{ConnectionInfo, Manager};

use caelbit_app::AppState;
use std::io::Read;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Request, Response};

/// Protocol versions without a handshake: every request says which version it speaks.
pub const MODERN_VERSIONS: &[&str] = &["2026-07-28"];
/// Older protocol versions, which start with an `initialize` handshake. Newest first.
pub const LEGACY_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];

/// The path of the MCP endpoint.
pub const PATH: &str = "/mcp";
/// Largest request body that is read (requests are small JSON messages).
const MAX_BODY: usize = 1024 * 1024;

/// Where to listen and which key to ask for.
pub struct Config {
    /// Port on 127.0.0.1. 0 picks a free one (used by tests).
    pub port: u16,
    /// The key every request has to send as `Authorization: Bearer <key>`.
    pub token: String,
}

struct Ctx {
    state: Arc<AppState>,
    token: String,
}

/// The tools, run right here on CaelBit's state.
struct Local<'a>(&'a Arc<AppState>);

impl protocol::ToolSet for Local<'_> {
    fn list(&self) -> Vec<serde_json::Value> {
        tools::list()
    }
    fn call(
        &self,
        name: &str,
        args: &serde_json::Value,
    ) -> Option<Result<serde_json::Value, String>> {
        tools::call(self.0, name, args)
    }
}

/// A running server. It stops when [`Server::stop`] is called or when it is dropped.
pub struct Server {
    http: Option<Arc<tiny_http::Server>>,
    port: u16,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Start listening. Fails with a sentence for the user if the port can't be used.
    pub fn start(state: Arc<AppState>, config: Config) -> Result<Server, String> {
        if config.token.is_empty() {
            return Err("The Claude connection needs a key.".into());
        }
        let http = tiny_http::Server::http(("127.0.0.1", config.port)).map_err(|e| {
            format!("CaelBit couldn't listen for Claude on port {}: {e}. Another program may be using that port; choose a different one in Settings.", config.port)
        })?;
        let port = http
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .unwrap_or(config.port);
        let http = Arc::new(http);
        let stopping = Arc::new(AtomicBool::new(false));
        let ctx = Arc::new(Ctx {
            state,
            token: config.token,
        });
        let thread = {
            let http = Arc::clone(&http);
            let stopping = Arc::clone(&stopping);
            std::thread::spawn(move || loop {
                let request = http.recv();
                if stopping.load(Ordering::SeqCst) {
                    break;
                }
                match request {
                    Ok(rq) => {
                        let ctx = Arc::clone(&ctx);
                        // one thread per request: a long scan must not hold up a status check
                        std::thread::spawn(move || answer(rq, &ctx));
                    }
                    Err(_) => break,
                }
            })
        };
        Ok(Server {
            http: Some(http),
            port,
            stopping,
            thread: Some(thread),
        })
    }

    /// The port it listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Stop listening. Returns once the port is closed.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let Some(http) = self.http.take() else { return };
        self.stopping.store(true, Ordering::SeqCst);
        http.unblock();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        drop(http); // the last reference: tiny_http closes the listener
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if TcpStream::connect_timeout(
                &([127, 0, 0, 1], self.port).into(),
                Duration::from_millis(200),
            )
            .is_err()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// A new random key (48 hex characters).
pub fn new_token() -> String {
    let mut bytes = [0u8; 24];
    if getrandom::fill(&mut bytes).is_err() {
        // no system random numbers (shouldn't happen): fall back to hashing the time with
        // std's randomly seeded hasher
        use std::hash::{BuildHasher, Hasher};
        for chunk in bytes.chunks_mut(8) {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0),
            );
            chunk.copy_from_slice(&h.finish().to_le_bytes()[..chunk.len()]);
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------ one HTTP request

pub(crate) struct Reply {
    pub status: u16,
    pub body: Option<String>,
    pub headers: Vec<(&'static str, String)>,
}

impl Reply {
    pub(crate) fn empty(status: u16) -> Reply {
        Reply {
            status,
            body: None,
            headers: Vec::new(),
        }
    }
    pub(crate) fn json(status: u16, value: &serde_json::Value) -> Reply {
        Reply {
            status,
            body: Some(value.to_string()),
            headers: Vec::new(),
        }
    }
    fn text(status: u16, text: &str) -> Reply {
        Reply {
            status,
            body: Some(protocol::error(serde_json::Value::Null, -32600, text).to_string()),
            headers: Vec::new(),
        }
    }
}

fn header<'a>(rq: &'a Request, name: &str) -> Option<&'a str> {
    rq.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

/// "host" or "host:port" naming this computer itself?
fn is_this_pc(host_port: &str) -> bool {
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host_port
            .rsplit_once(':')
            .map(|(h, port)| {
                if port.chars().all(|c| c.is_ascii_digit()) {
                    h
                } else {
                    host_port
                }
            })
            .unwrap_or(host_port)
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1"
    )
}

fn same_key(given: &str, wanted: &str) -> bool {
    // compare every byte, so the time taken doesn't reveal how much of the key matched
    let (a, b) = (given.as_bytes(), wanted.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= (*a.get(i).unwrap_or(&0) ^ *b.get(i).unwrap_or(&0)) as usize;
    }
    diff == 0
}

fn check_and_run(rq: &mut Request, ctx: &Ctx) -> Reply {
    // 1. only requests addressed to this PC, and not from a web page on another site
    //    (this is what stops a web site from reaching CaelBit through the browser)
    if let Some(host) = header(rq, "Host") {
        if !is_this_pc(host) {
            return Reply::text(403, "CaelBit only answers requests addressed to this PC.");
        }
    }
    if let Some(origin) = header(rq, "Origin") {
        let host = origin
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(origin)
            .split('/')
            .next()
            .unwrap_or("");
        if !is_this_pc(host) {
            return Reply::text(
                403,
                "CaelBit doesn't answer requests from web pages on other sites.",
            );
        }
    }
    // 2. the one endpoint
    let path = rq.url().split('?').next().unwrap_or("");
    if path != PATH {
        return Reply::text(404, "CaelBit's MCP endpoint is /mcp.");
    }
    // 3. the key
    let key_ok = header(rq, "Authorization")
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|k| same_key(k.trim(), &ctx.token))
        .unwrap_or(false);
    if !key_ok {
        let mut r = Reply::text(401, "This needs the key shown in CaelBit's Settings, sent as \"Authorization: Bearer <key>\".");
        r.headers
            .push(("WWW-Authenticate", "Bearer realm=\"CaelBit\"".into()));
        return r;
    }
    // 4. POST only: this server keeps no sessions and opens no streams of its own
    if rq.method() != &Method::Post {
        let mut r = Reply::text(405, "Send MCP messages with POST.");
        r.headers.push(("Allow", "POST".into()));
        return r;
    }
    // 5. the message
    if rq.body_length().map(|n| n > MAX_BODY).unwrap_or(false) {
        return Reply::text(413, "That request is too large.");
    }
    let mut body = String::new();
    if rq
        .as_reader()
        .take(MAX_BODY as u64 + 1)
        .read_to_string(&mut body)
        .is_err()
        || body.len() > MAX_BODY
    {
        return Reply::text(400, "The request body couldn't be read as text.");
    }
    let headers = protocol::Headers {
        version: header(rq, "MCP-Protocol-Version").map(str::to_string),
        method: header(rq, "Mcp-Method").map(str::to_string),
        name: header(rq, "Mcp-Name").map(str::to_string),
    };
    protocol::handle(&Local(&ctx.state), Some(&headers), &body)
}

fn answer(mut rq: Request, ctx: &Ctx) {
    let reply = check_and_run(&mut rq, ctx);
    let has_body = reply.body.is_some();
    let mut response = Response::from_data(reply.body.unwrap_or_default().into_bytes())
        .with_status_code(reply.status)
        .with_chunked_threshold(usize::MAX);
    if has_body {
        response.add_header(
            Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                .expect("valid header"),
        );
    }
    for (k, v) in &reply.headers {
        if let Ok(h) = Header::from_bytes(k.as_bytes(), v.as_bytes()) {
            response.add_header(h);
        }
    }
    let _ = rq.respond(response);
}
