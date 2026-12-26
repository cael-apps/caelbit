//! Which columns the table of entries shows, in which order, and how wide the user dragged them.
//! All of it belongs to the person, not to a table, so it is kept in the settings file.

use caelbit_app::AppState;
use std::collections::BTreeMap;

/// The columns shown and the widths set, as the window is told them.
fn columns(st: &AppState) -> (Vec<String>, Vec<(String, u32)>) {
    let c = st.settings_get().columns;
    (c.shown, c.widths.into_iter().collect())
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// The columns that are shown unless the user chose others.
const USUAL: [&str; 5] = ["freeze", "name", "type", "value", "notes"];
/// Every column, in the usual order.
const ALL: [&str; 7] = [
    "freeze", "name", "type", "value", "address", "hotkeys", "notes",
];

/// The order of all the columns, as the window is told it.
fn order(st: &AppState) -> Vec<String> {
    st.settings_get().columns.order
}

fn widths(list: &[(&str, f64)]) -> BTreeMap<String, f64> {
    list.iter().map(|(k, w)| (k.to_string(), *w)).collect()
}

fn set(list: &[(&str, u32)]) -> Vec<(String, u32)> {
    list.iter().map(|(k, w)| (k.to_string(), *w)).collect()
}

/// The quoted words in the first `[...]` after `marker` in a JavaScript file's text.
fn js_list(text: &str, marker: &str) -> Vec<String> {
    let from = text
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker:?} in the file"))
        + marker.len();
    let list = &text[from..];
    let list = &list[list.find('[').unwrap() + 1..];
    let list = &list[..list.find(']').unwrap()];
    list.split('\'')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// The column names are written in three places: here (what the settings file may hold), in the
/// window (what it shows and sends) and in the fake back end the interface test runs against. A
/// column that one of them doesn't know would be dropped without a word when the choice is saved.
#[test]
fn the_window_and_the_back_end_know_the_same_columns() {
    use caelbit_app::state::{TABLE_COLUMNS, USUAL_COLUMNS};
    let read = |file: &str| {
        std::fs::read_to_string(
            std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../app")).join(file),
        )
        .unwrap()
    };
    let window = read("ui/app.js");
    // the window's list, `const COLS = [ { key: 'freeze', ... }, ... ];`: the word after each "key:"
    let cols = &window[window
        .find("const COLS = [")
        .expect("the window's list of columns")..];
    let cols = &cols[..cols.find("];").unwrap()];
    let keys: Vec<&str> = cols
        .split("key: '")
        .skip(1)
        .map(|rest| &rest[..rest.find('\'').unwrap()])
        .collect();
    assert_eq!(
        keys, TABLE_COLUMNS,
        "COLS in app/ui/app.js and TABLE_COLUMNS in state.rs"
    );
    assert_eq!(
        js_list(&window, "const USUAL_COLS ="),
        USUAL_COLUMNS,
        "USUAL_COLS in app/ui/app.js and USUAL_COLUMNS in state.rs"
    );
    let fake = read("ui-test/mock.js");
    assert_eq!(
        js_list(&fake, "const COLUMNS ="),
        TABLE_COLUMNS,
        "COLUMNS in app/ui-test/mock.js"
    );
    assert_eq!(
        js_list(&fake, "const USUAL_COLUMNS ="),
        USUAL_COLUMNS,
        "USUAL_COLUMNS in app/ui-test/mock.js"
    );
}

#[test]
fn the_table_starts_with_freeze_name_type_value_and_notes() {
    let st = AppState::new();
    assert_eq!(columns(&st), (names(&USUAL), vec![]));
    assert_eq!(order(&st), names(&ALL));
    // what the window is sent
    let json = serde_json::to_value(st.settings_get()).unwrap();
    assert_eq!(
        json["columns"],
        serde_json::json!({ "shown": USUAL, "order": ALL, "widths": {} })
    );
}

#[test]
fn chosen_columns_and_widths_are_kept_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let st = AppState::new();
    st.load_settings(path.clone());
    let moved = names(&[
        "notes", "name", "address", "type", "value", "hotkeys", "freeze",
    ]);
    st.settings_set_columns(
        names(&["name", "value", "address", "notes"]),
        moved.clone(),
        widths(&[("name", 240.0), ("address", 310.4)]),
    );
    let want = (
        names(&["notes", "name", "address", "value"]),
        set(&[("address", 310), ("name", 240)]),
    );
    assert_eq!(columns(&st), want);
    assert_eq!(order(&st), moved);

    // saving the other settings leaves them alone
    st.settings_set(false, true, false);
    st.settings_set_speeds(20, 500);
    assert_eq!(columns(&st), want);

    // CaelBit is started again
    let again = AppState::new();
    again.load_settings(path.clone());
    assert_eq!(columns(&again), want);
    assert_eq!(order(&again), moved);
    assert_eq!(
        again.settings_get().freeze_ms,
        20,
        "and the other settings are still there"
    );

    // the columns that were usual before 0.13.0 are a choice like any other now
    again.settings_set_columns(
        names(&["freeze", "name", "value", "notes"]),
        names(&ALL),
        BTreeMap::new(),
    );
    let third = AppState::new();
    third.load_settings(path);
    assert_eq!(
        columns(&third),
        (names(&["freeze", "name", "value", "notes"]), vec![])
    );
}

/// Until 0.12.1 the columns had one order, and the settings file said nothing about it.
#[test]
fn columns_chosen_in_an_older_caelbit_get_the_new_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let load = |text: &str| {
        std::fs::write(&path, format!(r#"{{"columns": {text}}}"#)).unwrap();
        let st = AppState::new();
        st.load_settings(path.clone());
        (columns(&st), order(&st))
    };
    let (chosen, all) =
        load(r#"{"shown": ["freeze", "name", "value", "type", "notes"], "widths": {"name": 223}}"#);
    assert_eq!(chosen, (names(&USUAL), set(&[("name", 223)])));
    assert_eq!(all, names(&ALL));
    // the four that were usual then: they were hardly chosen, so Type is shown as for everyone
    let (chosen, _) =
        load(r#"{"shown": ["freeze", "name", "value", "notes"], "widths": {"value": 149}}"#);
    assert_eq!(chosen, (names(&USUAL), set(&[("value", 149)])));
    // any other choice is kept
    let (chosen, _) = load(r#"{"shown": ["name", "value", "notes"], "widths": {}}"#);
    assert_eq!(chosen.0, names(&["name", "value", "notes"]));
}

#[test]
fn a_choice_of_columns_is_tidied() {
    let st = AppState::new();
    // unknown names are dropped, a name given twice counts once, and the columns shown are in the
    // order all the columns have
    st.settings_set_columns(
        names(&[
            "notes", "hotkeys", "bogus", "value", "notes", "name", "type",
        ]),
        names(&ALL),
        BTreeMap::new(),
    );
    assert_eq!(
        columns(&st).0,
        names(&["name", "type", "value", "hotkeys", "notes"])
    );
    // the order has every column once; one it doesn't name goes behind its usual neighbour
    st.settings_set_columns(
        names(&USUAL),
        names(&["notes", "bogus", "value", "notes", "name"]),
        BTreeMap::new(),
    );
    assert_eq!(
        order(&st),
        names(&["freeze", "notes", "value", "address", "hotkeys", "name", "type"])
    );
    assert_eq!(
        columns(&st).0,
        names(&["freeze", "notes", "value", "name", "type"])
    );
    // Name can't be switched off: the group headings are in it
    st.settings_set_columns(names(&["value"]), names(&ALL), BTreeMap::new());
    assert_eq!(columns(&st).0, names(&["name", "value"]));
    st.settings_set_columns(vec![], vec![], BTreeMap::new());
    assert_eq!(columns(&st).0, names(&["name"]));
    // every column can be shown
    st.settings_set_columns(names(&ALL), names(&ALL), BTreeMap::new());
    assert_eq!(columns(&st).0, names(&ALL));

    // widths: only for columns that exist and can be dragged (Freeze keeps its width), rounded
    // to whole pixels, and brought between 40 and 2000
    st.settings_set_columns(
        names(&USUAL),
        names(&ALL),
        widths(&[
            ("name", 5.0),
            ("value", 99999.0),
            ("type", 120.6),
            ("bogus", 100.0),
            ("freeze", 300.0),
            ("address", -3.0),
            ("hotkeys", f64::NAN),
            ("notes", 400.0),
        ]),
    );
    // (a width is kept for a column that isn't shown just now: it is there when the column comes back)
    assert_eq!(
        columns(&st).1,
        set(&[
            ("address", 40),
            ("name", 40),
            ("notes", 400),
            ("type", 121),
            ("value", 2000)
        ])
    );
}

#[test]
fn a_settings_file_changed_by_hand_is_read_as_far_as_it_makes_sense() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    // what CaelBit makes of a settings file with `text` under "columns"
    let load = |text: &str| {
        std::fs::write(
            &path,
            format!(r#"{{"ask_attach_on_open": false, "freeze_ms": 20, "columns": {text}}}"#),
        )
        .unwrap();
        let st = AppState::new();
        st.load_settings(path.clone());
        let s = st.settings_get();
        assert_eq!(
            (s.ask_attach_on_open, s.freeze_ms),
            (false, 20),
            "the other settings in the file are kept ({text})"
        );
        columns(&st)
    };
    let usual = names(&USUAL);

    // unknown column names and things that aren't names are ignored; silly widths are ignored or
    // brought into range
    let got = load(
        r#"{"shown": ["value", "bogus", 7, "value", null, "address"], "widths": {"name": 5, "value": 99999, "type": "wide", "bogus": 100, "address": 250.6, "hotkeys": -3, "notes": null, "freeze": 80}}"#,
    );
    assert_eq!(got.0, names(&["name", "value", "address"]));
    assert_eq!(
        got.1,
        set(&[
            ("address", 251),
            ("hotkeys", 40),
            ("name", 40),
            ("value", 2000)
        ])
    );

    // no list of columns, or something that isn't one: the usual columns
    assert_eq!(
        load(r#"{"widths": {"value": 300}}"#),
        (usual.clone(), set(&[("value", 300)]))
    );
    assert_eq!(
        load(r#"{"shown": "all", "widths": [1, 2]}"#),
        (usual.clone(), vec![])
    );
    assert_eq!(load(r#""everything""#), (usual.clone(), vec![]));
    assert_eq!(load("null"), (usual.clone(), vec![]));
    assert_eq!(load("17"), (usual.clone(), vec![]));
    // an order that isn't one is the usual order, and things that aren't names are passed over
    assert_eq!(
        load(r#"{"shown": ["value", "name"], "order": 5}"#).0,
        names(&["name", "value"])
    );
    assert_eq!(
        load(r#"{"shown": ["name", "value"], "order": ["value", 3, null, "name"]}"#).0,
        names(&["value", "name"])
    );
    // an empty list is a choice: only Name is left, because Name is always shown
    assert_eq!(load(r#"{"shown": []}"#), (names(&["name"]), vec![]));

    // a settings file from before 0.8.0 has nothing about columns
    std::fs::write(
        &path,
        r#"{"ask_attach_on_open": true, "ask_open_on_attach": true, "tables": {}}"#,
    )
    .unwrap();
    let st = AppState::new();
    st.load_settings(path.clone());
    assert_eq!(columns(&st), (usual, vec![]));
}
