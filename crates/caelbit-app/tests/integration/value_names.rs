//! Names for values: an entry can carry a list that gives its numbers names. The table then
//! shows the name where the number was, and a name can be typed where a number is expected.
//! These are the calls the window (and Claude's connection) make for it.

use caelbit_app::AppState;
use caelbit_core::fake::FakeProcess;
use caelbit_core::process::{Proc, RegionKind};
use caelbit_core::table::{Entry, Hotkey, HotkeyAction, ValueNames};
use caelbit_core::value::ValueType;
use std::sync::Arc;

const SPEED: u64 = 0x2000_0000; // a 4-byte decimal number
const WEATHER: u64 = 0x2000_0010; // a 1-byte whole number
const FLAGS: u64 = 0x2000_0020; // a 2-byte whole number, shown in hex

/// Start working with a made-up program that has some memory to write to.
fn attach_game(st: &AppState) -> Arc<FakeProcess> {
    let fp = Arc::new(FakeProcess::new());
    fp.add_module("Game.exe", 0x1_4000_0000, 0x1000);
    fp.add_region(0x2000_0000, 0x1000, true, RegionKind::Private);
    let p: Proc = fp.clone();
    st.attach_program(p, "Game.exe");
    fp
}

fn speeds() -> ValueNames {
    ValueNames::of(&[("0", "1×"), ("1", "2×"), ("2", "3×")])
}

/// An entry for the travel speed, with names of its own for 0, 1 and 2.
fn speed_entry() -> Entry {
    let mut e = Entry::new("Map travel speed", ValueType::F32, &format!("{SPEED:X}"));
    e.values = speeds();
    e
}

/// An entry for the weather, which names the table's list "Weather".
fn weather_entry() -> Entry {
    let mut e = Entry::new("Weather today", ValueType::U8, &format!("{WEATHER:X}"));
    e.list = Some("Weather".into());
    e
}

/// What the table shows for an entry right now: the number, and the name the list has for it.
fn shown(st: &AppState, id: u64) -> (Option<String>, Option<String>) {
    let v = st.table_values().into_iter().find(|v| v.id == id).unwrap();
    (v.value, v.value_name)
}

fn text(s: &str) -> Option<String> {
    Some(s.to_string())
}

#[test]
fn the_table_gets_the_name_with_the_number() {
    let st = AppState::new();
    let speed = st.entry_add(speed_entry());
    let weather = st.entry_add(weather_entry());
    let gold = st.entry_add(Entry::new("Gold", ValueType::U32, "20000030"));
    st.table_set_list("Weather", ValueNames::of(&[("0", "Clear"), ("1", "Rain")]))
        .unwrap();

    // no program chosen: nothing is read, so nothing is named
    assert_eq!(shown(&st, speed), (None, None));

    let game = attach_game(&st);
    game.write_f32(SPEED, 1.0);
    game.write_bytes(WEATHER, &[1]);
    game.write_u32(0x2000_0030, 1);
    assert_eq!(
        shown(&st, speed),
        (text("1"), text("2×")),
        "the number is still there, next to its name"
    );
    assert_eq!(
        shown(&st, weather),
        (text("1"), text("Rain")),
        "names from a list of the table's"
    );
    assert_eq!(
        shown(&st, gold),
        (text("1"), None),
        "an entry without a list has numbers only"
    );

    // a number that isn't on the list is shown as a number
    game.write_f32(SPEED, 1.5);
    assert_eq!(shown(&st, speed), (text("1.5"), None));
    game.write_bytes(WEATHER, &[7]);
    assert_eq!(shown(&st, weather), (text("7"), None));

    // what the window is sent
    game.write_f32(SPEED, 2.0);
    let out = serde_json::to_value(st.table_values()).unwrap();
    assert_eq!(out[0]["value"], "2");
    assert_eq!(out[0]["value_name"], "3×");
    assert!(
        out[2]["value_name"].is_null(),
        "always there, empty when the number has no name: {}",
        out[2]
    );
}

#[test]
fn a_value_can_be_set_by_its_name() {
    let st = AppState::new();
    let speed = st.entry_add(speed_entry());
    let weather = st.entry_add(weather_entry());
    st.table_set_list("Weather", ValueNames::of(&[("0", "Clear"), ("1", "Rain")]))
        .unwrap();
    let game = attach_game(&st);

    st.entries_set_value(&[speed], "3×").unwrap();
    assert_eq!(game.read_f32(SPEED), 2.0);
    st.entries_set_value(&[speed], "  1×  ").unwrap();
    assert_eq!(game.read_f32(SPEED), 0.0);
    st.entries_set_value(&[weather], "rain").unwrap();
    assert_eq!(
        shown(&st, weather),
        (text("1"), text("Rain")),
        "capital letters don't count"
    );

    // a number that isn't on the list still goes in
    st.entries_set_value(&[speed], "6,5").unwrap();
    assert_eq!(game.read_f32(SPEED), 6.5);
    st.entries_set_value(&[speed], "7.5").unwrap();
    assert_eq!(game.read_f32(SPEED), 7.5);
    st.entries_set_value(&[weather], "200").unwrap();
    assert_eq!(shown(&st, weather), (text("200"), None));

    // neither a number nor a name: the message says both, and nothing is written
    let err = st.entries_set_value(&[speed], "fast").unwrap_err();
    assert!(
        err.contains("Map travel speed")
            && err.contains("\"fast\" isn't a number or one of the names on this entry's list"),
        "{err}"
    );
    assert_eq!(game.read_f32(SPEED), 7.5);
    // (a number with commas between its thousands is no name: what is wrong with it is said)
    let err = st.entries_set_value(&[speed], "1,500").unwrap_err();
    assert!(err.contains("could mean 1500 or 1.500"), "{err}");
    // (an entry without a list says what it always said)
    let gold = st.entry_add(Entry::new("Gold", ValueType::U32, "20000030"));
    let err = st.entries_set_value(&[gold], "fast").unwrap_err();
    assert!(
        err.contains("\"fast\" isn't a whole number") && !err.contains("list"),
        "{err}"
    );
    // (and a number that is too big is still said to be too big)
    let err = st.entries_set_value(&[weather], "70000").unwrap_err();
    assert!(
        err.contains("out of range") && !err.contains("list"),
        "{err}"
    );

    // several entries at once: each reads the text with its own list
    let w = st.entries_set_value(&[speed, weather, gold], "2×").unwrap();
    assert_eq!(game.read_f32(SPEED), 1.0);
    let warning = w
        .warning
        .expect("the two entries that have no such name are named");
    assert!(
        warning.contains("Weather today")
            && warning.contains("Gold")
            && !warning.contains("Map travel speed"),
        "{warning}"
    );
}

#[test]
fn a_name_works_wherever_a_value_is_set_from_text() {
    let st = AppState::new();
    let mut e = speed_entry();
    e.hotkeys.push(Hotkey {
        keys: "F5".into(),
        action: HotkeyAction::Set,
        value: Some("3×".into()),
    });
    let speed = st.entry_add(e);
    let game = attach_game(&st);
    // what a "set" hotkey does with its value
    st.set_value(speed, "3×").unwrap();
    assert_eq!(game.read_f32(SPEED), 2.0);

    // An entry shown in hex reads what is typed as hex. The numbers on its list are ordinary
    // numbers all the same, so a name stands for the number as the list has it.
    let mut flags = Entry::new("Flags", ValueType::U16, &format!("{FLAGS:X}"));
    flags.hex = true;
    flags.values = ValueNames::of(&[("16", "Sixteen"), ("0x20", "Thirty-two")]);
    let flags = st.entry_add(flags);
    st.entries_set_value(&[flags], "Sixteen").unwrap();
    assert_eq!(
        shown(&st, flags),
        (text("10"), text("Sixteen")),
        "16 is 10 in hex"
    );
    st.entries_set_value(&[flags], "thirty-two").unwrap();
    assert_eq!(shown(&st, flags), (text("20"), text("Thirty-two")));
    st.entries_set_value(&[flags], "16").unwrap();
    assert_eq!(
        shown(&st, flags),
        (text("16"), None),
        "typed, 16 is hex as before: 22, which has no name"
    );
}

/// What the window sends when a row of the list is picked: the row's number, to be read the
/// way the list has it. That is not the same as typing it when the names are numbers too.
#[test]
fn a_row_picked_from_the_list_sets_its_own_number() {
    let st = AppState::new();
    // the game counts from 0, the names from 1
    let mut level = Entry::new("Difficulty", ValueType::U8, &format!("{WEATHER:X}"));
    level.values = ValueNames::of(&[("0", "1"), ("1", "2"), ("2", "3")]);
    let level = st.entry_add(level);
    let mut flags = Entry::new("Flags", ValueType::U16, &format!("{FLAGS:X}"));
    flags.hex = true;
    flags.values = ValueNames::of(&[("16", "Sixteen")]);
    let flags = st.entry_add(flags);
    let game = attach_game(&st);

    // typed, "2" is a name on the list: the number behind it is 1
    st.entries_set_value(&[level], "2").unwrap();
    assert_eq!(shown(&st, level), (text("1"), text("2")));
    // picked, the row with the number 2 writes 2
    let w = st.entries_set_number(&[level], "2").unwrap();
    assert_eq!(shown(&st, level), (text("2"), text("3")));
    assert!(w.change.is_some(), "it can be undone like any change");
    // an entry shown in hex: the row's number is an ordinary number, not hex
    st.entries_set_number(&[flags], "16").unwrap();
    assert_eq!(shown(&st, flags), (text("10"), text("Sixteen")));
    let mut two = [0u8; 2];
    assert!(caelbit_core::process::MemoryAccess::read(
        game.as_ref(),
        FLAGS,
        &mut two
    ));
    assert_eq!(u16::from_le_bytes(two), 16);
    // several entries get the same number
    st.entries_set_number(&[level, flags], "0").unwrap();
    assert_eq!(shown(&st, level), (text("0"), text("1")));
    assert_eq!(shown(&st, flags).0, text("0"));
    // only a number will do
    let err = st.entries_set_number(&[level], "Sixteen").unwrap_err();
    assert!(err.contains("isn't a whole number"), "{err}");

    // A hotkey that raises or lowers the value works on the number too: from 0, one up is 1
    // (which the list calls "2"), and one more is 2. Read as names, "1" and "2" would be 0 and 1.
    st.nudge(level, "1", true).unwrap();
    assert_eq!(shown(&st, level), (text("1"), text("2")));
    st.nudge(level, "1", true).unwrap();
    assert_eq!(shown(&st, level), (text("2"), text("3")));
    st.nudge(level, "1", false).unwrap();
    assert_eq!(shown(&st, level), (text("1"), text("2")));
}

#[test]
fn lists_reach_the_window_and_the_table_file() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    st.entry_add(speed_entry());
    st.entry_add(weather_entry());
    let path = dir.path().join("lists.toml");
    st.table_save_path(&path).unwrap();
    assert!(!st.status().table_dirty);

    // a list of the table's: set by its name, and a change to save
    st.table_set_list(
        " Weather ",
        ValueNames::of(&[("1", "Rain"), ("0", "Clear")]),
    )
    .unwrap();
    assert!(
        st.status().table_dirty,
        "a list set or changed is a change to save"
    );
    st.table_set_list("Never used", speeds()).unwrap();
    let err = st.table_set_list("  ", speeds()).unwrap_err();
    assert!(err.contains("name"), "{err}");

    // what the window reads
    let out = serde_json::to_value(st.table_get()).unwrap();
    assert_eq!(
        out["lists"],
        serde_json::json!([{ "name": "Weather", "values": { "0": "Clear", "1": "Rain" } }, { "name": "Never used", "values": { "0": "1×", "1": "2×", "2": "3×" } }])
    );
    assert_eq!(
        out["entries"][0]["entry"]["values"],
        serde_json::json!({ "0": "1×", "1": "2×", "2": "3×" })
    );
    assert_eq!(out["entries"][1]["entry"]["list"], "Weather");
    assert!(
        serde_json::to_value(AppState::new().table_get()).unwrap()["lists"].is_array(),
        "the window always gets a list of lists"
    );

    // what the window sends for an entry fits, in whatever order its numbers come
    let e: Entry = serde_json::from_str(r#"{"name":"Difficulty","type":"i32","address":"1000","list":null,"values":{"2":"Hard","0":"Easy","-1":"Story"}}"#).unwrap();
    assert_eq!(
        e.values,
        ValueNames::of(&[("-1", "Story"), ("0", "Easy"), ("2", "Hard")])
    );
    let e: Entry = serde_json::from_str(
        r#"{"name":"Weather","type":"u8","address":"1000","list":"Weather","values":{}}"#,
    )
    .unwrap();
    assert_eq!(
        (e.list.as_deref(), e.values.is_empty()),
        (Some("Weather"), true)
    );
    // (and so does a list on its way to table_set_list)
    let v: ValueNames = serde_json::from_str(r#"{"1":"Rain","0":"Clear"}"#).unwrap();
    assert_eq!(v, ValueNames::of(&[("0", "Clear"), ("1", "Rain")]));

    // Save writes the lists, without the one no entry names
    st.table_save_path(&path).unwrap();
    let file = std::fs::read_to_string(&path).unwrap();
    assert!(
        file.contains(
            "[[list]]\nname = \"Weather\"\n\n[list.values]\n0 = \"Clear\"\n1 = \"Rain\"\n"
        ),
        "{file}"
    );
    assert!(file.contains("[entry.values]\n0 = \"1×\"\n"), "{file}");
    assert!(file.contains("list = \"Weather\""), "{file}");
    assert!(!file.contains("Never used"), "{file}");
    assert_eq!(
        st.table_get().lists.len(),
        1,
        "what was dropped is gone from the open table too"
    );

    // opening the file brings them back
    st.table_new();
    assert!(st.table_get().lists.is_empty());
    let opened = st.table_open_path(&path).unwrap();
    assert_eq!(opened.lists.len(), 1);
    assert_eq!(
        opened.lists[0].values,
        ValueNames::of(&[("0", "Clear"), ("1", "Rain")])
    );
    assert_eq!(opened.entries[0].entry.values, speeds());
    let game = attach_game(&st);
    game.write_bytes(WEATHER, &[0]);
    assert_eq!(shown(&st, opened.entries[1].id), (text("0"), text("Clear")));

    // a list with nothing in it is taken away
    st.table_set_list("Weather", ValueNames::default()).unwrap();
    assert!(st.table_get().lists.is_empty());
    assert_eq!(shown(&st, opened.entries[1].id), (text("0"), None));
}
