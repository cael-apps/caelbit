//! What belongs to CaelBit's window itself: the colour it has before its page is drawn, and
//! whether it stays on top of the others.

use caelbit_app::AppState;

fn read(file: &str) -> String {
    std::fs::read_to_string(
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../app")).join(file),
    )
    .unwrap()
}

fn theme_bg(css: &str, theme: &str) -> String {
    let needle = format!(r#"html[data-theme="{theme}"]"#);
    let block = css
        .split(&needle)
        .nth(1)
        .unwrap_or_else(|| panic!("missing {needle} block"))
        .split('}')
        .next()
        .unwrap();
    block
        .split("--bg:")
        .nth(1)
        .unwrap_or_else(|| panic!("missing --bg in {needle}"))
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string()
}

/// Until the page is drawn, the window shows the colour it is given when it is made. In Wave 1+
/// the `"main"` window is built dynamically in `app/src/main.rs` (`tauri.conf.json` keeps
/// `"windows": []`) with its startup fill matching `--bg` from the active theme stylesheet.
#[test]
fn the_window_starts_in_the_colour_of_its_page() {
    let conf: serde_json::Value = serde_json::from_str(&read("tauri.conf.json")).unwrap();
    assert_eq!(
        conf["app"]["windows"].as_array().map(Vec::len),
        Some(0),
        "app/tauri.conf.json should keep windows empty for dynamic startup creation"
    );

    for theme_file in ["ui/themes/default.css", "ui/themes/high-contrast.css"] {
        let css = read(theme_file);
        assert_eq!(
            theme_bg(&css, "light"),
            "#ffffff",
            "light --bg in {theme_file} must match startup white fill"
        );
        assert_eq!(
            theme_bg(&css, "dark"),
            "#000000",
            "dark --bg in {theme_file} must match startup black fill"
        );
    }
}

#[test]
fn staying_on_top_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let start = || {
        let st = AppState::new();
        st.load_settings(path.clone());
        st
    };
    let st = start();
    assert!(!st.settings_get().on_top, "not unless it is asked for");
    st.settings_set_on_top(true);
    assert!(st.settings_get().on_top);
    assert!(start().settings_get().on_top);
    start().settings_set_on_top(false);
    assert!(!start().settings_get().on_top);
    // something else in its place is no reason to lose the rest of the file
    std::fs::write(&path, r#"{"freeze_ms": 20, "on_top": "sometimes"}"#).unwrap();
    let s = start().settings_get();
    assert_eq!((s.on_top, s.freeze_ms), (false, 20));
}
