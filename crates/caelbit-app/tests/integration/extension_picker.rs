//! A picker (`ui_picker`): a list an extension shows to search and choose from. These are the
//! two calls the window makes for it: one for the rows when the list is opened, one for the
//! choice.

use caelbit_app::background::tick_once;
use caelbit_app::AppState;
use caelbit_core::fake::FakeProcess;
use caelbit_core::process::{MemoryAccess, Proc, RegionKind};
use std::path::Path;
use std::sync::Arc;

/// An address-like number that a JavaScript number can't hold: above 2^53, and odd.
const BIG_KEY: u64 = 0x7FF6_1234_5678_9ABD;

/// CaelBit with one extension, "helper", made from `script` and turned on.
fn caelbit_with(dir: &Path, script: &str) -> AppState {
    let st = AppState::new();
    add_helper(&st, dir, script);
    st.ext_enable(0, true).unwrap();
    st
}

fn add_helper(st: &AppState, dir: &Path, script: &str) {
    let path = dir.join("helper.rhai");
    std::fs::write(&path, script).unwrap();
    st.ext_add_path(&path).unwrap();
}

/// Start working with a made-up program that has some memory to write to.
fn attach_game(st: &AppState) -> Arc<FakeProcess> {
    let fp = Arc::new(FakeProcess::new());
    fp.add_module("Game.exe", 0x1_4000_0000, 0x1000);
    fp.add_region(0x2000_0000, 0x1000, true, RegionKind::Private);
    let p: Proc = fp.clone();
    st.attach_program(p, "Game.exe");
    fp
}

/// The Log's lines from the extension at this level with `part` in them.
fn logged(st: &AppState, level: &str, part: &str) -> usize {
    st.log_since(0)
        .iter()
        .filter(|l| l.source == "helper" && l.level == level && l.text.contains(part))
        .count()
}

/// What the window is told about the extension's control with this number.
fn control(st: &AppState, id: usize) -> serde_json::Value {
    serde_json::to_value(&st.ext_state()[0].controls[id]).unwrap()
}

const ITEMS: &str = r#"
    ui_section("Replace an item");
    ui_picker("Replace", "yours", "chose_yours", "yours_text");
    ui_picker("with", "to_get", "chose_to_get");
    ui_button("Replace", "replace");
    fn yours() { [["Potion of Healing", 0x7FF6123456789ABD, "x8"], ["Rope", 12, "x1"]] }
    fn to_get() { ["Scroll of Bless", ["Potion of Remove Curse", "remove-curse", "potion"]] }
    fn chose_yours(key) { this.have = key; if is_attached() { write_u64(0x20000200, key); } }
    fn chose_to_get(key) { this.want = key; log(`will get ${key}`); }
    fn replace() { this.replaced = true; }
    fn yours_text() {
        if this.replaced == true { return "Potion of Remove Curse"; }
        if (this.have ?? 0) == 0 { return ""; }
        if this.have == 12 { "Rope" } else { "Potion of Healing" }
    }
"#;

#[test]
fn the_window_gets_texts_and_notes_and_sends_back_a_position() {
    let dir = tempfile::tempdir().unwrap();
    let st = caelbit_with(dir.path(), ITEMS);
    let fp = attach_game(&st);

    // a picker is one of the extension's controls, with its number, in the section it was added to
    let kinds: Vec<String> = st.ext_state()[0]
        .controls
        .iter()
        .map(|c| {
            serde_json::to_value(c).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(kinds, ["section", "picker", "picker", "button"]);
    assert_eq!(control(&st, 1)["id"], 1);
    assert_eq!(control(&st, 1)["label"], "Replace");
    assert_eq!(control(&st, 1)["text"], "", "nothing is chosen yet");

    // opening the list: what each row shows, a number for this opening, and how many rows there are
    let shown = st.ext_picker_rows(0, 1).unwrap();
    let json = serde_json::to_value(&shown).unwrap();
    assert_eq!(
        json["rows"],
        serde_json::json!([["Potion of Healing", "x8"], ["Rope", "x1"]])
    );
    assert_eq!(json["total"], 2);
    assert!(json["list"].is_u64());
    // the keys stay behind: a 64-bit number would not survive the trip through the window
    assert_eq!(json.as_object().unwrap().len(), 3, "{json}");
    assert!(!json.to_string().contains(&BIG_KEY.to_string()), "{json}");

    // the window answers with the position of the row; the script gets that row's key, whole
    st.ext_picker_pick(0, 1, shown.list, 0).unwrap();
    let mut b = [0u8; 8];
    assert!(fp.read(0x2000_0200, &mut b));
    assert_eq!(u64::from_le_bytes(b), BIG_KEY);
    // the window is told what the picker shows now, without waiting for anything
    assert_eq!(control(&st, 1)["text"], "Potion of Healing");

    // the second picker has no text function: it shows the row that was picked, and its key is a text
    let shown = st.ext_picker_rows(0, 2).unwrap();
    assert_eq!(
        shown.rows,
        [
            ("Scroll of Bless".to_string(), String::new()),
            ("Potion of Remove Curse".to_string(), "potion".to_string())
        ]
    );
    st.ext_picker_pick(0, 2, shown.list, 1).unwrap();
    assert_eq!(logged(&st, "info", "will get remove-curse"), 1);
    assert_eq!(control(&st, 2)["text"], "Potion of Remove Curse");

    // a button of the script changes what the first picker should show: it does, at once
    st.ext_invoke(0, 3, None).unwrap();
    assert_eq!(control(&st, 1)["text"], "Potion of Remove Curse");
}

#[test]
fn a_choice_that_cant_be_trusted_picks_nothing_and_the_log_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let st = caelbit_with(dir.path(), ITEMS);

    // the list was opened again between showing it and choosing from it
    let old = st.ext_picker_rows(0, 2).unwrap();
    let new = st.ext_picker_rows(0, 2).unwrap();
    let err = st.ext_picker_pick(0, 2, old.list, 0).unwrap_err();
    assert!(
        err.contains("Nothing was picked")
            && err.contains("\"with\"")
            && err.contains("opened again"),
        "{err}"
    );
    assert_eq!(logged(&st, "error", "opened again"), 1);
    assert_eq!(
        logged(&st, "info", "will get"),
        0,
        "the script was not called"
    );
    assert_eq!(control(&st, 2)["text"], "");

    // a position that isn't in the list
    let err = st.ext_picker_pick(0, 2, new.list, 2).unwrap_err();
    assert!(
        err.contains("Nothing was picked") && err.contains("no row 3"),
        "{err}"
    );
    assert_eq!(logged(&st, "error", "no row 3"), 1);
    assert_eq!(logged(&st, "info", "will get"), 0);

    // the extension was read again (Reload) while its list was open
    st.ext_enable(0, false).unwrap();
    let err = st.ext_picker_pick(0, 2, new.list, 0).unwrap_err();
    assert!(err.contains("Turn the extension on first"), "{err}");
    st.ext_enable(0, true).unwrap();
    let err = st.ext_picker_pick(0, 2, new.list, 0).unwrap_err();
    assert!(err.contains("Nothing was picked"), "{err}");
    assert_eq!(logged(&st, "info", "will get"), 0);

    // a control that isn't a picker, a control that isn't there, an extension that isn't there
    assert!(st
        .ext_picker_rows(0, 3)
        .unwrap_err()
        .contains("isn't a list to pick from"));
    assert!(st
        .ext_picker_rows(0, 99)
        .unwrap_err()
        .contains("isn't a list to pick from"));
    assert!(st
        .ext_picker_rows(7, 1)
        .unwrap_err()
        .contains("No such extension"));
    assert!(st
        .ext_picker_pick(7, 1, 1, 0)
        .unwrap_err()
        .contains("No such extension"));
}

#[test]
fn a_list_with_too_many_rows_shows_the_first_ones_and_the_log_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
        ui_picker("Item to get", "rows", "chose");
        fn rows() { let out = []; out.pad(20003, 0); out.map(|v, i| [`Item ${i}`, i]) }
        fn chose(key) { log(`chose ${key}`); }
    "#;
    let st = caelbit_with(dir.path(), script);
    let shown = st.ext_picker_rows(0, 0).unwrap();
    assert_eq!(shown.rows.len(), 20_000);
    assert_eq!(shown.total, 20_003);
    // one plain line that names the picker and both numbers
    let lines: Vec<String> = st
        .log_since(0)
        .into_iter()
        .filter(|l| l.source == "helper" && l.level == "error")
        .map(|l| l.text)
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("\"Item to get\"")
            && lines[0].contains("20003")
            && lines[0].contains("20000"),
        "{lines:?}"
    );
    // what is shown can be picked
    st.ext_picker_pick(0, 0, shown.list, 19_999).unwrap();
    assert_eq!(logged(&st, "info", "chose 19999"), 1);
}

#[test]
fn errors_in_the_scripts_functions_go_to_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
        ui_picker("Replace", "rows", "chose", "shown");
        ui_picker("with", "odd_rows", "chose");
        fn rows() { if this.bad == true { throw "the game is loading"; } [["Rope", 1], ["Sword", 2], ["Lamp", 3]] }
        fn odd_rows() { ["Rope", 5] }
        fn chose(key) { if key == 2 { throw "can't hold a sword"; } if key == 3 { this.bad = true; } }
        fn shown() { if this.bad == true { throw "no name yet"; } "" }
    "#;
    let st = caelbit_with(dir.path(), script);

    // the function that takes the choice
    let shown = st.ext_picker_rows(0, 0).unwrap();
    let err = st.ext_picker_pick(0, 0, shown.list, 1).unwrap_err();
    assert!(err.contains("can't hold a sword"), "{err}");
    assert_eq!(logged(&st, "error", "can't hold a sword"), 1);

    // a row of the wrong shape: the line names the picker and the row
    let err = st.ext_picker_rows(0, 1).unwrap_err();
    assert!(
        err.contains("\"with\"") && err.contains("row 2 is a whole number"),
        "{err}"
    );
    assert_eq!(logged(&st, "error", "row 2 is a whole number"), 1);

    // the function that says what the picker shows: one line, however often it is asked
    let shown = st.ext_picker_rows(0, 0).unwrap();
    st.ext_picker_pick(0, 0, shown.list, 2).unwrap();
    attach_game(&st);
    for n in 1..=20 {
        tick_once(&st, n);
    }
    assert_eq!(logged(&st, "error", "no name yet"), 1);
    assert_eq!(control(&st, 0)["text"], "");

    // the function that gives the rows
    let err = st.ext_picker_rows(0, 0).unwrap_err();
    assert!(
        err.contains("\"Replace\"") && err.contains("the game is loading"),
        "{err}"
    );
    assert_eq!(logged(&st, "error", "the game is loading"), 1);
    // ...and the extension is still on: a list that can't be shown is not a reason to turn it off
    assert!(st.ext_state()[0].enabled);
}

#[test]
fn what_a_picker_shows_is_asked_when_the_extension_is_turned_on_and_as_often_as_a_label() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
        ui_picker("Hold health at", "rows", "chose", "shown");
        ui_label("Health", "health");
        fn rows() { [["Half", 50], ["Full", 100]] }
        fn chose(key) { this.hold = key; }
        fn shown() { `${this.hold ?? 100}` }
        fn health() { read_u32(0x20000100) }
        fn on_attach() { this.hold = 250; }
    "#;
    let st = AppState::new();
    add_helper(&st, dir.path(), script);
    assert!(st
        .ext_picker_rows(0, 0)
        .unwrap_err()
        .contains("Turn the extension on first"));
    // no program is chosen: the picker already shows what the script says, not "nothing chosen"
    st.ext_enable(0, true).unwrap();
    assert_eq!(control(&st, 0)["text"], "100");
    // a choice shows at once, with no program chosen either
    let shown = st.ext_picker_rows(0, 0).unwrap();
    st.ext_picker_pick(0, 0, shown.list, 0).unwrap();
    assert_eq!(control(&st, 0)["text"], "50");

    // with a program chosen it is asked whenever the labels are
    let fp = attach_game(&st);
    fp.write_u32(0x2000_0100, 77);
    for n in 1..=5 {
        tick_once(&st, n);
    }
    assert_eq!(control(&st, 1)["text"], "77");
    assert_eq!(
        control(&st, 0)["text"],
        "250",
        "on_attach changed it, and nothing was picked since"
    );

    // turned on while a program is chosen: on_attach has run before the picker is asked
    st.ext_enable(0, false).unwrap();
    st.ext_enable(0, true).unwrap();
    assert_eq!(control(&st, 0)["text"], "250");
}
