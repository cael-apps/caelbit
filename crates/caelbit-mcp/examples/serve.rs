//! Runs the Claude connection without the window, so it can be tried with any MCP client.
//!
//!     cargo run -p caelbit-mcp --example serve -- <port> <key>
//!
//! The interop test in `crates/caelbit-mcp/interop` uses this.

use caelbit_app::{background, AppState};
use caelbit_mcp::{Config, Server};
use std::sync::Arc;

fn main() {
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(47821);
    let token = args.next().unwrap_or_else(caelbit_mcp::new_token);
    let state = Arc::new(AppState::new());
    {
        let s = state.clone();
        std::thread::spawn(move || background::run_ticker(s)); // freezing works as in the app
    }
    let server = Server::start(
        state,
        Config {
            port,
            token: token.clone(),
        },
    )
    .unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    println!("http://127.0.0.1:{}/mcp {token}", server.port());
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}
