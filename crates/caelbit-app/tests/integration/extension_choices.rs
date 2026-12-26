//! Choosing which of a table's extensions are on, and CaelBit remembering it: for each table, by
//! the table's name and program, what was last chosen for each extension.

use crate::common::*;
use caelbit_app::api::ExtWas;
use caelbit_app::background::tick_once;
use caelbit_app::state::{
    fingerprint, ExtOnOpen, RememberedTables, REMEMBERED_EXTENSIONS, REMEMBERED_TABLES,
};
use caelbit_app::AppState;
use caelbit_core::pack::Packed;
use std::path::{Path, PathBuf};

/// A CaelBit that keeps its settings in `dir`, as one that was started there would.
fn caelbit(dir: &Path) -> AppState {
    let st = AppState::new();
    st.load_settings(dir.join("cfg").join("settings.json"));
    st
}

fn settings_text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("cfg").join("settings.json")).unwrap_or_default()
}

fn settings_json(dir: &Path) -> serde_json::Value {
    serde_json::from_str(&settings_text(dir)).unwrap()
}

/// What opening the table said about each extension, in the table's order.
fn was(opened: &caelbit_app::api::TableOut) -> Vec<ExtWas> {
    opened
        .extensions_on_open
        .as_ref()
        .map(|e| e.extensions.iter().map(|x| x.was).collect())
        .unwrap_or_default()
}

fn asks(opened: &caelbit_app::api::TableOut) -> bool {
    opened.extensions_on_open.as_ref().is_some_and(|e| e.ask)
}

/// A folder table with three scripts that each say when they start.
fn three(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    for n in ["one", "two", "three"] {
        std::fs::write(
            dir.join(format!("{n}.rhai")),
            format!("log(\"start {n}\");\n"),
        )
        .unwrap();
    }
    let path = dir.join("three.toml");
    std::fs::write(
        &path,
        table_text(
            None,
            &[
                "file = \"one.rhai\"",
                "file = \"two.rhai\"",
                "file = \"three.rhai\"",
            ],
        ),
    )
    .unwrap();
    path
}

/// The "start …" lines of the Log, in order.
fn starts(st: &AppState) -> Vec<String> {
    st.log_since(0)
        .into_iter()
        .filter(|l| l.text.starts_with("start "))
        .map(|l| l.text["start ".len()..].to_string())
        .collect()
}

#[test]
fn one_question_the_first_time_and_none_the_second() {
    let dir = tempfile::tempdir().unwrap();
    let table = folder_table(&dir.path().join("t"));
    let st = caelbit(dir.path());

    // the first time: nothing has been chosen for either, so CaelBit asks about both
    let opened = st.table_open_path(&table).unwrap();
    let ext = opened.extensions_on_open.as_ref().unwrap();
    assert_eq!(ext.choice, ExtOnOpen::Ask);
    assert!(ext.ask);
    assert_eq!(was(&opened), [ExtWas::New, ExtWas::New]);
    let first = &ext.extensions[0];
    assert_eq!(
        (
            first.index,
            first.name.as_str(),
            first.about.as_deref(),
            first.needed
        ),
        (0, "Helper", Some("Finds the game's values."), true)
    );
    assert_eq!(
        PathBuf::from(&first.path),
        dir.path().join("t").join("helper.rhai")
    );
    assert_eq!(
        (ext.extensions[1].name.as_str(), ext.extensions[1].needed),
        ("extra", false)
    );
    assert_eq!(on(&st), [false, false], "nothing is on before the answer");
    let json = serde_json::to_value(&opened).unwrap();
    assert_eq!(json["extensions_on_open"]["ask"], true);
    assert_eq!(json["extensions_on_open"]["extensions"][0]["was"], "new");
    assert_eq!(json["extensions_on_open"]["extensions"][0]["needed"], true);

    // the answer: both ticked
    let done = st.ext_answer(Some(vec![0, 1]), false);
    assert_eq!(done.turned_on, ["Helper", "extra"]);
    assert!(done.failed.is_empty());
    assert_eq!(on(&st), [true, true]);
    // it is in the settings file, under the table's name and program, with each script's fingerprint
    let saved = settings_json(dir.path());
    let kept = &saved["table_extensions"][0];
    assert_eq!(
        (kept["table"].as_str(), kept["program"].as_str()),
        (Some("Game"), Some("game.exe"))
    );
    assert_eq!(kept["extensions"]["helper.rhai"]["on"], true);
    assert_eq!(
        kept["extensions"]["helper.rhai"]["text"],
        fingerprint(HELPER)
    );
    assert_eq!(
        kept["extensions"]["scripts/extra.rhai"]["text"],
        fingerprint(EXTRA)
    );
    assert_eq!(fingerprint(HELPER).len(), 64);
    assert_ne!(fingerprint(HELPER), fingerprint(EXTRA));
    assert_eq!(
        saved["extensions_on_open"], "ask",
        "the setting is as it was"
    );

    // the second time: no question, and they are put back as they were
    let opened = st.table_open_path(&table).unwrap();
    assert!(!asks(&opened));
    assert_eq!(was(&opened), [ExtWas::On, ExtWas::On]);
    assert_eq!(
        opened.extensions_on_open.as_ref().unwrap().turned_on,
        ["Helper", "extra"]
    );
    assert_eq!(on(&st), [true, true]);

    // and the same after CaelBit was closed and started again
    let st = caelbit(dir.path());
    assert!(
        st.ext_state().is_empty(),
        "nothing is on when CaelBit starts"
    );
    let opened = st.table_open_path(&table).unwrap();
    assert!(!asks(&opened));
    assert_eq!(on(&st), [true, true]);
    assert!(logged(
        &st,
        "CaelBit",
        "Turned on 2 extensions that came with the table: Helper, extra"
    ));
}

#[test]
fn three_extensions_one_unticked_comes_back_with_the_same_two() {
    let dir = tempfile::tempdir().unwrap();
    let table = three(&dir.path().join("t"));
    let st = caelbit(dir.path());
    assert!(asks(&st.table_open_path(&table).unwrap()));
    let done = st.ext_answer(Some(vec![0, 2]), false);
    assert_eq!(done.turned_on, ["one", "three"]);
    assert_eq!(on(&st), [true, false, true]);

    for st in [&st, &caelbit(dir.path())] {
        let opened = st.table_open_path(&table).unwrap();
        assert!(
            !asks(&opened),
            "nothing to ask: every one has been chosen for"
        );
        assert_eq!(was(&opened), [ExtWas::On, ExtWas::Off, ExtWas::On]);
        assert_eq!(on(st), [true, false, true]);
    }
    // the switch in the Extensions tab is a choice too: the second on, the third off
    st.ext_enable(1, true).unwrap();
    st.ext_enable(2, false).unwrap();
    let st = caelbit(dir.path());
    let opened = st.table_open_path(&table).unwrap();
    assert!(!asks(&opened));
    assert_eq!(on(&st), [true, true, false]);
}

#[test]
fn not_now_chooses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let table = three(&dir.path().join("t"));
    let st = caelbit(dir.path());
    st.table_open_path(&table).unwrap();
    let done = st.ext_answer(None, false);
    assert!(done.turned_on.is_empty() && done.failed.is_empty());
    assert_eq!(on(&st), [false, false, false]);
    assert!(
        !settings_text(dir.path()).contains("three.rhai"),
        "nothing was chosen, so nothing is remembered"
    );
    // so they are asked about again next time
    let opened = st.table_open_path(&table).unwrap();
    assert!(asks(&opened));
    assert_eq!(was(&opened), [ExtWas::New, ExtWas::New, ExtWas::New]);

    // with some chosen before: Not now still puts those back, and asks about the rest again
    st.ext_answer(Some(vec![0, 1, 2]), false);
    std::fs::write(
        dir.path().join("t").join("four.rhai"),
        "log(\"start four\");\n",
    )
    .unwrap();
    std::fs::write(
        &table,
        table_text(
            None,
            &[
                "file = \"one.rhai\"",
                "file = \"two.rhai\"",
                "file = \"three.rhai\"",
                "file = \"four.rhai\"",
            ],
        ),
    )
    .unwrap();
    for _ in 0..2 {
        let opened = st.table_open_path(&table).unwrap();
        assert!(asks(&opened));
        assert_eq!(
            was(&opened),
            [ExtWas::On, ExtWas::On, ExtWas::On, ExtWas::New],
            "only the new one is asked about"
        );
        assert_eq!(on(&st), [false; 4], "nothing is on before the answer");
        st.ext_answer(None, false);
        assert_eq!(
            on(&st),
            [true, true, true, false],
            "the others stay as they were"
        );
    }
    // ticking it settles it
    st.table_open_path(&table).unwrap();
    st.ext_answer(Some(vec![3]), false);
    assert_eq!(on(&st), [true; 4]);
    assert!(!asks(&st.table_open_path(&table).unwrap()));
}

#[test]
fn with_turn_them_on_nothing_is_asked_and_what_was_turned_off_stays_off() {
    let dir = tempfile::tempdir().unwrap();
    let table = folder_table(&dir.path().join("t"));
    let st = caelbit(dir.path());
    st.settings_set_extensions_on_open(ExtOnOpen::On);

    let opened = st.table_open_path(&table).unwrap();
    let ext = opened.extensions_on_open.as_ref().unwrap();
    assert_eq!((ext.choice, ext.ask), (ExtOnOpen::On, false));
    assert_eq!(ext.turned_on, ["Helper", "extra"]);
    assert_eq!(on(&st), [true, true]);
    assert!(
        !settings_text(dir.path()).contains("helper.rhai"),
        "opening is not choosing"
    );

    // turned off in the Extensions tab: still off after the table is opened again
    st.ext_enable(1, false).unwrap();
    for st in [&st, &caelbit(dir.path())] {
        let opened = st.table_open_path(&table).unwrap();
        assert!(!asks(&opened));
        assert_eq!(
            opened.extensions_on_open.as_ref().unwrap().turned_on,
            ["Helper"]
        );
        assert_eq!(on(st), [true, false]);
    }
    // turned on again there: on again from then on
    st.ext_enable(1, true).unwrap();
    st.table_open_path(&table).unwrap();
    assert_eq!(on(&st), [true, true]);
    // a script that changed is turned on without a question too, as before 0.11.0
    std::fs::write(
        dir.path().join("t").join("scripts").join("extra.rhai"),
        EXTRA.replace("extra", "changed"),
    )
    .unwrap();
    assert!(!asks(&st.table_open_path(&table).unwrap()));
    assert_eq!(on(&st), [true, true]);

    // back to asking: what was only ever turned on by opening has not been chosen for yet
    st.settings_set_extensions_on_open(ExtOnOpen::Ask);
    let opened = st.table_open_path(&table).unwrap();
    assert!(asks(&opened));
    assert_eq!(was(&opened), [ExtWas::New, ExtWas::Changed]);
}

#[test]
fn leave_them_off_turns_nothing_on_whatever_was_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let table = folder_table(&dir.path().join("t"));
    let st = caelbit(dir.path());
    st.table_open_path(&table).unwrap();
    st.ext_answer(Some(vec![0, 1]), false);
    st.settings_set_extensions_on_open(ExtOnOpen::Off);
    let opened = st.table_open_path(&table).unwrap();
    let ext = opened.extensions_on_open.as_ref().unwrap();
    assert_eq!((ext.choice, ext.ask), (ExtOnOpen::Off, false));
    assert!(ext.turned_on.is_empty());
    assert_eq!(
        ext.extensions.len(),
        2,
        "the window still learns what the table comes with"
    );
    assert_eq!(on(&st), [false, false]);
    // what was chosen is still there for when the setting changes back
    st.settings_set_extensions_on_open(ExtOnOpen::Ask);
    assert!(!asks(&st.table_open_path(&table).unwrap()));
    assert_eq!(on(&st), [true, true]);
}

#[test]
fn a_changed_script_is_asked_about_again_and_only_that_one() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    let table = folder_table(&folder);
    let st = caelbit(dir.path());
    st.table_open_path(&table).unwrap();
    st.ext_answer(Some(vec![0, 1]), false);

    std::fs::write(
        folder.join("scripts").join("extra.rhai"),
        EXTRA.replace("\"extra\"", "\"something else\""),
    )
    .unwrap();
    let opened = st.table_open_path(&table).unwrap();
    assert!(asks(&opened));
    assert_eq!(was(&opened), [ExtWas::On, ExtWas::Changed]);
    assert_eq!(
        serde_json::to_value(&opened).unwrap()["extensions_on_open"]["extensions"][1]["was"],
        "changed"
    );
    assert_eq!(on(&st), [false, false]);
    st.ext_answer(Some(vec![1]), false);
    assert_eq!(on(&st), [true, true]);
    // the new text is the one remembered now
    assert!(!asks(&st.table_open_path(&table).unwrap()));
    assert_eq!(on(&st), [true, true]);

    // a change of nothing but the line ends or a space is a change: the fingerprint is of the text as it is
    std::fs::write(folder.join("helper.rhai"), format!("{HELPER} ")).unwrap();
    assert_eq!(
        was(&st.table_open_path(&table).unwrap()),
        [ExtWas::Changed, ExtWas::On]
    );
    // unticked this time: it is off, and stays off
    st.ext_answer(Some(vec![]), false);
    assert_eq!(
        on(&st),
        [true, true],
        "a needed one can't be left out at the question"
    );
}

#[test]
fn a_remembered_off_holds_for_a_changed_script() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    let table = folder_table(&folder);
    let st = caelbit(dir.path());
    st.table_open_path(&table).unwrap();
    st.ext_answer(Some(vec![0]), false); // the second one unticked
    assert_eq!(on(&st), [true, false]);
    std::fs::write(
        folder.join("scripts").join("extra.rhai"),
        "log(\"all new\");\n",
    )
    .unwrap();
    let opened = st.table_open_path(&table).unwrap();
    assert!(
        !asks(&opened),
        "what was turned off is not asked about again, whatever its text"
    );
    assert_eq!(was(&opened), [ExtWas::On, ExtWas::Off]);
    assert_eq!(on(&st), [true, false]);
    // a script that is gone from the disk: the one that was off stays quiet, the one that was on is asked about
    std::fs::remove_file(folder.join("scripts").join("extra.rhai")).unwrap();
    assert!(!asks(&st.table_open_path(&table).unwrap()));
    std::fs::remove_file(folder.join("helper.rhai")).unwrap();
    let opened = st.table_open_path(&table).unwrap();
    assert_eq!(was(&opened), [ExtWas::Changed, ExtWas::Off]);
    let done = st.ext_answer(Some(vec![0]), false);
    assert_eq!(done.failed.len(), 1);
    assert!(
        done.failed[0].error.contains("helper.rhai"),
        "{:?}",
        done.failed
    );
}

#[test]
fn reload_and_a_script_that_fails_to_load_change_nothing_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    let table = folder_table(&folder);
    let st = caelbit(dir.path());
    attach_game(&st);
    st.table_open_path(&table).unwrap();
    st.ext_answer(Some(vec![0, 1]), false);
    let remembered = settings_text(dir.path());
    assert!(remembered.contains(&fingerprint(HELPER)));

    // Reload, of the same text and of a changed one
    st.ext_reload(0).unwrap();
    std::fs::write(
        folder.join("scripts").join("extra.rhai"),
        EXTRA.replace("\"extra\"", "\"edited\""),
    )
    .unwrap();
    st.ext_reload(1).unwrap();
    assert_eq!(on(&st), [true, true]);
    assert_eq!(
        settings_text(dir.path()),
        remembered,
        "Reload is not a choice"
    );

    // a script that can't be read any more: off after Reload, with its error, and nothing remembered changes
    std::fs::write(folder.join("helper.rhai"), "fn oops( {").unwrap();
    assert!(st.ext_reload(0).is_err());
    assert_eq!(on(&st), [false, true]);
    assert_eq!(settings_text(dir.path()), remembered);
    // turning it on by hand fails: that is no choice either
    assert!(st.ext_enable(0, true).is_err());
    assert_eq!(settings_text(dir.path()), remembered);
    // an extension that CaelBit turns off after an error in on_tick was not turned off by the user
    std::fs::write(
        folder.join("helper.rhai"),
        "fn on_tick() { throw \"broke\"; }\n",
    )
    .unwrap();
    st.ext_enable(0, true).unwrap();
    let chosen = settings_text(dir.path());
    assert_ne!(
        chosen, remembered,
        "turning it on by hand is a choice, with the text it has now"
    );
    tick_once(&st, 1);
    assert_eq!(on(&st), [false, true]);
    assert!(st.ext_state()[0].error.is_some());
    assert_eq!(settings_text(dir.path()), chosen);
    // ...so at the next open it still counts as on (the other one was edited, and is asked about)
    assert_eq!(
        was(&st.table_open_path(&table).unwrap()),
        [ExtWas::On, ExtWas::Changed]
    );

    // an answer whose script doesn't load remembers nothing for it: it is asked about again
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    let table = folder_table(&folder);
    std::fs::write(folder.join("scripts").join("extra.rhai"), "fn oops( {").unwrap();
    let st = caelbit(dir.path());
    st.table_open_path(&table).unwrap();
    let done = st.ext_answer(Some(vec![0, 1]), false);
    assert_eq!(
        (done.turned_on, done.failed.len()),
        (vec!["Helper".to_string()], 1)
    );
    assert_eq!(
        was(&st.table_open_path(&table).unwrap()),
        [ExtWas::On, ExtWas::New]
    );
}

#[test]
fn the_same_table_from_another_file_shares_what_was_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("written");
    let table = folder_table(&folder);
    let st = caelbit(dir.path());
    st.table_open_path(&table).unwrap();
    st.ext_answer(Some(vec![0, 1]), false);

    // the folder table packed, into another folder
    let zip = dir.path().join("handed out").join("game-v3.zip");
    std::fs::create_dir_all(zip.parent().unwrap()).unwrap();
    st.table_save_path(&zip).unwrap();

    // the one-file form of the same table, in a CaelBit started afresh: nothing to ask
    let st = caelbit(dir.path());
    let opened = st.table_open_path(&zip).unwrap();
    assert!(
        !asks(&opened),
        "the folder form and the one-file form share what was chosen"
    );
    assert_eq!(was(&opened), [ExtWas::On, ExtWas::On]);
    assert_eq!(on(&st), [true, true]);

    // the next version's file, with one script changed and one new: only those are asked about
    let mut next = Packed::read(&zip).unwrap();
    next.set(
        "scripts/extra.rhai",
        EXTRA.replace("\"extra\"", "\"more\"").into_bytes(),
    )
    .unwrap();
    next.set("new.rhai", b"log(\"new\");\n".to_vec()).unwrap();
    let mut lines = TWO.to_vec();
    lines.push("file = \"new.rhai\"");
    next.set("game.toml", table_text(Some(4), &lines).into_bytes())
        .unwrap();
    let v4 = zip.with_file_name("game-v4.zip");
    next.write(&v4).unwrap();
    let opened = st.table_open_path(&v4).unwrap();
    assert!(asks(&opened));
    assert_eq!(was(&opened), [ExtWas::On, ExtWas::Changed, ExtWas::New]);
    st.ext_answer(Some(vec![1]), false);
    assert_eq!(on(&st), [true, true, false]);
    // a copy of that file under any name, anywhere: nothing to ask
    let copy = dir.path().join("a copy.zip");
    std::fs::copy(&v4, &copy).unwrap();
    let opened = st.table_open_path(&copy).unwrap();
    assert!(!asks(&opened));
    assert_eq!(on(&st), [true, true, false]);

    // another table (another name, or another program) has choices of its own
    let other = dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("helper.rhai"), HELPER).unwrap();
    std::fs::write(
        other.join("game.toml"),
        table_text(None, &["file = \"helper.rhai\""])
            .replace("name = \"Game\"", "name = \"Game, the other table\""),
    )
    .unwrap();
    assert!(asks(&st.table_open_path(&other.join("game.toml")).unwrap()));
    std::fs::write(
        other.join("game.toml"),
        table_text(None, &["file = \"helper.rhai\""]).replace("Game.exe", "Other.exe"),
    )
    .unwrap();
    assert!(asks(&st.table_open_path(&other.join("game.toml")).unwrap()));
    // the program's capitals don't make it another table
    std::fs::write(
        other.join("game.toml"),
        table_text(None, &["file = \"helper.rhai\""]).replace("Game.exe", "GAME.EXE"),
    )
    .unwrap();
    assert!(!asks(
        &st.table_open_path(&other.join("game.toml")).unwrap()
    ));
}

#[test]
fn a_needed_extension_cannot_be_left_out_at_the_question_but_can_be_turned_off_in_the_tab() {
    let dir = tempfile::tempdir().unwrap();
    let table = folder_table(&dir.path().join("t"));
    let st = caelbit(dir.path());
    st.table_open_path(&table).unwrap();
    // nothing ticked, as a window would send that tried to leave the needed one out
    let done = st.ext_answer(Some(vec![]), false);
    assert_eq!(done.turned_on, ["Helper"]);
    assert_eq!(on(&st), [true, false]);
    // the user stays in charge: it can be turned off in the Extensions tab, and that is remembered
    st.ext_enable(0, false).unwrap();
    assert!(
        st.ext_state()[0].needed,
        "its card still says the table needs it"
    );
    let opened = st.table_open_path(&table).unwrap();
    assert!(!asks(&opened));
    assert_eq!(was(&opened), [ExtWas::Off, ExtWas::Off]);
    assert_eq!(on(&st), [false, false]);
}

#[test]
fn extensions_come_on_in_the_tables_order() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    let table = three(&folder);
    let st = caelbit(dir.path());
    st.table_open_path(&table).unwrap();
    st.ext_answer(Some(vec![2, 0, 1]), false); // (whatever order the window sends them in)
    assert_eq!(starts(&st), ["one", "two", "three"]);

    // the first one changed: it is asked about, and still comes on before the ones that were remembered
    std::fs::write(folder.join("one.rhai"), "log(\"start one\");\n// changed\n").unwrap();
    let st = caelbit(dir.path());
    let opened = st.table_open_path(&table).unwrap();
    assert_eq!(was(&opened), [ExtWas::Changed, ExtWas::On, ExtWas::On]);
    assert!(
        starts(&st).is_empty(),
        "the remembered ones wait for the answer, so the order holds"
    );
    st.ext_answer(Some(vec![0]), false);
    assert_eq!(starts(&st), ["one", "two", "three"]);
    // under "Turn them on" the order is the table's too
    let st = caelbit(dir.path());
    st.settings_set_extensions_on_open(ExtOnOpen::On);
    st.table_open_path(&table).unwrap();
    assert_eq!(starts(&st), ["one", "two", "three"]);
}

#[test]
fn an_entry_from_a_name_shows_nothing_while_its_extension_is_off() {
    let dir = tempfile::tempdir().unwrap();
    let table = folder_table(&dir.path().join("t"));
    let st = caelbit(dir.path());
    let game = attach_game(&st);
    st.table_open_path(&table).unwrap();
    let id = st.table_get().entries[0].id;
    // before the extension is on, nothing has given the name
    assert!(gold(&st).unwrap_err().contains("Unknown name \"Helper\""));
    st.ext_answer(Some(vec![0, 1]), false);
    assert_eq!(gold(&st).as_deref(), Ok("500"));
    st.entries_set_value(&[id], "600").unwrap();
    assert_eq!(game.read_u32(0x2000_0118), 600);

    // the extension is turned off: the name goes with it, so the entry shows no value and can't be written
    st.ext_enable(0, false).unwrap();
    assert!(gold(&st).unwrap_err().contains("Unknown name \"Helper\""));
    assert!(st.entries_set_value(&[id], "700").is_err());
    assert!(st.entries_freeze(&[id], true).is_err());
    assert_eq!(
        game.read_u32(0x2000_0118),
        600,
        "nothing was written anywhere"
    );
    // turned on again, the value is back
    st.ext_enable(0, true).unwrap();
    assert_eq!(gold(&st).as_deref(), Ok("600"));
    // the same when the table is closed: a new table's entries can't lean on the old one's extensions
    st.table_new();
    assert!(st.resolve_address("Helper").is_err());
}

#[test]
fn what_is_remembered_is_read_leniently_and_does_not_grow_without_end() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    // nonsense where the remembered tables go: every other setting survives
    for odd in [
        "\"yes\"",
        "5",
        "null",
        "{\"Game\": true}",
        "[1, \"two\", null, {\"table\": 7}, {\"extensions\": {}}]",
    ] {
        std::fs::write(cfg.join("settings.json"), format!("{{\"ask_attach_on_open\": false, \"freeze_ms\": 20, \"extensions_on_open\": \"off\", \"table_extensions\": {odd}}}")).unwrap();
        let st = caelbit(dir.path());
        let s = st.settings_get();
        assert_eq!(
            (s.ask_attach_on_open, s.freeze_ms, s.extensions_on_open),
            (false, 20, ExtOnOpen::Off),
            "{odd}"
        );
    }
    // what makes sense among the nonsense is kept
    let mixed = "[{\"table\": \"Game\", \"program\": \"game.exe\", \"extensions\": {\"helper.rhai\": {\"on\": false}, \"odd.rhai\": 3, \"scripts/extra.rhai\": {\"on\": true, \"text\": 9}}}, 4]";
    std::fs::write(
        cfg.join("settings.json"),
        format!("{{\"table_extensions\": {mixed}}}"),
    )
    .unwrap();
    let st = caelbit(dir.path());
    let opened = st
        .table_open_path(&folder_table(&dir.path().join("t")))
        .unwrap();
    assert_eq!(
        was(&opened),
        [ExtWas::Off, ExtWas::Changed],
        "an \"on\" without a fingerprint that fits is asked about again"
    );
    // a settings file from before 0.11.0 has no such list
    std::fs::write(
        cfg.join("settings.json"),
        "{\"extensions_on_open\": \"on\"}",
    )
    .unwrap();
    assert_eq!(
        caelbit(dir.path()).settings_get().extensions_on_open,
        ExtOnOpen::On
    );

    // it goes by the table's name and program, so files that are gone can't be tidied away:
    // the tables used longest ago are dropped instead
    let mut kept = RememberedTables::default();
    for i in 0..REMEMBERED_TABLES + 5 {
        kept.set(
            &format!("Table {i}"),
            Some("Game.exe"),
            "a.rhai",
            true,
            "abc",
            &["a.rhai".to_string()],
        );
    }
    assert_eq!(kept.len(), REMEMBERED_TABLES);
    assert!(
        kept.get("Table 4", Some("game.exe")).is_none()
            && kept.get("Table 5", Some("GAME.EXE")).is_some()
    );
    // one that is used again is the newest again
    kept.set(
        "Table 5",
        Some("Game.exe"),
        "b.rhai",
        false,
        "",
        &["a.rhai".to_string(), "b.rhai".to_string()],
    );
    kept.set("One more", None, "a.rhai", true, "abc", &[]);
    assert!(
        kept.get("Table 5", Some("game.exe")).is_some()
            && kept.get("Table 6", Some("game.exe")).is_none()
    );
    assert_eq!(kept.get("Table 5", Some("game.exe")).unwrap().len(), 2);
    // and a table's own list keeps the scripts the table lists now before the ones it once had
    let listed: Vec<String> = (0..10).map(|i| format!("now{i}.rhai")).collect();
    for i in 0..REMEMBERED_EXTENSIONS + 20 {
        kept.set("Big", None, &format!("old{i}.rhai"), true, "abc", &listed);
    }
    for name in &listed {
        kept.set("Big", None, name, true, "abc", &listed);
    }
    let big = kept.get("Big", None).unwrap();
    assert_eq!(big.len(), REMEMBERED_EXTENSIONS);
    assert!(listed.iter().all(|n| big.contains_key(n)));
    assert_eq!((REMEMBERED_TABLES, REMEMBERED_EXTENSIONS), (200, 100));
}

#[test]
fn the_tick_box_always_still_switches_the_setting() {
    let dir = tempfile::tempdir().unwrap();
    let table = folder_table(&dir.path().join("t"));
    let st = caelbit(dir.path());
    st.table_open_path(&table).unwrap();
    // the second one unticked, and "always" ticked
    let done = st.ext_answer(Some(vec![0]), true);
    assert_eq!(done.turned_on, ["Helper"]);
    assert_eq!(st.settings_get().extensions_on_open, ExtOnOpen::On);
    assert_eq!(settings_json(dir.path())["extensions_on_open"], "on");
    // what was ticked and unticked in that question is remembered all the same
    let opened = st.table_open_path(&table).unwrap();
    assert!(!asks(&opened));
    assert_eq!(on(&st), [true, false]);
    // "always" with Not now changes nothing
    let dir = tempfile::tempdir().unwrap();
    let st = caelbit(dir.path());
    st.table_open_path(&folder_table(&dir.path().join("t")))
        .unwrap();
    st.ext_answer(None, true);
    assert_eq!(st.settings_get().extensions_on_open, ExtOnOpen::Ask);
}

/// What was chosen goes by the table's name and program as its file has them. When Save writes
/// another name or program into the file, what was chosen goes along.
#[test]
fn what_was_chosen_follows_the_table_when_save_changes_its_name_or_program() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("helper.rhai"), HELPER).unwrap();
    std::fs::write(folder.join("extra.rhai"), EXTRA).unwrap();
    let table = folder.join("game.toml");
    // a table that names no program
    std::fs::write(
        &table,
        table_text(None, &["file = \"helper.rhai\"", "file = \"extra.rhai\""])
            .replace("process = \"Game.exe\"\n", ""),
    )
    .unwrap();
    let st = caelbit(dir.path());
    st.table_open_path(&table).unwrap();
    st.ext_answer(Some(vec![0]), false);
    assert_eq!(
        settings_json(dir.path())["table_extensions"][0]["program"],
        ""
    );

    // saved while a game is attached, the table learns which program it is for
    attach_game(&st);
    st.table_save_path(&table).unwrap();
    assert!(std::fs::read_to_string(&table)
        .unwrap()
        .contains("process = \"Game.exe\""));
    let kept = settings_json(dir.path());
    assert_eq!(
        kept["table_extensions"].as_array().unwrap().len(),
        1,
        "moved, not copied: {kept}"
    );
    assert_eq!(kept["table_extensions"][0]["program"], "game.exe");
    let st = caelbit(dir.path());
    let opened = st.table_open_path(&table).unwrap();
    assert!(
        !asks(&opened),
        "the same table, now with its program: nothing to ask"
    );
    assert_eq!(on(&st), [true, false]);

    // renamed in Table details and saved: the choice goes along with the name
    st.table_set_info(
        "Game, second edition".into(),
        Some("Game.exe".into()),
        None,
        None,
    );
    st.table_save_path(&table).unwrap();
    let st = caelbit(dir.path());
    assert!(!asks(&st.table_open_path(&table).unwrap()));
    assert_eq!(on(&st), [true, false]);
    assert_eq!(
        settings_json(dir.path())["table_extensions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // renamed but not saved: the file still has the old name, and a switch flipped in the
    // meantime is remembered for the table the file is
    st.table_set_info(
        "A name that was never saved".into(),
        Some("Game.exe".into()),
        None,
        None,
    );
    st.ext_enable(1, true).unwrap();
    let st = caelbit(dir.path());
    let opened = st.table_open_path(&table).unwrap();
    assert_eq!(opened.name, "Game, second edition");
    assert!(!asks(&opened));
    assert_eq!(on(&st), [true, true]);
    assert!(!settings_text(dir.path()).contains("never saved"));
}

#[test]
fn nothing_is_remembered_for_a_table_that_has_no_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("helper.rhai"), HELPER).unwrap();
    let st = caelbit(dir.path());
    st.ext_add_path(&dir.path().join("helper.rhai")).unwrap();
    st.ext_enable(0, true).unwrap();
    st.ext_enable(0, false).unwrap();
    assert!(!settings_text(dir.path()).contains("helper.rhai"));
    // once it has one, the switch is remembered
    st.table_save_path(&dir.path().join("mine.toml")).unwrap();
    st.ext_enable(0, true).unwrap();
    assert!(settings_text(dir.path()).contains("helper.rhai"));
}
