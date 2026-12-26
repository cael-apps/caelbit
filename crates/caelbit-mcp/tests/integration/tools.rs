//! Claude's tools against a real running program: the `testtarget` stand-in game from
//! caelbit-core. Runs on Linux and on Windows (also under Wine).
//!
//! Build the test program first:  cargo build -p caelbit-core --bin testtarget
use crate::common::*;
use caelbit_app::background::tick_once;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

/// One stand-in game at a time, so "the program called testtarget" means exactly one program.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// The stand-in game is in target/<profile>, and this test somewhere below it. How far below is
/// Cargo's business and has changed before (Rust 1.100), so look in every folder on the way up.
fn testtarget_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let name = format!("testtarget{}", std::env::consts::EXE_SUFFIX);
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(&name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| {
            panic!(
                "build the test program first: cargo build -p caelbit-core --bin testtarget (no {name} in any folder above {})",
                exe.display()
            )
        })
}

struct Target {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    info: Value,
}

impl Target {
    fn start() -> Target {
        let mut child = Command::new(testtarget_path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let info: Value = serde_json::from_str(&line).unwrap();
        Target {
            child,
            stdin,
            out,
            info,
        }
    }
    fn addr(&self, k: &str) -> u64 {
        self.info[k].as_u64().unwrap()
    }
    fn hex(&self, k: &str) -> String {
        format!("{:X}", self.addr(k))
    }
    fn pid(&self) -> u32 {
        self.info["pid"].as_u64().unwrap() as u32
    }
    fn cmd(&mut self, c: &str) -> String {
        writeln!(self.stdin, "{c}").unwrap();
        self.stdin.flush().unwrap();
        let mut reply = String::new();
        let mut line = String::new();
        loop {
            line.clear();
            self.out.read_line(&mut line).unwrap();
            if line.trim() == "ok" {
                return reply;
            }
            reply.push_str(&line);
        }
    }
    fn gold(&mut self) -> u64 {
        let v: Value = serde_json::from_str(self.cmd("get").trim()).unwrap();
        v["gold"].as_u64().unwrap()
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn parse_addr(v: &Value) -> u64 {
    let s = v.as_str().expect("address is text");
    u64::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex address")
}

#[test]
fn claude_can_find_gold_change_it_and_freeze_it() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut t = Target::start();
    let (st, server) = start();
    let p = server.port();

    let out = ok(p, "caelbit_attach", json!({ "pid": t.pid() }));
    assert_eq!(out["pid"], t.pid());
    assert_eq!(
        ok(p, "caelbit_status", json!({}))["attached"]["pid"],
        t.pid()
    );

    let out = ok(
        p,
        "caelbit_scan_first",
        json!({ "value_type": "u32", "scan_type": "exact", "value": "734551" }),
    );
    assert!(
        out["found"].as_u64().unwrap() >= 2,
        "gold and its copy: {out}"
    );

    t.cmd("gold 734600");
    let out = ok(
        p,
        "caelbit_scan_next",
        json!({ "scan_type": "exact", "value": "734600" }),
    );
    assert_eq!(out["found"], 1, "{out}");

    let res = ok(p, "caelbit_scan_results", json!({}));
    assert_eq!(res["total"], 1);
    let row = &res["rows"][0];
    assert_eq!(parse_addr(&row["address"]), t.addr("gold"));
    assert_eq!(row["value"], "734600");
    // "at_last_scan" is what the address held when the last scan ran; "value" is live
    t.cmd("gold 734700");
    let live = ok(p, "caelbit_scan_results", json!({}))["rows"][0].clone();
    assert_eq!(live["value"], "734700");
    assert_eq!(live["at_last_scan"], "734600");
    t.cmd("gold 734600");

    let id = ok(
        p,
        "caelbit_table_add",
        json!({ "address": row["address"], "value_type": "u32", "name": "Gold" }),
    )["id"]
        .as_u64()
        .unwrap();
    let list = ok(p, "caelbit_table_list", json!({}));
    assert_eq!(list["entries"][0]["id"], id);
    assert_eq!(list["entries"][0]["name"], "Gold");
    assert_eq!(list["entries"][0]["value"], "734600");
    assert_eq!(list["entries"][0]["frozen"], false);

    ok(
        p,
        "caelbit_table_set_value",
        json!({ "ids": [id], "value": "9000" }),
    );
    assert_eq!(t.gold(), 9000);
    // the README's promise: the user can put Claude's change back from the entry's right-click menu
    assert!(
        st.table_values()
            .iter()
            .find(|v| v.id == id)
            .unwrap()
            .restorable,
        "\"Restore previous value\" works on Claude's changes"
    );

    ok(
        p,
        "caelbit_table_freeze",
        json!({ "ids": [id], "on": true }),
    );
    t.cmd("gold 5");
    tick_once(&st, 1);
    assert_eq!(t.gold(), 9000, "frozen value is put back");
    let e = ok(p, "caelbit_table_list", json!({}))["entries"][0].clone();
    assert_eq!(
        (&e["frozen"], &e["freeze_way"]),
        (&json!(true), &json!("hold"))
    );

    // one-way: the gold may rise but not fall
    ok(
        p,
        "caelbit_table_freeze",
        json!({ "ids": [id], "on": true, "way": "no_drop" }),
    );
    t.cmd("gold 9500");
    tick_once(&st, 2);
    assert_eq!(t.gold(), 9500, "a rise is left alone");
    t.cmd("gold 100");
    tick_once(&st, 3);
    assert_eq!(t.gold(), 9500, "a fall is put back");
    let e = ok(p, "caelbit_table_list", json!({}))["entries"][0].clone();
    assert_eq!(
        (&e["frozen"], &e["freeze_way"]),
        (&json!(true), &json!("no_drop"))
    );
    // freezing again without saying how keeps the entry's own way
    ok(
        p,
        "caelbit_table_freeze",
        json!({ "ids": [id], "on": false }),
    );
    ok(
        p,
        "caelbit_table_freeze",
        json!({ "ids": [id], "on": true }),
    );
    assert_eq!(
        ok(p, "caelbit_table_list", json!({}))["entries"][0]["freeze_way"],
        "no_drop"
    );
    let refused = err(
        p,
        "caelbit_table_freeze",
        json!({ "ids": [id], "on": true, "way": "sideways" }),
    );
    assert!(
        refused.contains("no_drop") && refused.contains("no_rise") && refused.contains("hold"),
        "{refused}"
    );
    ok(
        p,
        "caelbit_table_freeze",
        json!({ "ids": [id], "on": true, "way": "hold" }),
    );
    t.cmd("gold 9999");
    tick_once(&st, 4);
    assert_eq!(t.gold(), 9500);

    assert!(
        st.status().external_rev > 0,
        "the window is told that something changed"
    );
    let log = st.log_since(0);
    assert!(
        log.iter()
            .any(|l| l.source == "Claude" && l.text.contains("9000")),
        "what Claude did is in the Log: {log:?}"
    );
    // the Log is read by the user: it names value types in words, as the window does
    let scan_line = log
        .iter()
        .find(|l| l.source == "Claude" && l.text.starts_with("First scan"))
        .expect("the scan is in the Log");
    assert!(
        scan_line.text.contains("4-byte whole number"),
        "{}",
        scan_line.text
    );
    assert!(!scan_line.text.contains("u32"), "{}", scan_line.text);
}

#[test]
fn claude_is_told_which_engine_the_game_uses() {
    let (st, server) = start();
    let p = server.port();
    let game = std::sync::Arc::new(caelbit_core::fake::FakeProcess::new());
    game.add_module("Wrath.exe", 0x7FF6_0000_0000, 0x1000);
    game.add_module("UnityPlayer.dll", 0x7FFA_1000_0000, 0x1000);
    game.add_module("mono-2.0-bdwgc.dll", 0x7FFA_2000_0000, 0x1000);
    st.attach_program(game, "Wrath.exe");
    let attached = ok(p, "caelbit_status", json!({}))["attached"].clone();
    assert_eq!(attached["name"], "Wrath.exe");
    assert_eq!(attached["engine"], "Unity (Mono)");
}

#[test]
fn claude_can_choose_a_program_by_name() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let t = Target::start();
    let (_st, server) = start();
    let p = server.port();

    let list = ok(
        p,
        "caelbit_list_programs",
        json!({ "filter": "testtarget" }),
    );
    let programs = list["programs"].as_array().unwrap();
    assert!(programs.iter().any(|x| x["pid"] == t.pid()), "{list}");
    assert!(programs.iter().all(|x| x["name"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("testtarget")));

    let out = ok(p, "caelbit_attach", json!({ "name": "testtarget" }));
    assert_eq!(out["pid"], t.pid());

    let msg = err(
        p,
        "caelbit_attach",
        json!({ "name": "no-such-game-anywhere" }),
    );
    assert!(msg.contains("no-such-game-anywhere"), "{msg}");

    ok(p, "caelbit_detach", json!({}));
    assert_eq!(ok(p, "caelbit_status", json!({}))["attached"], json!(null));
}

#[test]
fn claude_can_read_and_write_memory_and_undo_the_write() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut t = Target::start();
    let (_st, server) = start();
    let p = server.port();
    ok(p, "caelbit_attach", json!({ "pid": t.pid() }));

    let mem = ok(
        p,
        "caelbit_read_memory",
        json!({ "address": t.hex("gold"), "value_type": "u32", "count": 1 }),
    );
    assert_eq!(mem["values"][0]["value"], "734551");
    assert_eq!(parse_addr(&mem["values"][0]["address"]), t.addr("gold"));

    let raw = ok(
        p,
        "caelbit_read_memory",
        json!({ "address": t.hex("gold"), "length": 4 }),
    );
    assert_eq!(raw["hex"], "57 35 0B 00");

    let w = ok(
        p,
        "caelbit_write_memory",
        json!({ "address": t.hex("gold"), "value_type": "u32", "value": "42" }),
    );
    assert_eq!(t.gold(), 42);
    ok(
        p,
        "caelbit_undo_change",
        json!({ "change_id": w["change_id"] }),
    );
    assert_eq!(t.gold(), 734551);

    let msg = err(
        p,
        "caelbit_read_memory",
        json!({ "address": "10", "length": 4 }),
    );
    assert!(msg.to_lowercase().contains("read"), "{msg}");
}

#[test]
fn claude_can_step_a_scan_back_and_start_over() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut t = Target::start();
    let (_st, server) = start();
    let p = server.port();
    ok(p, "caelbit_attach", json!({ "pid": t.pid() }));

    let first = ok(
        p,
        "caelbit_scan_first",
        json!({ "value_type": "u32", "scan_type": "exact", "value": "734551" }),
    )["found"]
        .as_u64()
        .unwrap();
    t.cmd("gold 100");
    let next = ok(p, "caelbit_scan_next", json!({ "scan_type": "decreased" }))["found"]
        .as_u64()
        .unwrap();
    assert!(next >= 1 && next < first);

    let back = ok(p, "caelbit_scan_undo", json!({}));
    assert_eq!(back["found"], first);

    ok(p, "caelbit_scan_reset", json!({}));
    assert_eq!(ok(p, "caelbit_status", json!({}))["scan"], json!(null));
    let msg = err(p, "caelbit_scan_next", json!({ "scan_type": "changed" }));
    assert!(msg.to_lowercase().contains("first scan"), "{msg}");
}

#[test]
fn claude_can_rename_and_remove_table_entries() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let t = Target::start();
    let (_st, server) = start();
    let p = server.port();
    ok(p, "caelbit_attach", json!({ "pid": t.pid() }));

    let id = ok(
        p,
        "caelbit_table_add",
        json!({ "address": t.hex("gold"), "value_type": "u32" }),
    )["id"]
        .as_u64()
        .unwrap();
    ok(
        p,
        "caelbit_table_update",
        json!({ "id": id, "name": "Gold", "group": "Money" }),
    );
    let e = ok(p, "caelbit_table_list", json!({}))["entries"][0].clone();
    assert_eq!(e["name"], "Gold");
    assert_eq!(e["group"], "Money");

    ok(p, "caelbit_table_delete", json!({ "ids": [id] }));
    assert_eq!(
        ok(p, "caelbit_table_list", json!({}))["entries"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let msg = err(
        p,
        "caelbit_table_set_value",
        json!({ "ids": [id], "value": "1" }),
    );
    assert!(msg.to_lowercase().contains("no longer"), "{msg}");
}

#[test]
fn claude_gets_the_names_for_values_and_can_set_a_value_by_its_name() {
    use caelbit_core::table::{Entry, ValueNames};
    use caelbit_core::value::ValueType;
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut t = Target::start();
    let (st, server) = start();
    let p = server.port();
    ok(p, "caelbit_attach", json!({ "pid": t.pid() }));
    let gold = t.gold().to_string();

    // an entry with names of its own, and two that name lists of the table's
    let mut own = Entry::new("Gold", ValueType::U32, &t.hex("gold"));
    own.values = ValueNames::of(&[
        (gold.as_str(), "What you start with"),
        ("5", "A handful"),
        ("9000", "Rich"),
    ]);
    let own = st.entry_add(own);
    let mut shared = Entry::new("Gold again", ValueType::U32, &t.hex("gold"));
    shared.list = Some("Amounts".into());
    st.entry_add(shared);
    st.table_set_list("Amounts", ValueNames::of(&[("5", "Five")]))
        .unwrap();
    let mut long = Entry::new("Gold as an item", ValueType::U32, &t.hex("gold"));
    long.list = Some("Items".into());
    st.entry_add(long);
    let items: Vec<(String, String)> = (0..250)
        .map(|i| (i.to_string(), format!("Item {i}")))
        .collect();
    st.table_set_list("Items", ValueNames::new(items)).unwrap();

    let out = ok(p, "caelbit_table_list", json!({}));
    let e = &out["entries"][0];
    assert_eq!(e["value"], gold.as_str(), "the number is always there");
    assert_eq!(e["value_name"], "What you start with");
    assert_eq!(
        e["names_for_values"],
        json!({ gold.as_str(): "What you start with", "5": "A handful", "9000": "Rich" })
    );
    assert!(e["value_list"].is_null(), "{e}");
    let e = &out["entries"][1];
    assert_eq!(e["value_list"], "Amounts");
    assert!(
        e["value_name"].is_null() && e["names_for_values"].is_null(),
        "{e}"
    );
    assert_eq!(out["value_lists"]["Amounts"], json!({ "5": "Five" }));
    // a long list isn't sent whole each time: its first 200 names, and a line saying so
    let items = out["value_lists"]["Items"].as_object().unwrap();
    assert_eq!(items.len(), 200);
    assert!(items.contains_key("199") && !items.contains_key("200"));
    assert!(
        out["note"].as_str().unwrap().contains("first 200"),
        "{}",
        out["note"]
    );

    // a name sets the number it stands for
    ok(
        p,
        "caelbit_table_set_value",
        json!({ "ids": [own], "value": "Rich" }),
    );
    assert_eq!(t.gold(), 9000);
    let e = ok(p, "caelbit_table_list", json!({}))["entries"][0].clone();
    assert_eq!(
        (e["value"].as_str(), e["value_name"].as_str()),
        (Some("9000"), Some("Rich"))
    );
    // (the long list still names what is past its first 200: nothing is cut in CaelBit itself)
    ok(
        p,
        "caelbit_table_set_value",
        json!({ "ids": [own], "value": "249" }),
    );
    assert_eq!(
        ok(p, "caelbit_table_list", json!({}))["entries"][2]["value_name"],
        "Item 249"
    );
    // a number that isn't on the list still goes in, and has no name
    ok(
        p,
        "caelbit_table_set_value",
        json!({ "ids": [own], "value": "12" }),
    );
    assert_eq!(t.gold(), 12);
    assert!(ok(p, "caelbit_table_list", json!({}))["entries"][0]["value_name"].is_null());
    let msg = err(
        p,
        "caelbit_table_set_value",
        json!({ "ids": [own], "value": "plenty" }),
    );
    assert!(msg.contains("names on this entry's list"), "{msg}");

    // a table without lists says nothing about them
    let (_st2, server2) = start();
    let out = ok(server2.port(), "caelbit_table_list", json!({}));
    assert!(
        out.get("value_lists").is_none() && out.get("note").is_none(),
        "{out}"
    );
}

#[test]
fn claude_works_in_the_games_numbers_where_an_entry_has_a_multiplier() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut t = Target::start();
    let (_st, server) = start();
    let p = server.port();
    ok(p, "caelbit_attach", json!({ "pid": t.pid() }));
    let gold = json!({ "address": t.hex("gold"), "value_type": "u32", "name": "Gold" });
    let with = |more: Value| {
        let mut args = gold.clone();
        for (k, v) in more.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    };
    let entries = || ok(p, "caelbit_table_list", json!({}))["entries"].clone();

    // both ways of adding: a plain address, and a chain that starts from one
    let id = ok(p, "caelbit_table_add", with(json!({ "multiplier": 100 })))["id"].clone();
    let chain = with(json!({ "address": format!("{}+0", t.hex("gold")), "multiplier": "1000" }));
    ok(p, "caelbit_table_add", chain);
    let plain = ok(p, "caelbit_table_add", gold.clone())["id"].clone();
    let list = entries();
    assert_eq!(list[0]["value"], "7345.51");
    assert_eq!(list[0]["multiplier"], 100);
    assert_eq!(list[0]["in_memory"], "734551");
    assert_eq!(list[1]["value"], "734.551");
    assert_eq!(list[2]["value"], "734551");
    assert!(
        list[2]["multiplier"].is_null() && list[2]["in_memory"].is_null(),
        "{list}"
    );

    ok(
        p,
        "caelbit_table_set_value",
        json!({ "ids": [id], "value": "12.5" }),
    );
    assert_eq!(t.gold(), 1250);

    // an entry can get one later, and lose it again
    let update = |args: Value| ok(p, "caelbit_table_update", args);
    update(json!({ "id": plain, "multiplier": 10 }));
    assert_eq!(entries()[2]["value"], "125");
    update(json!({ "id": plain, "notes": "Ten times the game's number" }));
    assert_eq!(entries()[2]["value"], "125", "it stays until it is changed");
    update(json!({ "id": plain, "multiplier": 1 }));
    assert_eq!(entries()[2]["value"], "1250");
    assert!(entries()[2]["multiplier"].is_null());

    // what can't be is said, and changes nothing
    let msg = err(
        p,
        "caelbit_table_update",
        json!({ "id": id, "hex": true, "name": "Money" }),
    );
    assert!(msg.contains("multiplier can't be shown as hex"), "{msg}");
    let msg = err(
        p,
        "caelbit_table_update",
        json!({ "id": id, "multiplier": 0, "name": "Money" }),
    );
    assert!(msg.contains("a number above 0"), "{msg}");
    assert_eq!(entries()[0]["name"], "Gold");
    for (more, said) in [
        (json!({ "multiplier": -5 }), "a number above 0"),
        (
            json!({ "multiplier": 100, "value_type": "string", "length": 4 }),
            "only for numbers",
        ),
    ] {
        let msg = err(p, "caelbit_table_add", with(more));
        assert!(msg.contains(said), "{msg}");
    }
    let msg = err(
        p,
        "caelbit_table_update",
        json!({ "id": id, "value_type": "bytes", "multiplier": 100 }),
    );
    assert!(msg.contains("only for numbers"), "{msg}");
    assert_eq!(entries().as_array().unwrap().len(), 3);
    // (an entry that becomes text loses its multiplier without a word, as in the window)
    update(json!({ "id": id, "value_type": "bytes" }));
    assert!(entries()[0]["multiplier"].is_null());
}

#[test]
fn claude_can_pointer_scan_and_add_a_chain_to_the_table() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let t = Target::start();
    let (_st, server) = start();
    let p = server.port();
    let game = ok(p, "caelbit_attach", json!({ "pid": t.pid() }))["name"]
        .as_str()
        .unwrap()
        .to_string();

    // chains can start in any program file (on Windows, system files too); only_modules keeps
    // the ones that start in the game's own file
    let everywhere = ok(
        p,
        "caelbit_pointer_scan",
        json!({ "address": t.hex("gold"), "value_type": "u32", "max_steps": 3, "max_offset": 512 }),
    );
    let out = ok(
        p,
        "caelbit_pointer_scan",
        json!({ "address": t.hex("gold"), "value_type": "u32", "max_steps": 3, "max_offset": 512, "only_modules": [game] }),
    );
    assert!(out["found"].as_u64().unwrap() >= 1, "{out}");
    assert!(
        out["found"].as_u64().unwrap() <= everywhere["found"].as_u64().unwrap(),
        "{out} {everywhere}"
    );

    let res = ok(p, "caelbit_pointer_results", json!({}));
    let rows = res["rows"].as_array().unwrap();
    assert!(
        rows.iter()
            .all(|r| r["chain"].as_str().unwrap().contains(&game)),
        "{res}"
    );
    let row = &rows[0];
    assert_eq!(row["value"], "734551");

    let kept = ok(
        p,
        "caelbit_pointer_filter",
        json!({ "mode": "value", "text": "734551" }),
    );
    assert!(kept["remaining"].as_u64().unwrap() >= 1);

    let id = ok(
        p,
        "caelbit_pointer_add_to_table",
        json!({ "index": 0, "name": "Gold (pointer)" }),
    )["id"]
        .as_u64()
        .unwrap();
    let list = ok(p, "caelbit_table_list", json!({}));
    let e = list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == id)
        .expect("added")
        .clone();
    assert_eq!(e["name"], "Gold (pointer)");
    assert_eq!(e["value"], "734551");
}

#[test]
fn a_slow_scan_does_not_keep_claude_waiting_for_ever() {
    // The programs Claude runs in give up on a tool after about a minute. So a scan tool answers
    // "still running" after wait_seconds at the latest, and caelbit_status can wait for the rest.
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let t = Target::start();
    let (_st, server) = start();
    let p = server.port();
    ok(p, "caelbit_attach", json!({ "pid": t.pid() }));

    // with no waiting at all, the scan is either done already or reported as still running
    let out = ok(
        p,
        "caelbit_scan_first",
        json!({ "value_type": "u32", "scan_type": "exact", "value": "734551", "wait_seconds": 0 }),
    );
    assert!(
        out["still_running"] == true || out["found"].is_u64(),
        "{out}"
    );

    let status = ok(p, "caelbit_status", json!({ "wait_seconds": 30 }));
    assert!(
        status["running_job"].is_null(),
        "waited for the scan: {status}"
    );
    assert!(status["scan"]["found"].as_u64().unwrap() >= 2, "{status}");

    // no tool can be asked to wait longer than 50 seconds
    let list = modern(p, "tools/list", json!({})).json();
    for name in [
        "caelbit_status",
        "caelbit_scan_first",
        "caelbit_scan_next",
        "caelbit_pointer_scan",
    ] {
        let tool = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()
            .clone();
        let wait = &tool["inputSchema"]["properties"]["wait_seconds"];
        assert!(
            wait["maximum"].as_u64().map(|m| m <= 50).unwrap_or(false),
            "{name}: {wait}"
        );
    }
}
