//! What happens to the extensions a table comes with when the table is opened. Settings says
//! which: CaelBit asks (unless told otherwise), turns them on, or leaves them off.

use caelbit_app::state::ExtOnOpen;
use caelbit_app::AppState;
use caelbit_core::fake::FakeProcess;
use caelbit_core::process::Proc;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A table file that lists two extensions: one that works, and one that isn't a script at all.
fn table_with_extensions(dir: &Path) -> PathBuf {
    std::fs::write(dir.join("helper.rhai"), "ui_button(\"Heal\", \"heal\");\nfn heal() { log(\"healed\"); }\nfn on_attach() { log(\"found the game\"); }\n").unwrap();
    std::fs::write(dir.join("broken.rhai"), "fn oops( { }").unwrap();
    let path = dir.join("game.toml");
    let text = "format = 1\nname = \"Game\"\n\n[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"1000\"\n\n[[extension]]\nfile = \"helper.rhai\"\n\n[[extension]]\nfile = \"broken.rhai\"\n";
    std::fs::write(&path, text).unwrap();
    path
}

/// A table file without extensions.
fn plain_table(dir: &Path) -> PathBuf {
    let path = dir.join("plain.toml");
    std::fs::write(&path, "format = 1\nname = \"Plain\"\n\n[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"1000\"\n").unwrap();
    path
}

/// The names of the extensions a table came with, as opening it reported them.
fn names(ext: &caelbit_app::api::ExtensionsOnOpen) -> Vec<&str> {
    ext.extensions.iter().map(|e| e.name.as_str()).collect()
}

/// Which of the table's extensions are on, in the table's order.
fn on(st: &AppState) -> Vec<bool> {
    st.ext_state().iter().map(|e| e.enabled).collect()
}

/// Is there a line in the Log from `source` with `part` in it?
fn logged(st: &AppState, source: &str, part: &str) -> bool {
    st.log_since(0)
        .iter()
        .any(|l| l.source == source && l.text.contains(part))
}

/// Start working with a made-up program called "Game.exe".
fn attach_game(st: &AppState) {
    let fp = Arc::new(FakeProcess::new());
    fp.add_module("Game.exe", 0x1_4000_0000, 0x1000);
    let p: Proc = fp;
    st.attach_program(p, "Game.exe");
}

#[test]
fn caelbit_asks_unless_settings_say_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    assert_eq!(st.settings_get().extensions_on_open, ExtOnOpen::Ask);

    let opened = st
        .table_open_path(&table_with_extensions(dir.path()))
        .unwrap();
    // the answer to opening the table says there is something to ask, and names the extensions
    let ext = opened
        .extensions_on_open
        .as_ref()
        .expect("the table comes with extensions");
    assert_eq!(ext.choice, ExtOnOpen::Ask);
    assert_eq!(names(ext), ["helper", "broken"]);
    assert!(ext.ask, "nothing has been chosen for them yet");
    assert!(ext.turned_on.is_empty() && ext.failed.is_empty());
    // nothing is on until the user has answered
    assert_eq!(on(&st), [false, false]);
    assert!(!logged(&st, "helper", "Turned on"));
    // only the answer to opening carries the question: reading the table again doesn't ask again
    assert!(st.table_get().extensions_on_open.is_none());
    // what the window is sent
    let json = serde_json::to_value(&opened).unwrap();
    assert_eq!(json["extensions_on_open"]["choice"], "ask");
    assert_eq!(
        json["extensions_on_open"]["extensions"][0]["name"],
        "helper"
    );
    assert_eq!(
        json["extensions_on_open"]["extensions"][1]["name"],
        "broken"
    );
    assert_eq!(
        serde_json::to_value(st.table_get()).unwrap()["extensions_on_open"],
        serde_json::Value::Null
    );
    assert_eq!(
        serde_json::to_value(st.settings_get()).unwrap()["extensions_on_open"],
        "ask"
    );
}

#[test]
fn answering_yes_turns_on_every_extension_of_the_table() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    st.table_open_path(&table_with_extensions(dir.path()))
        .unwrap();

    let out = st.ext_answer(Some(vec![0, 1]), false);
    assert_eq!(out.turned_on, ["helper"]);
    assert_eq!(out.failed.len(), 1);
    assert_eq!(out.failed[0].name, "broken");
    assert!(!out.failed[0].error.is_empty());
    assert_eq!(on(&st), [true, false]);
    assert!(
        st.ext_state()[1].error.is_some(),
        "the one that didn't load shows why in the Extensions tab"
    );
    // the Log says which were turned on, and which couldn't be
    assert!(logged(&st, "helper", "Turned on"));
    assert!(
        st.log_since(0).iter().any(|l| l.source == "CaelBit"
            && l.level == "info"
            && l.text.contains("Turned on")
            && l.text.contains("helper")),
        "{:?}",
        st.log_since(0)
    );
    assert!(
        st.log_since(0)
            .iter()
            .any(|l| l.source == "CaelBit" && l.level == "error" && l.text.contains("broken")),
        "{:?}",
        st.log_since(0)
    );
    // answering yes once is not "always"
    assert_eq!(st.settings_get().extensions_on_open, ExtOnOpen::Ask);
    // the extension works
    st.ext_invoke(0, 0, None).unwrap();
    assert!(logged(&st, "helper", "healed"));
    // asking again turns on what is still off, and leaves alone what is on
    let again = st.ext_answer(Some(vec![0, 1]), false);
    assert!(again.turned_on.is_empty());
    assert_eq!(again.failed.len(), 1);
    assert_eq!(on(&st), [true, false]);
}

#[test]
fn ticking_always_changes_the_setting_and_the_next_open_does_not_ask() {
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("cfg").join("settings.json");
    let st = AppState::new();
    st.load_settings(settings.clone());
    let table = table_with_extensions(dir.path());
    st.table_open_path(&table).unwrap();
    st.ext_answer(Some(vec![0, 1]), true);
    assert_eq!(st.settings_get().extensions_on_open, ExtOnOpen::On);
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(saved["extensions_on_open"], "on");

    // CaelBit is started again: the setting is still there, and nothing is on, because no table is open
    let st = AppState::new();
    st.load_settings(settings);
    assert_eq!(st.settings_get().extensions_on_open, ExtOnOpen::On);
    assert!(st.ext_state().is_empty());

    // opening the table turns its extensions on, and says which
    let opened = st.table_open_path(&table).unwrap();
    let ext = opened.extensions_on_open.as_ref().unwrap();
    assert_eq!(ext.choice, ExtOnOpen::On);
    assert_eq!(names(ext), ["helper", "broken"]);
    assert_eq!(ext.turned_on, ["helper"]);
    assert_eq!(ext.failed.len(), 1);
    assert_eq!(ext.failed[0].name, "broken");
    assert_eq!(on(&st), [true, false]);
    assert!(logged(&st, "helper", "Turned on"));
    assert!(st
        .log_since(0)
        .iter()
        .any(|l| l.source == "CaelBit" && l.level == "error" && l.text.contains("broken")));
    // opening it once more starts them afresh
    st.table_open_path(&table).unwrap();
    assert_eq!(on(&st), [true, false]);
}

#[test]
fn settings_can_leave_them_off() {
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("settings.json");
    let st = AppState::new();
    st.load_settings(settings.clone());
    st.settings_set_extensions_on_open(ExtOnOpen::Off);
    assert_eq!(st.settings_get().extensions_on_open, ExtOnOpen::Off);

    let opened = st
        .table_open_path(&table_with_extensions(dir.path()))
        .unwrap();
    let ext = opened.extensions_on_open.as_ref().unwrap();
    assert_eq!(ext.choice, ExtOnOpen::Off);
    assert_eq!(names(ext), ["helper", "broken"]);
    assert!(ext.turned_on.is_empty() && ext.failed.is_empty());
    assert_eq!(on(&st), [false, false]);

    // kept across a restart of CaelBit, and saving the other settings leaves it alone
    st.settings_set(false, true, false);
    st.settings_set_speeds(20, 500);
    let again = AppState::new();
    again.load_settings(settings);
    assert_eq!(again.settings_get().extensions_on_open, ExtOnOpen::Off);
    assert!(!again.settings_get().ask_attach_on_open);
}

#[test]
fn a_table_without_extensions_has_nothing_to_ask() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    for choice in [ExtOnOpen::Ask, ExtOnOpen::On, ExtOnOpen::Off] {
        st.settings_set_extensions_on_open(choice);
        assert!(
            st.table_open_path(&plain_table(dir.path()))
                .unwrap()
                .extensions_on_open
                .is_none(),
            "{choice:?}"
        );
        assert!(st.table_new().extensions_on_open.is_none());
        let out = st.ext_answer(Some(vec![0, 1]), false);
        assert!(out.turned_on.is_empty() && out.failed.is_empty());
    }
}

#[test]
fn nothing_is_turned_on_when_caelbit_starts_or_a_game_is_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    let table = table_with_extensions(dir.path());
    // a table that was opened while the setting said "leave them off"...
    st.settings_set_extensions_on_open(ExtOnOpen::Off);
    st.table_open_path(&table).unwrap();
    // ...stays as it is when the setting changes, and when a game is chosen or let go of
    st.settings_set_extensions_on_open(ExtOnOpen::On);
    assert_eq!(on(&st), [false, false]);
    attach_game(&st);
    assert_eq!(on(&st), [false, false]);
    st.detach(None);
    attach_game(&st);
    assert_eq!(on(&st), [false, false]);
    assert!(!logged(&st, "helper", "Turned on"));
    // an extension the user turned off by hand stays off when a game is chosen, too
    st.table_open_path(&table).unwrap();
    assert_eq!(on(&st), [true, false]);
    st.ext_enable(0, false).unwrap();
    st.detach(None);
    attach_game(&st);
    assert_eq!(on(&st), [false, false]);
}

#[test]
fn on_attach_runs_when_the_game_is_chosen_whichever_comes_first() {
    let dir = tempfile::tempdir().unwrap();
    let table = table_with_extensions(dir.path());

    // the table first: the extension is switched on, and finds the game once one is chosen
    let st = AppState::new();
    st.settings_set_extensions_on_open(ExtOnOpen::On);
    st.table_open_path(&table).unwrap();
    assert_eq!(on(&st), [true, false]);
    assert!(!logged(&st, "helper", "found the game"));
    attach_game(&st);
    assert!(logged(&st, "helper", "found the game"));

    // the game first: it finds the game as soon as the table is opened
    let st = AppState::new();
    st.settings_set_extensions_on_open(ExtOnOpen::On);
    attach_game(&st);
    st.table_open_path(&table).unwrap();
    assert!(logged(&st, "helper", "found the game"));

    // and the same after answering yes to the question
    let st = AppState::new();
    attach_game(&st);
    st.table_open_path(&table).unwrap();
    assert!(!logged(&st, "helper", "found the game"));
    st.ext_answer(Some(vec![0, 1]), false);
    assert!(logged(&st, "helper", "found the game"));
}

#[test]
fn the_table_offered_for_a_game_is_opened_the_same_way() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    st.load_settings(dir.path().join("settings.json"));
    attach_game(&st);
    let table = table_with_extensions(dir.path());
    st.table_open_path(&table).unwrap(); // remembered as the game's table
    st.table_new();
    assert!(st.table_suggestion().is_some());

    let offered = st.table_open_latest().unwrap();
    let ext = offered
        .extensions_on_open
        .as_ref()
        .expect("the same question as for Open");
    assert_eq!((ext.choice, ext.extensions.len()), (ExtOnOpen::Ask, 2));
    assert_eq!(on(&st), [false, false]);

    st.settings_set_extensions_on_open(ExtOnOpen::On);
    st.table_new();
    let offered = st.table_open_latest().unwrap();
    assert_eq!(
        offered.extensions_on_open.as_ref().unwrap().turned_on,
        ["helper"]
    );
    assert_eq!(on(&st), [true, false]);
}

#[test]
fn a_setting_changed_by_hand_to_nonsense_is_read_as_ask() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    for odd in [r#""sometimes""#, "5", "null", r#"["on"]"#] {
        std::fs::write(
            &path,
            format!(
                r#"{{"ask_attach_on_open": false, "freeze_ms": 20, "extensions_on_open": {odd}}}"#
            ),
        )
        .unwrap();
        let st = AppState::new();
        st.load_settings(path.clone());
        let s = st.settings_get();
        assert_eq!(s.extensions_on_open, ExtOnOpen::Ask, "{odd}");
        assert_eq!(
            (s.ask_attach_on_open, s.freeze_ms),
            (false, 20),
            "the other settings in the file are kept ({odd})"
        );
    }
    // a settings file from before 0.8.0 has no such line
    std::fs::write(
        &path,
        r#"{"ask_attach_on_open": true, "ask_open_on_attach": true, "tables": {}}"#,
    )
    .unwrap();
    let st = AppState::new();
    st.load_settings(path);
    assert_eq!(st.settings_get().extensions_on_open, ExtOnOpen::Ask);
    // what the window sends when the choice is made in Settings
    for (text, choice) in [
        ("\"ask\"", ExtOnOpen::Ask),
        ("\"on\"", ExtOnOpen::On),
        ("\"off\"", ExtOnOpen::Off),
    ] {
        assert_eq!(serde_json::from_str::<ExtOnOpen>(text).unwrap(), choice);
    }
}
