//! Settings for the Claude connection, and the counter the window uses to notice changes that
//! were made from outside the window (by Claude).

use caelbit_app::state::ClaudeSettings;
use caelbit_app::AppState;

#[test]
fn the_claude_connection_is_off_by_default() {
    let st = AppState::new();
    let c = st.claude_settings();
    assert!(!c.enabled);
    assert_eq!(c.port, 47821);
    assert!(c.token.is_empty());
}

#[test]
fn claude_connection_settings_are_saved_and_loaded_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let st = AppState::new();
    st.load_settings(path.clone());
    let wanted = ClaudeSettings {
        enabled: true,
        port: 5000,
        token: "abc123".into(),
    };
    st.set_claude_settings(wanted.clone());

    let again = AppState::new();
    again.load_settings(path);
    assert_eq!(again.claude_settings(), wanted);
}

#[test]
fn a_settings_file_from_before_the_claude_connection_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{"ask_attach_on_open": false, "ask_open_on_attach": true, "tables": {}}"#,
    )
    .unwrap();
    let st = AppState::new();
    st.load_settings(path);
    assert!(
        !st.settings_get().ask_attach_on_open,
        "the old settings are kept"
    );
    assert!(!st.claude_settings().enabled);
    assert_eq!(st.claude_settings().port, 47821);
}

#[test]
fn saving_the_other_settings_keeps_the_claude_connection_settings() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    st.load_settings(dir.path().join("settings.json"));
    let wanted = ClaudeSettings {
        enabled: true,
        port: 5001,
        token: "k".into(),
    };
    st.set_claude_settings(wanted.clone());
    st.settings_set(false, false, false);
    assert_eq!(st.claude_settings(), wanted);
}

#[test]
fn changes_made_outside_the_window_are_counted_in_the_status() {
    let st = AppState::new();
    let before = st.status().external_rev;
    st.bump_external();
    assert_eq!(st.status().external_rev, before + 1);
}
