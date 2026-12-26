//! A table's version: the author's count of how often the table has been handed out changed.
//! CaelBit shows it and never changes it.

use crate::common::*;
use caelbit_app::AppState;

#[test]
fn the_version_is_shown_set_and_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("game.toml");
    std::fs::write(&path, table_text(Some(3), &[])).unwrap();
    let st = AppState::new();

    // before any table is opened there is none
    assert_eq!(st.status().table_version, None);
    assert_eq!(st.table_get().version, None);

    let opened = st.table_open_path(&path).unwrap();
    assert_eq!(opened.version, Some(3));
    assert_eq!(st.table_get().version, Some(3));
    assert_eq!(st.status().table_version, Some(3));
    assert_eq!(
        serde_json::to_value(st.status()).unwrap()["table_version"],
        3
    );
    assert_eq!(serde_json::to_value(st.table_get()).unwrap()["version"], 3);
    // the Log line for the open says which version it is
    assert!(
        logged(
            &st,
            "CaelBit",
            &format!("Opened {}, version 3 (1 entries)", path.display())
        ),
        "{:?}",
        st.log_since(0)
    );

    // the author sets it in Table details; that is a change like any other
    assert!(!st.status().table_dirty);
    st.table_set_info("Game".into(), Some("Game.exe".into()), None, Some(4));
    assert_eq!(
        (st.status().table_version, st.status().table_dirty),
        (Some(4), true)
    );
    st.table_save_path(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("name = \"Game\"\nversion = 4\n"), "{text}");

    // CaelBit never counts by itself: saving again and again leaves it
    st.table_set_info(
        "Game".into(),
        Some("Game.exe".into()),
        Some("notes".into()),
        Some(4),
    );
    st.table_save_path(&path).unwrap();
    st.table_save_path(&path).unwrap();
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("version = 4\n"));

    // taking it away again: no version, and no such line in the file (0 means none, too)
    for none in [None, Some(0)] {
        st.table_set_info("Game".into(), Some("Game.exe".into()), None, Some(7));
        st.table_set_info("Game".into(), Some("Game.exe".into()), None, none);
        assert_eq!(st.status().table_version, None);
        st.table_save_path(&path).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("version"));
    }
    // a new table has none
    st.table_set_info("Game".into(), None, None, Some(9));
    assert_eq!(st.table_new().version, None);
}

#[test]
fn a_table_without_a_version_behaves_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plain.toml");
    std::fs::write(&path, table_text(None, &[])).unwrap();
    let st = AppState::new();
    let opened = st.table_open_path(&path).unwrap();
    assert_eq!(opened.version, None);
    assert_eq!(st.status().table_version, None);
    assert_eq!(
        serde_json::to_value(st.status()).unwrap()["table_version"],
        serde_json::Value::Null
    );
    // the Log line is the one 0.10.1 wrote
    assert!(
        logged(
            &st,
            "CaelBit",
            &format!("Opened {} (1 entries)", path.display())
        ),
        "{:?}",
        st.log_since(0)
    );
    // a file's name never gives a table a version
    let named = dir.path().join("plain-v7.toml");
    std::fs::write(&named, table_text(None, &[])).unwrap();
    assert_eq!(st.table_open_path(&named).unwrap().version, None);
    st.table_save_path(&named).unwrap();
    assert!(!std::fs::read_to_string(&named).unwrap().contains("version"));
}
