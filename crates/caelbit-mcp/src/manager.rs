//! Switching the Claude connection on and off, as the Settings window asks for it.

use crate::{new_token, Config, Server, PATH};
use caelbit_app::AppState;
use serde::Serialize;
use std::sync::{Arc, Mutex};

/// What Settings shows about the connection.
#[derive(Debug, Clone, Serialize)]
pub struct ConnectionInfo {
    /// Switched on in Settings?
    pub enabled: bool,
    /// Actually listening right now?
    pub running: bool,
    pub port: u16,
    /// The key a client has to send. Empty until the connection is first switched on.
    pub token: String,
    /// The address to give to Claude.
    pub address: String,
    /// A ready-made command that adds this connection to Claude Code.
    pub command: String,
    /// Why it isn't running although it is switched on.
    pub error: Option<String>,
}

struct Running {
    server: Server,
    token: String,
}

/// Owns the server (when there is one) and keeps it in step with the settings.
pub struct Manager {
    running: Mutex<Option<Running>>,
    error: Mutex<Option<String>>,
}

impl Default for Manager {
    fn default() -> Self {
        Manager::new()
    }
}

impl Manager {
    pub fn new() -> Manager {
        Manager {
            running: Mutex::new(None),
            error: Mutex::new(None),
        }
    }

    /// Start, stop or restart the server so it matches the settings. Call once when CaelBit
    /// starts, and after every change to the settings.
    pub fn apply(&self, state: &Arc<AppState>) -> ConnectionInfo {
        let mut cfg = state.claude_settings();
        {
            let mut running = self.running.lock().unwrap();
            if !cfg.enabled {
                if let Some(r) = running.take() {
                    r.server.stop();
                    state.log("info", "The Claude connection is off");
                }
                *self.error.lock().unwrap() = None;
            } else {
                if cfg.token.is_empty() {
                    cfg.token = new_token();
                    state.set_claude_settings(cfg.clone());
                }
                let up_to_date = running
                    .as_ref()
                    .map(|r| r.server.port() == cfg.port && r.token == cfg.token)
                    .unwrap_or(false);
                if !up_to_date {
                    if let Some(r) = running.take() {
                        r.server.stop();
                    }
                    match Server::start(
                        Arc::clone(state),
                        Config {
                            port: cfg.port,
                            token: cfg.token.clone(),
                        },
                    ) {
                        Ok(server) => {
                            state.log(
                                "info",
                                &format!(
                                    "The Claude connection is on (this PC only, port {})",
                                    server.port()
                                ),
                            );
                            *running = Some(Running {
                                server,
                                token: cfg.token.clone(),
                            });
                            *self.error.lock().unwrap() = None;
                        }
                        Err(e) => {
                            state.log("warn", &e);
                            *self.error.lock().unwrap() = Some(e);
                        }
                    }
                }
            }
        }
        self.info(state)
    }

    /// Switch the connection on or off (and optionally move it to another port).
    pub fn set_enabled(
        &self,
        state: &Arc<AppState>,
        enabled: bool,
        port: Option<u16>,
    ) -> ConnectionInfo {
        let mut cfg = state.claude_settings();
        cfg.enabled = enabled;
        if let Some(p) = port {
            cfg.port = p;
        }
        state.set_claude_settings(cfg);
        self.apply(state)
    }

    /// Replace the key. Clients that still use the old one are refused from now on.
    pub fn new_key(&self, state: &Arc<AppState>) -> ConnectionInfo {
        let mut cfg = state.claude_settings();
        cfg.token = new_token();
        state.set_claude_settings(cfg);
        self.apply(state)
    }

    /// The current state, for Settings.
    pub fn info(&self, state: &AppState) -> ConnectionInfo {
        let cfg = state.claude_settings();
        let live_port = self
            .running
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.server.port());
        let error = self.error.lock().unwrap().clone();
        let port = live_port.unwrap_or(cfg.port);
        let address = format!("http://127.0.0.1:{port}{PATH}");
        let command = if cfg.token.is_empty() {
            String::new()
        } else {
            format!("claude mcp add --scope user --transport http caelbit {address} --header \"Authorization: Bearer {}\"", cfg.token)
        };
        ConnectionInfo {
            enabled: cfg.enabled,
            running: live_port.is_some(),
            port,
            token: cfg.token,
            address,
            command,
            error,
        }
    }
}
