//! Switching the Claude connection on and off from Settings.

use crate::common::*;
use caelbit_app::state::ClaudeSettings;
use caelbit_app::AppState;
use caelbit_mcp::Manager;
use serde_json::json;
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

fn call_with_key(port: u16, key: &str) -> u16 {
    let h = host(port);
    let auth = format!("Bearer {key}");
    http(
        port,
        "POST",
        "/mcp",
        &[
            ("Host", &h),
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            ("MCP-Protocol-Version", "2025-06-18"),
        ],
        Some(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string()),
    )
    .status
}

#[test]
fn nothing_listens_until_it_is_switched_on() {
    let _one = one_at_a_time();
    let st = Arc::new(AppState::new());
    let port = free_port();
    st.set_claude_settings(ClaudeSettings {
        enabled: false,
        port,
        token: String::new(),
    });
    let m = Manager::new();
    let info = m.apply(&st);
    assert!(!info.enabled);
    assert!(!info.running);
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
}

#[test]
fn switching_it_on_starts_listening_and_makes_a_key() {
    let _one = one_at_a_time();
    let st = Arc::new(AppState::new());
    let port = free_port();
    let m = Manager::new();
    let info = m.set_enabled(&st, true, Some(port));
    assert!(info.running, "{:?}", info.error);
    assert_eq!(info.port, port);
    assert!(
        info.token.len() >= 32,
        "a long random key: {:?}",
        info.token
    );
    assert_eq!(info.address, format!("http://127.0.0.1:{port}/mcp"));
    assert!(
        info.command.contains(&info.address) && info.command.contains(&info.token),
        "{}",
        info.command
    );
    assert_eq!(
        st.claude_settings().token,
        info.token,
        "the key is remembered"
    );
    assert_eq!(call_with_key(port, &info.token), 200);
}

#[test]
fn switching_it_off_stops_listening_and_keeps_the_key() {
    let _one = one_at_a_time();
    let st = Arc::new(AppState::new());
    let port = free_port();
    let m = Manager::new();
    let on = m.set_enabled(&st, true, Some(port));
    let off = m.set_enabled(&st, false, None);
    assert!(!off.running);
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    assert_eq!(
        off.token, on.token,
        "switching it back on later needs no new setup in Claude"
    );
}

#[test]
fn a_new_key_shuts_out_the_old_one() {
    let _one = one_at_a_time();
    let st = Arc::new(AppState::new());
    let port = free_port();
    let m = Manager::new();
    let before = m.set_enabled(&st, true, Some(port));
    let after = m.new_key(&st);
    assert_ne!(after.token, before.token);
    assert!(after.running);
    assert_eq!(call_with_key(port, &before.token), 401);
    assert_eq!(call_with_key(port, &after.token), 200);
}

#[test]
fn a_port_that_is_taken_is_reported_and_caelbit_carries_on() {
    let _one = one_at_a_time();
    let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let st = Arc::new(AppState::new());
    let m = Manager::new();
    let info = m.set_enabled(&st, true, Some(port));
    assert!(info.enabled);
    assert!(!info.running);
    let msg = info.error.expect("says what went wrong");
    assert!(msg.contains(&port.to_string()), "{msg}");
    assert!(
        st.log_since(0).iter().any(|l| l.level == "warn"),
        "also in the Log"
    );
}

#[test]
fn it_starts_again_with_caelbit_when_it_was_left_on() {
    let _one = one_at_a_time();
    let st = Arc::new(AppState::new());
    let port = free_port();
    st.set_claude_settings(ClaudeSettings {
        enabled: true,
        port,
        token: "kept-from-last-time-0123456789abcdef".into(),
    });
    let m = Manager::new();
    let info = m.apply(&st);
    assert!(info.running);
    assert_eq!(
        call_with_key(port, "kept-from-last-time-0123456789abcdef"),
        200
    );
}
