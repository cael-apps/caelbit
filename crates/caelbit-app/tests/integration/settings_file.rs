//! The settings file is never lost: it is replaced in one step, and one that can't be read is
//! kept, and said so, before a new one is written.

use caelbit_app::state::ClaudeSettings;
use caelbit_app::AppState;
use std::path::Path;

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn warnings(st: &AppState) -> String {
    let lines: Vec<String> = st
        .log_since(0)
        .into_iter()
        .filter(|l| l.level == "warn")
        .map(|l| l.text)
        .collect();
    lines.join("\n")
}

/// What is left of a settings file when the PC goes off while it is being written.
const CUT_OFF: &str =
    "{\n  \"ask_attach_on_open\": false,\n  \"claude\": {\n    \"enabled\": true,\n    \"port\": 50";

#[test]
fn a_damaged_settings_file_is_kept_and_the_log_says_where() {
    for damaged in [CUT_OFF.as_bytes(), b"", b"\xFF\xFE\x00\x01", b"[1, 2]"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, damaged).unwrap();
        let st = AppState::new();
        st.load_settings(path.clone());
        assert!(st.settings_get().ask_attach_on_open, "the usual settings");
        let said = warnings(&st);
        assert!(said.contains("settings.json.damaged"), "{said}");
        // settings are saved again as usual, and the old file is still there
        st.settings_set_speeds(50, 300);
        assert_eq!(
            files(dir.path()),
            ["settings.json", "settings.json.damaged"]
        );
        assert_eq!(
            std::fs::read(dir.path().join("settings.json.damaged")).unwrap(),
            damaged
        );
        let again = AppState::new();
        again.load_settings(path);
        assert_eq!(again.settings_get().freeze_ms, 50);
        assert_eq!(warnings(&again), "");
    }
}

#[test]
fn a_settings_file_that_cannot_be_read_or_moved_is_never_written_over() {
    // a folder stands in for a file that another program keeps CaelBit from reading
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::create_dir(&path).unwrap();
    let st = AppState::new();
    st.load_settings(path);
    let said = warnings(&st);
    assert!(said.contains("won't be saved"), "{said}");
    st.settings_set_speeds(50, 300);
    assert_eq!(files(dir.path()), ["settings.json"]);
    assert_eq!(warnings(&st), said, "said once, not at every change");

    // a damaged file, and where it would be moved is a folder with something in it
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, CUT_OFF).unwrap();
    let taken = dir.path().join("settings.json.damaged");
    std::fs::create_dir(&taken).unwrap();
    std::fs::write(taken.join("inside"), "x").unwrap();
    let st = AppState::new();
    st.load_settings(path.clone());
    let said = warnings(&st);
    assert!(said.contains("won't be saved"), "{said}");
    st.settings_set_speeds(50, 300);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), CUT_OFF);
}

#[test]
fn the_first_start_has_no_settings_file_and_says_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    st.load_settings(dir.path().join("settings.json"));
    assert_eq!(warnings(&st), "");
    assert!(files(dir.path()).is_empty());
}

#[test]
fn a_save_that_fails_leaves_the_old_settings_whole() {
    // (a folder where the new file would be written first: that write fails)
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let st = AppState::new();
    st.load_settings(path.clone());
    st.settings_set_speeds(50, 300);
    let before = std::fs::read(&path).unwrap();
    std::fs::create_dir(dir.path().join("settings.json.tmp")).unwrap();
    st.settings_set_speeds(20, 300);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(warnings(&st).contains("Couldn't save"), "{}", warnings(&st));
}

#[test]
fn settings_saved_from_several_places_at_once_stay_readable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let st = AppState::new();
    st.load_settings(path.clone());
    std::thread::scope(|s| {
        for n in 0..8u16 {
            let st = &st;
            s.spawn(move || {
                for i in 0..20 {
                    st.set_claude_settings(ClaudeSettings {
                        enabled: true,
                        port: 5000 + n * 100 + i,
                        token: "k".repeat(1 + n as usize * 200),
                    });
                }
            });
        }
    });
    assert_eq!(warnings(&st), "");
    assert_eq!(files(dir.path()), ["settings.json"]);
    let again = AppState::new();
    again.load_settings(path);
    assert_eq!(warnings(&again), "");
    assert_eq!(
        again.claude_settings(),
        st.claude_settings(),
        "the file has what was set last"
    );
}
