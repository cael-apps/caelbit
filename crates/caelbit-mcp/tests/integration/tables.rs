//! Claude opens tables, turns their extensions on, and reads the Log. No game is needed here.

use crate::common::*;
use caelbit_app::state::ExtOnOpen;
use caelbit_app::AppState;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const SCRIPT: &str = r#"
ui_section("Party");
ui_label("Game", "game_line");
ui_button("Heal", "heal");
ui_toggle("Stay healthy", "stay");
fn game_line() { "found" }
fn heal() { log("healed"); }
fn stay(on) { }
log("hello from the script");
"#;

/// A folder of its own for one test, gone when the test ends.
struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("caelbit-mcp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }
    fn write(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    }
    /// A table with two groups' worth of entries and one extension, and its script.
    fn table(&self) -> String {
        self.write("main.rhai", SCRIPT);
        self.write(
            "demo.toml",
            r#"format = 1
name = "Demo"
version = 3
process = "Demo.exe"

[[extension]]
file = "main.rhai"
name = "Main"
about = "Finds the game"
needed = true

[[entry]]
name = "Gold"
type = "u32"
address = "1000"
group = "Party"
"#,
        )
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn log_of(st: &AppState) -> Vec<String> {
    st.log_since(0)
        .into_iter()
        .map(|l| format!("{}: {}", l.source, l.text))
        .collect()
}

fn main_ext(port: u16) -> Value {
    ok(port, "caelbit_extension_list", json!({}))["extensions"][0].clone()
}

#[test]
fn a_table_is_opened_and_the_window_is_told() {
    let dir = Folder::new("opened");
    let path = dir.table();
    let (st, server) = start();
    let p = server.port();
    let before = st.status();

    let out = ok(p, "caelbit_table_open", json!({ "path": path }));
    assert_eq!(out["name"], "Demo", "{out}");
    assert_eq!(out["version"], 3);
    assert_eq!(out["entries"], 1);
    assert_eq!(out["for_program"], "Demo.exe");
    assert_eq!(out["file"], json!(path));

    let table = &ok(p, "caelbit_status", json!({}))["table"];
    assert_eq!(table["name"], "Demo");
    assert_eq!(table["unsaved_changes"], false);

    // the window reloads, and knows that it is another table and not a changed one
    let after = st.status();
    assert!(after.external_rev > before.external_rev);
    assert_eq!(after.tables_opened, before.tables_opened + 1);
    assert!(
        log_of(&st)
            .iter()
            .any(|l| l.starts_with("Claude: Opened the table \"Demo\"")),
        "{:?}",
        log_of(&st)
    );
}

#[test]
fn changing_a_table_is_not_opening_one() {
    let (st, server) = start();
    let p = server.port();
    ok(
        p,
        "caelbit_table_add",
        json!({ "name": "Gold", "value_type": "u32", "address": "1000" }),
    );
    assert_eq!(st.status().tables_opened, 0);
    assert!(st.status().external_rev > 0);
}

#[test]
fn unsaved_changes_are_not_thrown_away_unasked() {
    let dir = Folder::new("unsaved");
    let path = dir.table();
    let (st, server) = start();
    let p = server.port();
    ok(
        p,
        "caelbit_table_add",
        json!({ "name": "Mine", "value_type": "u32", "address": "1000" }),
    );

    let said = err(p, "caelbit_table_open", json!({ "path": path }));
    assert!(said.contains("unsaved changes"), "{said}");
    assert!(said.contains("discard_unsaved"), "{said}");
    assert_eq!(st.table_get().entries[0].entry.name, "Mine");
    assert_eq!(st.status().tables_opened, 0);

    ok(
        p,
        "caelbit_table_open",
        json!({ "path": path, "discard_unsaved": true }),
    );
    assert_eq!(st.table_get().name, "Demo");
}

/// A dialog in the window belongs to the table that is open: the question about its extensions
/// must not be answered for another table's scripts.
#[test]
fn the_table_stays_while_a_dialog_is_open_in_the_window() {
    let dir = Folder::new("dialog");
    let path = dir.table();
    let (st, server) = start();
    let p = server.port();
    st.set_window_busy(true);
    let said = err(p, "caelbit_table_open", json!({ "path": path }));
    assert!(said.contains("dialog"), "{said}");
    assert_eq!(st.table_get().name, "Untitled table");
    st.set_window_busy(false);
    ok(p, "caelbit_table_open", json!({ "path": path }));
}

#[test]
fn only_a_table_on_this_pc_is_opened() {
    let dir = Folder::new("refused");
    let table = dir.table();
    let text = dir.write("notes.txt", "format = 1\nname = \"Not a table\"\n");
    let (st, server) = start();
    let p = server.port();

    let file_name = Path::new(&table).file_name().unwrap().to_str().unwrap();
    for (path, why) in [
        (file_name, "full path"),
        (r"\\server\share\demo.toml", "another computer"),
        ("//server/share/demo.toml", "another computer"),
        (r"\\?\UNC\server\share\demo.toml", "another computer"),
        (text.as_str(), ".toml"),
    ] {
        let said = err(p, "caelbit_table_open", json!({ "path": path }));
        assert!(said.contains(why), "{path}: {said}");
    }
    let gone = dir.0.join("gone.toml").display().to_string();
    err(p, "caelbit_table_open", json!({ "path": gone }));
    err(p, "caelbit_table_open", json!({}));
    assert_eq!(st.table_get().name, "Untitled table");
    assert_eq!(st.status().tables_opened, 0);
}

#[test]
fn a_one_file_table_is_opened_too() {
    let dir = Folder::new("zip");
    let path = dir.table();
    let zip = dir.0.join("demo.zip");
    let packer = AppState::new();
    packer.table_open_path(Path::new(&path)).unwrap();
    packer.table_save_path(&zip).unwrap();

    let (_st, server) = start();
    let p = server.port();
    let out = ok(p, "caelbit_table_open", json!({ "path": zip }));
    assert_eq!(out["name"], "Demo");
    ok(
        p,
        "caelbit_extension_set",
        json!({ "index": 0, "action": "on" }),
    );
    assert_eq!(main_ext(p)["on"], true);
}

/// With the usual setting CaelBit asks the person about a table's extensions. Claude is told
/// that they are waiting, and nothing runs yet.
#[test]
fn extensions_wait_for_the_persons_choice() {
    let dir = Folder::new("waiting");
    let path = dir.table();
    let (st, server) = start();
    let p = server.port();

    let out = ok(p, "caelbit_table_open", json!({ "path": path }));
    assert_eq!(out["waiting_for_a_choice"], json!(["Main"]), "{out}");
    assert!(out["note"].as_str().unwrap().contains("Ask"), "{out}");
    assert_eq!(out["turned_on"], json!([]));
    let e = main_ext(p);
    assert_eq!(e["on"], false);
    assert_eq!(e["name"], "Main");
    assert_eq!(e["about"], "Finds the game");
    assert_eq!(e["needed"], true);
    assert!(!log_of(&st).iter().any(|l| l.contains("hello")));
}

#[test]
fn what_the_person_chose_before_is_put_back() {
    let dir = Folder::new("chosen");
    let path = dir.table();
    let (st, server) = start();
    let p = server.port();
    st.table_open_path(Path::new(&path)).unwrap();
    st.ext_enable(0, true).unwrap();

    let out = ok(p, "caelbit_table_open", json!({ "path": path }));
    assert_eq!(out["turned_on"], json!(["Main"]), "{out}");
    assert_eq!(out["waiting_for_a_choice"], json!([]));
    assert!(out.get("note").is_none(), "{out}");

    st.ext_enable(0, false).unwrap();
    let out = ok(p, "caelbit_table_open", json!({ "path": path }));
    assert_eq!(out["turned_on"], json!([]));
    assert_eq!(out["waiting_for_a_choice"], json!([]));
}

#[test]
fn an_extension_that_cannot_start_is_reported_at_opening() {
    let dir = Folder::new("broken");
    let path = dir.table();
    dir.write("main.rhai", "this is not a script");
    let (st, server) = start();
    let p = server.port();
    st.settings_set_extensions_on_open(ExtOnOpen::On);
    let out = ok(p, "caelbit_table_open", json!({ "path": path }));
    assert_eq!(out["turned_on"], json!([]));
    assert_eq!(out["could_not_turn_on"][0]["name"], "Main", "{out}");
    assert!(!out["could_not_turn_on"][0]["error"]
        .as_str()
        .unwrap()
        .is_empty());
}

#[test]
fn an_extension_is_turned_on_shown_and_turned_off() {
    let dir = Folder::new("switch");
    let path = dir.table();
    let (st, server) = start();
    let p = server.port();
    ok(p, "caelbit_table_open", json!({ "path": path }));
    let rev = st.status().external_rev;

    let out = ok(
        p,
        "caelbit_extension_set",
        json!({ "index": 0, "action": "on" }),
    );
    assert_eq!(out["on"], true, "{out}");
    assert!(st.status().external_rev > rev);
    st.exts.lock().unwrap()[0]
        .ext
        .as_mut()
        .unwrap()
        .refresh_labels();
    let shows = main_ext(p)["shows"].clone();
    assert_eq!(
        shows,
        json!([
            { "section": "Party" },
            { "text": "Game", "says": "found" },
            { "button": "Heal" },
            { "switch": "Stay healthy", "on": false },
        ])
    );
    assert!(log_of(&st)
        .iter()
        .any(|l| l.starts_with("Claude: Turned on the extension \"Main\"")));

    let out = ok(
        p,
        "caelbit_extension_set",
        json!({ "index": 0, "action": "off" }),
    );
    assert_eq!(out["on"], false);
    assert!(main_ext(p).get("shows").is_none());
}

/// The person is asked about a table's extensions once and CaelBit remembers it. A choice of
/// Claude's is not theirs: it must not turn a script on by itself the next time.
#[test]
fn what_claude_turns_on_or_off_is_not_remembered_as_the_persons_choice() {
    let dir = Folder::new("remembered");
    let path = dir.table();
    let (st, server) = start();
    let p = server.port();
    ok(p, "caelbit_table_open", json!({ "path": path }));
    ok(
        p,
        "caelbit_extension_set",
        json!({ "index": 0, "action": "on" }),
    );
    let asked = st
        .table_open_path(Path::new(&path))
        .unwrap()
        .extensions_on_open
        .unwrap();
    assert!(asked.ask, "still a question for the person: {asked:?}");

    st.ext_enable(0, true).unwrap();
    ok(
        p,
        "caelbit_extension_set",
        json!({ "index": 0, "action": "off" }),
    );
    let back = st
        .table_open_path(Path::new(&path))
        .unwrap()
        .extensions_on_open
        .unwrap();
    assert_eq!(back.turned_on, ["Main"], "the person's own choice stands");
}

#[test]
fn opening_a_table_does_not_change_which_one_caelbit_offers() {
    let dir = Folder::new("offered");
    let path = dir.table();
    let copy = dir.write("copy.toml", &std::fs::read_to_string(&path).unwrap());
    let (st, server) = start();
    st.table_open_path(Path::new(&path)).unwrap();
    ok(server.port(), "caelbit_table_open", json!({ "path": copy }));
    assert_eq!(
        st.table_for_program("Demo.exe"),
        Some(PathBuf::from(&path)),
        "the table the person opened last is the one that is offered"
    );
}

#[test]
fn a_script_is_read_again() {
    let dir = Folder::new("reload");
    let path = dir.table();
    let (st, server) = start();
    let p = server.port();
    ok(p, "caelbit_table_open", json!({ "path": path }));
    let reload = json!({ "index": 0, "action": "reload" });
    let said = err(p, "caelbit_extension_set", reload.clone());
    assert!(said.contains("on first"), "{said}");
    ok(
        p,
        "caelbit_extension_set",
        json!({ "index": 0, "action": "on" }),
    );

    dir.write("main.rhai", "log(\"the new text\");");
    ok(p, "caelbit_extension_set", reload.clone());
    assert!(log_of(&st).iter().any(|l| l.contains("the new text")));

    dir.write("main.rhai", "let x = ;");
    err(p, "caelbit_extension_set", reload);
    let e = main_ext(p);
    assert_eq!(e["on"], false);
    assert!(!e["error"].as_str().unwrap().is_empty(), "{e}");
}

#[test]
fn a_wrong_extension_or_action_is_explained() {
    let dir = Folder::new("wrong");
    let path = dir.table();
    let (_st, server) = start();
    let p = server.port();
    let said = err(
        p,
        "caelbit_extension_set",
        json!({ "index": 0, "action": "on" }),
    );
    assert!(said.contains("caelbit_extension_list"), "{said}");
    ok(p, "caelbit_table_open", json!({ "path": path }));
    let said = err(
        p,
        "caelbit_extension_set",
        json!({ "index": 0, "action": "press" }),
    );
    assert!(said.contains("\"on\", \"off\" or \"reload\""), "{said}");
    err(p, "caelbit_extension_set", json!({ "action": "on" }));
}

#[test]
fn the_log_is_read_whole_or_from_a_line_on() {
    let (st, server) = start();
    let p = server.port();
    for i in 1..=5 {
        st.host.log("Test", "info", &format!("line {i}"));
    }
    st.host.log("Test", "error", "it went wrong");

    let all = ok(p, "caelbit_log", json!({}));
    let lines = all["lines"].as_array().unwrap();
    let last = lines.last().unwrap();
    assert_eq!(last["text"], "it went wrong");
    assert_eq!(last["level"], "error");
    assert_eq!(last["source"], "Test");
    assert!(last["seconds_ago"].as_u64().unwrap() < 60);
    let newest = all["newest"].as_u64().unwrap();
    assert_eq!(last["line"], newest);

    // nothing new yet, and then one line
    let none = ok(p, "caelbit_log", json!({ "after": newest }));
    assert_eq!(none["lines"], json!([]));
    assert_eq!(none["newest"], newest);
    st.host.log("Test", "info", "later");
    let new = ok(p, "caelbit_log", json!({ "after": newest }));
    assert_eq!(new["lines"].as_array().unwrap().len(), 1);
    assert_eq!(new["lines"][0]["text"], "later");

    // the newest ones when there are more than asked for
    let two = ok(p, "caelbit_log", json!({ "limit": 2 }));
    let texts: Vec<_> = two["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(texts, ["it went wrong", "later"]);
    assert_eq!(two["older_lines_left_out"], 5);

    // reading the Log leaves no line in it
    let before = st.status().log_seq;
    ok(p, "caelbit_log", json!({}));
    assert_eq!(st.status().log_seq, before);
}
