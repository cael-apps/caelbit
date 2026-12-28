//! The whole app (everything the window can do) against a real running program: the `testtarget`
//! stand-in game from caelbit-core. Runs on Linux and on Windows (also under Wine).
//!
//! Build the test program first:  cargo build -p caelbit-core --bin testtarget
use caelbit_app::background::{tick_once, HotkeyRunner};
use caelbit_app::state::EntryPatch;
use caelbit_app::AppState;
use caelbit_core::pointer::PointerScanOptions;
use caelbit_core::scan::{ScanKind, ScanOptions};
use caelbit_core::table::{Entry, FreezeKind, Hotkey, HotkeyAction};
use caelbit_core::value::ValueType;
use std::cell::RefCell;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

const VK_CONTROL: u32 = 0x11;
const VK_F1: u32 = 0x70;
const VK_F2: u32 = 0x71;
const VK_F5: u32 = 0x74;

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
    info: serde_json::Value,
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
        let info: serde_json::Value = serde_json::from_str(&line).unwrap();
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
        let v: serde_json::Value = serde_json::from_str(self.cmd("get").trim()).unwrap();
        v["gold"].as_u64().unwrap()
    }
    fn gold_and_copy(&mut self) -> (u64, u64) {
        let v: serde_json::Value = serde_json::from_str(self.cmd("get").trim()).unwrap();
        (
            v["gold"].as_u64().unwrap(),
            v["gold_copy"].as_u64().unwrap(),
        )
    }
    fn health(&mut self) -> f64 {
        let v: serde_json::Value = serde_json::from_str(self.cmd("get").trim()).unwrap();
        v["health"].as_f64().unwrap()
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn u32_opts() -> ScanOptions {
    ScanOptions {
        value_type: ValueType::U32,
        aligned: true,
        writable_only: true,
        include_mapped: false,
    }
}

fn wait(st: &AppState) -> caelbit_app::state::JobOut {
    let j = st.wait_job(Duration::from_secs(60)).expect("a job");
    assert!(!j.running, "job still running after 60 s");
    j
}

/// Simulated keyboard for the hotkey watcher.
struct Keys(RefCell<HashSet<u32>>);
impl Keys {
    fn new() -> Self {
        Keys(RefCell::new(HashSet::new()))
    }
    fn set(&self, keys: &[u32]) {
        *self.0.borrow_mut() = keys.iter().copied().collect();
    }
    fn down(&self) -> impl Fn(u32) -> bool + '_ {
        move |vk| self.0.borrow().contains(&vk)
    }
}

/// Press and release a key combination once.
fn press(runner: &mut HotkeyRunner, st: &AppState, keys: &Keys, combo: &[u32]) {
    keys.set(&[]);
    runner.poll(st, &keys.down(), false);
    keys.set(combo);
    runner.poll(st, &keys.down(), false);
    keys.set(&[]);
    runner.poll(st, &keys.down(), false);
}

#[test]
fn full_session_with_a_real_program() {
    let mut t = Target::start();
    let gold = t.addr("gold");
    let static_addr = t.addr("static");
    let st = Arc::new(AppState::new());

    // ---- attach
    let info = st.attach(t.pid()).unwrap();
    assert!(
        info.name.to_lowercase().starts_with("testtarget"),
        "{}",
        info.name
    );
    assert_eq!(info.bits, 64);
    let module = {
        let ctx = st.host.addr.lock().unwrap();
        ctx.modules
            .iter()
            .find(|m| m.contains(static_addr))
            .expect("module with the static pointer")
            .clone()
    };
    assert!(st.status().attached.is_some());

    // ---- scanning: first, next, and the guard against comparing scans as a first scan
    assert!(st.scan_start(true, u32_opts(), ScanKind::Changed).is_err());
    st.scan_start(
        true,
        u32_opts(),
        ScanKind::Exact {
            value: "734551".into(),
        },
    )
    .unwrap();
    assert!(
        st.scan_start(true, u32_opts(), ScanKind::Unknown).is_err(),
        "a second job must wait"
    );
    let j = wait(&st);
    assert!(j.error.is_none(), "{:?}", j.error);
    let res = st.scan_results(0, 2000);
    assert_eq!(res.value_type, Some(ValueType::U32));
    let row = res
        .rows
        .iter()
        .find(|r| r.addr == gold)
        .expect("gold among the first results");
    assert_eq!(row.value.as_deref(), Some("734551"));
    t.cmd("gold 734600");
    st.scan_start(
        false,
        u32_opts(),
        ScanKind::IncreasedBy { value: "49".into() },
    )
    .unwrap();
    wait(&st);
    let res = st.scan_results(0, 100);
    assert_eq!(res.total, 1, "rows: {:?}", res.rows);
    assert_eq!(res.rows[0].addr, gold);
    assert_eq!(res.rows[0].value.as_deref(), Some("734600"));
    assert_eq!(st.status().scan_passes, 2);

    // ---- table entry from a result, writing and freezing
    let id = st.entry_add_address(gold, ValueType::U32, Some("Gold"), None);
    let v = st.table_values().into_iter().find(|v| v.id == id).unwrap();
    assert_eq!(v.value.as_deref(), Some("734600"));
    assert_eq!(v.addr, Some(gold));
    st.set_value(id, "1234").unwrap();
    assert_eq!(t.gold(), 1234);
    assert!(st.set_value(id, "lots").is_err());
    st.set_freeze(id, true).unwrap();
    t.cmd("gold 5");
    tick_once(&st, 1);
    assert_eq!(t.gold(), 1234, "frozen value restored by the ticker");
    st.set_value(id, "2000").unwrap(); // changing a frozen value keeps it frozen at the new value
    t.cmd("gold 5");
    tick_once(&st, 2);
    assert_eq!(t.gold(), 2000);
    st.set_freeze(id, false).unwrap();
    t.cmd("gold 6");
    tick_once(&st, 3);
    assert_eq!(t.gold(), 6);
    st.nudge(id, "10", true).unwrap();
    assert_eq!(t.gold(), 16);
    st.nudge(id, "100", false).unwrap();
    assert_eq!(t.gold(), 0, "unsigned values stop at zero");
    t.cmd("gold 6");

    // ---- hotkeys
    let mut e = st
        .table_get()
        .entries
        .into_iter()
        .find(|x| x.id == id)
        .unwrap()
        .entry;
    e.hotkeys = vec![
        Hotkey {
            keys: "Ctrl+F1".into(),
            action: HotkeyAction::Increase,
            value: Some("10".into()),
        },
        Hotkey {
            keys: "F5".into(),
            action: HotkeyAction::ToggleFreeze,
            value: None,
        },
    ];
    st.entry_update(id, e).unwrap();
    let keys = Keys::new();
    let mut runner = HotkeyRunner::new();
    press(&mut runner, &st, &keys, &[VK_CONTROL, VK_F1]);
    assert_eq!(t.gold(), 16);
    // holding the keys doesn't repeat
    keys.set(&[VK_CONTROL, VK_F1]);
    runner.poll(&st, &keys.down(), false);
    runner.poll(&st, &keys.down(), false);
    assert_eq!(t.gold(), 26);
    keys.set(&[]);
    runner.poll(&st, &keys.down(), false);
    // F1 without Ctrl is a different combination
    press(&mut runner, &st, &keys, &[VK_F1]);
    assert_eq!(t.gold(), 26);
    // nothing happens while CaelBit's own window is in front
    keys.set(&[]);
    runner.poll(&st, &keys.down(), true);
    keys.set(&[VK_CONTROL, VK_F1]);
    runner.poll(&st, &keys.down(), true);
    keys.set(&[]);
    runner.poll(&st, &keys.down(), true);
    assert_eq!(t.gold(), 26);
    press(&mut runner, &st, &keys, &[VK_F5]);
    assert!(
        st.table_values()
            .iter()
            .find(|v| v.id == id)
            .unwrap()
            .frozen
    );
    t.cmd("gold 1");
    tick_once(&st, 4);
    assert_eq!(t.gold(), 26);
    press(&mut runner, &st, &keys, &[VK_F5]);
    assert!(
        !st.table_values()
            .iter()
            .find(|v| v.id == id)
            .unwrap()
            .frozen
    );

    // ---- pointer scan, add, filter
    let popts = PointerScanOptions {
        max_depth: 3,
        max_offset: 0x200,
        ..Default::default()
    };
    st.pointer_scan_start(gold, popts, ValueType::U32).unwrap();
    let j = wait(&st);
    assert!(j.error.is_none(), "{:?}", j.error);
    let pr = st.pointer_results(0, 1000);
    assert!(pr.total > 0);
    let want_base = format!("{}+0x{:X}", module.name, static_addr - module.base);
    let chain = pr
        .rows
        .iter()
        .find(|r| r.base == want_base && r.offsets == ["0x40", "0x18"])
        .unwrap_or_else(|| {
            panic!(
                "chain {want_base} 40 18 not among {:?}",
                &pr.rows[..pr.rows.len().min(10)]
            )
        });
    assert_eq!(chain.points_to, Some(gold));
    assert_eq!(chain.value.as_deref(), Some("26"));
    let pid = st.pointer_add(chain.index, "Gold (pointer)").unwrap();
    let v = st.table_values().into_iter().find(|v| v.id == pid).unwrap();
    assert_eq!(v.addr, Some(gold));
    t.cmd("gold 4321");
    let before = st.pointer_results(0, 1).total;
    let kept = st.pointer_filter("value", "4321").unwrap();
    assert!(kept >= 1 && kept <= before);
    let kept2 = st.pointer_filter("address", &format!("{gold:X}")).unwrap();
    assert!(kept2 >= 1);
    assert!(st.pointer_filter("address", "not hex").is_err());

    // ---- Cheat Engine table import
    let dir = tempfile::tempdir().unwrap();
    let ct = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<CheatTable CheatEngineTableVersion="45">
  <CheatEntries>
    <CheatEntry>
      <ID>1</ID><Description>"Stats"</Description><GroupHeader>1</GroupHeader>
      <CheatEntries>
        <CheatEntry>
          <ID>2</ID><Description>"Gold (CE)"</Description><VariableType>4 Bytes</VariableType>
          <Address>"{m}"+{off:X}</Address>
          <Offsets><Offset>18</Offset><Offset>40</Offset></Offsets>
        </CheatEntry>
      </CheatEntries>
    </CheatEntry>
    <CheatEntry><ID>3</ID><Description>"God mode"</Description><VariableType>Auto Assembler Script</VariableType><AssemblerScript>[ENABLE]</AssemblerScript></CheatEntry>
  </CheatEntries>
</CheatTable>"#,
        m = module.name,
        off = static_addr - module.base
    );
    let ct_path = dir.path().join("Test Game.CT");
    std::fs::write(&ct_path, ct).unwrap();
    let imp = st.ct_import_path(&ct_path).unwrap();
    assert_eq!(imp.report.imported, 1);
    assert_eq!(imp.report.skipped_scripts, 1);
    let tbl = st.table_get();
    let ce = tbl
        .entries
        .iter()
        .find(|e| e.entry.name == "Gold (CE)")
        .unwrap();
    assert_eq!(ce.entry.group.as_deref(), Some("Stats"));
    let v = st
        .table_values()
        .into_iter()
        .find(|v| v.id == ce.id)
        .unwrap();
    assert_eq!((v.addr, v.value.as_deref()), (Some(gold), Some("4321")));
    let zip = dir.path().join("zipped.CT");
    std::fs::write(&zip, b"PK\x03\x04rest").unwrap();
    assert!(st.ct_import_path(&zip).unwrap_err().contains("compressed"));

    // ---- extensions
    let script = format!(
        r#"
        ui_button("Max gold", "max_gold");
        ui_toggle("Lock gold at 777", "lock");
        ui_number("Set gold", "set_gold");
        ui_label("Gold now", "gold_now");
        bind_key("Ctrl+F2", "max_gold");
        fn gold() {{ follow(module_base("{m}") + {off}, [0x40, 0x18]) }}
        fn max_gold() {{ write_u32(gold(), 999999); this.presses = (this.presses ?? 0) + 1; }}
        fn lock(on) {{ this.locked = on; }}
        fn set_gold(v) {{ write_u32(gold(), parse_int(v)); }}
        fn gold_now() {{ read_u32(gold()) }}
        fn on_tick() {{ if this.locked == true {{ write_u32(gold(), 777); }} }}
        fn on_detach() {{ log("detached, presses: " + this.presses); }}
        "#,
        m = module.name,
        off = static_addr - module.base
    );
    let ext_path = dir.path().join("helper.rhai");
    std::fs::write(&ext_path, script).unwrap();
    st.ext_add_path(&ext_path).unwrap();
    assert!(st.ext_add_path(&ext_path).is_err(), "no duplicates");
    let es = st.ext_state();
    assert_eq!(es.len(), 1);
    assert!(!es[0].enabled, "extensions start turned off");
    assert!(st.ext_invoke(0, 0, None).is_err());
    st.ext_enable(0, true).unwrap();
    let es = st.ext_state();
    assert_eq!(es[0].controls.len(), 4);
    assert_eq!(
        es[0].keys,
        vec![("Ctrl+F2".to_string(), "max_gold".to_string())]
    );
    st.ext_invoke(0, 0, None).unwrap();
    assert_eq!(t.gold(), 999999);
    st.ext_invoke(0, 2, Some("31337".into())).unwrap();
    assert_eq!(t.gold(), 31337);
    assert!(st.ext_invoke(0, 2, Some("abc".into())).is_err());
    tick_once(&st, 5); // refreshes labels
    let label = match &st.ext_state()[0].controls[3] {
        caelbit_core::script::Control::Label { text, .. } => text.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(label, "31337");
    st.ext_invoke(0, 1, Some("true".into())).unwrap();
    tick_once(&st, 6);
    assert_eq!(t.gold(), 777, "on_tick holds the value");
    st.ext_invoke(0, 1, Some("false".into())).unwrap();
    press(&mut runner, &st, &keys, &[VK_CONTROL, VK_F2]);
    assert_eq!(t.gold(), 999999, "extension hotkey");

    // a broken script reports its error and stays off
    let bad = dir.path().join("broken.rhai");
    std::fs::write(&bad, "fn oops( { }").unwrap();
    st.ext_add_path(&bad).unwrap();
    let err = st.ext_enable(1, true).unwrap_err();
    assert!(!err.is_empty());
    assert!(st.ext_state()[1].error.is_some());
    // a script that fails in on_tick is turned off with the error shown
    let failing = dir.path().join("failing.rhai");
    std::fs::write(&failing, "fn on_tick() { throw \"boom\"; }").unwrap();
    st.ext_add_path(&failing).unwrap();
    st.ext_enable(2, true).unwrap();
    tick_once(&st, 7);
    let es = st.ext_state();
    assert!(
        !es[2].enabled && es[2].error.as_deref().unwrap_or("").contains("boom"),
        "{:?}",
        es[2].error
    );
    assert!(es[0].enabled, "the healthy extension keeps running");
    st.ext_remove(2).unwrap();
    st.ext_remove(1).unwrap();

    // ---- save and reopen
    st.table_set_info("Test game".into(), Some(info.name.clone()), None, None);
    let table_path = dir.path().join("Test game.toml");
    st.table_save_path(&table_path).unwrap();
    assert!(!st.status().table_dirty);
    let text = std::fs::read_to_string(&table_path).unwrap();
    assert!(
        text.contains("file = \"helper.rhai\""),
        "extension stored next to the table:\n{text}"
    );
    let n_entries = st.table_get().entries.len();
    let opened = st.table_open_path(&table_path).unwrap();
    assert_eq!(opened.entries.len(), n_entries);
    assert_eq!(opened.name, "Test game");
    let es = st.ext_state();
    assert_eq!(es.len(), 1);
    assert!(
        !es[0].enabled,
        "extensions are off again after opening a table"
    );
    assert_eq!(PathBuf::from(&es[0].path), ext_path);
    let ce = opened
        .entries
        .iter()
        .find(|e| e.entry.name == "Gold (CE)")
        .unwrap();
    assert_eq!(
        st.table_values()
            .into_iter()
            .find(|v| v.id == ce.id)
            .unwrap()
            .addr,
        Some(gold)
    );
    st.ext_enable(0, true).unwrap();

    // ---- entry editing helpers
    let ids: Vec<u64> = st.table_get().entries.iter().map(|e| e.id).collect();
    st.entry_move(ids[0], 1).unwrap();
    assert_eq!(st.table_get().entries[1].id, ids[0]);
    st.entry_delete(&[ids[0]]);
    assert_eq!(st.table_get().entries.len(), ids.len() - 1);
    let mut manual = Entry::new(
        "By hand",
        ValueType::U32,
        &format!("[{}+{:X}]+40", module.name, static_addr - module.base),
    );
    manual.offsets = vec![caelbit_core::address::HexNum(0x18)];
    let pv = st.entry_preview(&manual);
    assert_eq!(pv.addr, Some(gold), "{pv:?}");
    let bad_entry = Entry::new("Bad", ValueType::U32, "nosuchmodule.exe+10");
    assert!(st.entry_preview(&bad_entry).error.is_some());

    // ---- the program closes
    drop(t);
    let mut detached = false;
    for n in 0..100 {
        tick_once(&st, 100 + n);
        if st.status().attached.is_none() {
            detached = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(detached, "closing the program should detach");
    let log = st.log_since(0);
    assert!(log.iter().any(|l| l.text.contains("The program closed")));
    assert!(
        log.iter().any(|l| l.text.starts_with("detached, presses")),
        "on_detach ran"
    );
    assert!(st.table_values().iter().all(|v| v.value.is_none()));
    assert!(st.scan_results(0, 10).rows.is_empty());
    assert!(st.set_value(ids[1], "1").is_err());
}

#[test]
fn cancel_a_scan_keeps_the_old_results() {
    let t = Target::start();
    let st = Arc::new(AppState::new());
    st.attach(t.pid()).unwrap();
    st.scan_start(
        true,
        u32_opts(),
        ScanKind::Exact {
            value: "734551".into(),
        },
    )
    .unwrap();
    wait(&st);
    let count = st.status().scan_count.unwrap();
    st.scan_start(false, u32_opts(), ScanKind::Unchanged)
        .unwrap();
    st.job_cancel();
    let j = wait(&st);
    // the scan may finish before the cancel lands on a small program; either way results stay usable
    if let Some(e) = j.error {
        assert!(e.to_lowercase().contains("cancel"));
        assert_eq!(st.status().scan_count, Some(count));
    }
    assert!(st.status().scan_count.is_some());
    st.scan_reset().unwrap();
    assert_eq!(st.status().scan_count, None);
}

/// The JSON the window sends must fit the Rust types (Tauri decodes each argument with serde).
#[test]
fn window_payloads_fit_the_rust_types() {
    let e: Entry = serde_json::from_str(r#"{"name":"Gold","type":"u32","length":null,"address":"CrimsonDesert.exe+0x1234","pattern":null,"offsets":["18"],"copies":["0x4E3099541A0","[CrimsonDesert.exe+10]+8"],"group":null,"hex":false,"step":null,"hotkey":[{"keys":"Ctrl+Shift+F5","action":"toggle_freeze","value":null}],"notes":null}"#).unwrap();
    assert_eq!(e.offsets_i64(), vec![0x18]);
    assert_eq!(e.copies.len(), 2);
    assert_eq!(e.hotkeys[0].action, HotkeyAction::ToggleFreeze);
    let p: Entry = serde_json::from_str(r#"{"name":"Health","type":"f32","length":null,"address":null,"pattern":{"bytes":"F3 0F 10 05 ?? ?? ?? ??","module":null,"rip_disp":3,"add":"10"},"offsets":["-8"],"group":"Player","hex":false,"step":null,"hotkey":[],"notes":null}"#).unwrap();
    let pat = p.pattern.clone().unwrap();
    assert_eq!(
        (pat.rip_disp, pat.rip_end, pat.add.0),
        (Some(3), None, 0x10)
    );
    assert_eq!(p.offsets_i64(), vec![-8]);
    let t: Entry = serde_json::from_str(r#"{"name":"Name","type":"string","length":32,"address":"[game.exe+10]+80","pattern":null,"offsets":[],"group":null,"hex":false,"step":null,"hotkey":[{"keys":"Num5","action":"set","value":"Kliff"}],"notes":"x"}"#).unwrap();
    assert_eq!(t.byte_len(), 32);
    assert_eq!(
        t.freeze,
        FreezeKind::Hold,
        "an entry sent without the setting holds"
    );
    let f: Entry = serde_json::from_str(
        r#"{"name":"Health","type":"f32","address":"1000","freeze":"no_drop"}"#,
    )
    .unwrap();
    assert_eq!(f.freeze, FreezeKind::NoDrop);
    assert_eq!(serde_json::to_value(&f).unwrap()["freeze"], "no_drop");
    let o: ScanOptions = serde_json::from_str(
        r#"{"value_type":"f64","aligned":false,"writable_only":true,"include_mapped":true}"#,
    )
    .unwrap();
    assert_eq!(o.value_type, ValueType::F64);
    for k in [
        r#"{"kind":"exact","value":"100"}"#,
        r#"{"kind":"between","low":"1","high":"5"}"#,
        r#"{"kind":"increased_by","value":"1"}"#,
        r#"{"kind":"unknown"}"#,
        r#"{"kind":"unchanged"}"#,
    ] {
        let _: ScanKind = serde_json::from_str(k).unwrap_or_else(|e| panic!("{k}: {e}"));
    }
    let po: PointerScanOptions = serde_json::from_str(
        r#"{"max_depth":5,"max_offset":8192,"max_results":20000,"modules":["Game.exe"]}"#,
    )
    .unwrap();
    assert_eq!(
        (po.max_depth, po.max_offset, po.max_visits),
        (5, 0x2000, PointerScanOptions::default().max_visits)
    );
    // what the window reads back
    let st = AppState::new();
    let id = st.entry_add(p.clone());
    let out = serde_json::to_value(st.table_get()).unwrap();
    let ent = &out["entries"][0];
    assert_eq!(ent["id"], id);
    assert_eq!(ent["entry"]["type"], "f32");
    assert_eq!(ent["entry"]["offsets"][0], "-0x8");
    assert_eq!(ent["entry"]["pattern"]["bytes"], "F3 0F 10 05 ?? ?? ?? ??");
    assert_eq!(ent["frozen"], false);
    let s = serde_json::to_value(st.status()).unwrap();
    for k in [
        "attached",
        "job",
        "log_seq",
        "table_dirty",
        "table_name",
        "scan_count",
        "scan_passes",
        "pointer_count",
    ] {
        assert!(s.get(k).is_some(), "status lacks {k}");
    }
}

#[test]
fn linked_copies_change_and_freeze_together() {
    let mut t = Target::start();
    let gold = t.addr("gold");
    let copy = t.addr("gold_copy");
    let st = Arc::new(AppState::new());
    st.attach(t.pid()).unwrap();

    // several separate entries changed and frozen at once
    let a = st.entry_add_address(gold, ValueType::U32, Some("Gold"), None);
    let b = st.entry_add_address(copy, ValueType::U32, Some("Gold copy"), None);
    assert_eq!(st.entries_set_value(&[a, b], "500").unwrap().warning, None);
    assert_eq!(t.gold_and_copy(), (500, 500));
    assert_eq!(st.entries_freeze(&[a, b], true).unwrap(), None);
    t.cmd("gold 1");
    t.cmd("copy 2");
    tick_once(&st, 1);
    assert_eq!(t.gold_and_copy(), (500, 500));
    st.entries_freeze(&[a, b], false).unwrap();

    // linked into one entry: the first in table order stays, the other becomes its copy
    let id = st.link_copies(&[b, a]).unwrap();
    assert_eq!(id, a);
    let tbl = st.table_get();
    assert_eq!(tbl.entries.len(), 1);
    assert_eq!(tbl.entries[0].entry.copies, vec![format!("0x{copy:X}")]);
    t.cmd("copy 7");
    let v = &st.table_values()[0];
    assert_eq!(v.value.as_deref(), Some("500"));
    assert_eq!(
        (
            v.copies.len(),
            v.copies[0].same,
            v.copies[0].value.as_deref()
        ),
        (1, false, Some("7"))
    );

    // changing, freezing and hotkeys reach every copy
    st.set_value(id, "1234").unwrap();
    assert_eq!(t.gold_and_copy(), (1234, 1234));
    assert!(st.table_values()[0].copies[0].same);
    st.set_freeze(id, true).unwrap();
    t.cmd("gold 3");
    t.cmd("copy 4");
    tick_once(&st, 2);
    assert_eq!(t.gold_and_copy(), (1234, 1234));
    st.set_freeze(id, false).unwrap();
    let mut e = st.table_get().entries[0].entry.clone();
    e.hotkeys = vec![Hotkey {
        keys: "Ctrl+F1".into(),
        action: HotkeyAction::Increase,
        value: Some("6".into()),
    }];
    st.entry_update(id, e).unwrap();
    let keys = Keys::new();
    let mut runner = HotkeyRunner::new();
    press(&mut runner, &st, &keys, &[VK_CONTROL, VK_F1]);
    assert_eq!(t.gold_and_copy(), (1240, 1240));

    // a broken copy doesn't stop the others, and the problem is reported
    let mut e = st.table_get().entries[0].entry.clone();
    e.copies.push("nosuchmodule.exe+10".into());
    st.entry_update(id, e).unwrap();
    let warning = st
        .entries_set_value(&[id], "77")
        .unwrap()
        .warning
        .expect("a warning about the broken copy");
    assert!(warning.contains("nosuchmodule"), "{warning}");
    assert_eq!(t.gold_and_copy(), (77, 77));

    // saved and opened again with its copies, then split back into separate entries
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("copies.toml");
    st.table_save_path(&path).unwrap();
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("copies = ["));
    st.table_open_path(&path).unwrap();
    let id = st.table_get().entries[0].id;
    assert_eq!(st.unlink_copies(id).unwrap().len(), 2);
    let tbl = st.table_get();
    assert_eq!(tbl.entries.len(), 3);
    assert_eq!(tbl.entries[1].entry.name, "Gold (copy 1)");
    assert!(tbl.entries[0].entry.copies.is_empty());
    assert!(st.unlink_copies(id).is_err());

    // only entries of the same type can be linked
    let h = st.entry_add_address(t.addr("health"), ValueType::F32, Some("Health"), None);
    assert!(st.link_copies(&[id, h]).unwrap_err().contains("same type"));
    assert!(st.link_copies(&[id]).is_err());

    // scan results added as one linked entry
    let lid = st
        .entry_add_linked(&[gold, copy], ValueType::U32, Some("Gold x2"))
        .unwrap();
    st.entries_set_value(&[lid], "4321").unwrap();
    assert_eq!(t.gold_and_copy(), (4321, 4321));
    // "12.5" fits the float but not the whole number: the float still changes, with a warning
    let warning = st
        .entries_set_value(&[lid, h], "12.5")
        .unwrap()
        .warning
        .expect("partial");
    assert!(warning.contains("Gold x2"), "{warning}");
    assert_eq!(t.gold_and_copy(), (4321, 4321));
    assert_eq!(
        st.table_values()
            .iter()
            .find(|v| v.id == h)
            .unwrap()
            .value
            .as_deref(),
        Some("12.5")
    );
    // nothing fits: an error
    assert!(st.entries_set_value(&[lid], "lots").is_err());
}

#[test]
fn attaching_says_which_engine_the_game_uses() {
    use caelbit_core::fake::FakeProcess;
    // a Unity game, going by the program files it has loaded
    let game = Arc::new(FakeProcess::new());
    game.add_module("Wrath.exe", 0x7FF6_0000_0000, 0x1000);
    game.add_module("UnityPlayer.dll", 0x7FFA_1000_0000, 0x1000);
    game.add_module("mono-2.0-bdwgc.dll", 0x7FFA_2000_0000, 0x1000);
    let st = AppState::new();
    let info = st.attach_program(game, "Wrath.exe");
    assert_eq!(info.engine.as_deref(), Some("Unity (Mono)"));
    assert_eq!(
        (info.name.as_str(), info.bits, info.modules),
        ("Wrath.exe", 64, 3)
    );
    let line = st
        .log_since(0)
        .into_iter()
        .find(|l| l.text.starts_with("Attached to"))
        .expect("the Log says what was attached");
    assert_eq!(
        line.text,
        format!(
            "Attached to Wrath.exe (pid {}, 64-bit). Game engine: Unity (Mono)",
            info.pid
        )
    );
    assert_eq!(
        serde_json::to_value(st.status()).unwrap()["attached"]["engine"],
        "Unity (Mono)"
    );

    // any other program: nothing is said about an engine
    let t = Target::start();
    let st = AppState::new();
    let info = st.attach(t.pid()).unwrap();
    assert_eq!(info.engine, None);
    let line = st
        .log_since(0)
        .into_iter()
        .find(|l| l.text.starts_with("Attached to"))
        .unwrap();
    assert_eq!(
        line.text,
        format!("Attached to {} (pid {}, 64-bit)", info.name, t.pid())
    );
}

fn speeds(st: &AppState) -> (u32, u32) {
    let s = st.settings_get();
    (s.freeze_ms, s.refresh_ms)
}

#[test]
fn freeze_and_refresh_speed_are_settings_with_limits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let st = AppState::new();
    st.load_settings(path.clone());
    assert_eq!(
        speeds(&st),
        (100, 300),
        "the defaults are what CaelBit has always done"
    );
    assert_eq!(st.freeze_period(), Duration::from_millis(100));

    st.settings_set_speeds(10, 100);
    assert_eq!(speeds(&st), (10, 100));
    assert_eq!(st.freeze_period(), Duration::from_millis(10));
    // limits: frozen values 10 to 100 times a second, shown values 1 to 10 times a second
    st.settings_set_speeds(1, 5);
    assert_eq!(speeds(&st), (10, 100));
    st.settings_set_speeds(5000, 60_000);
    assert_eq!(speeds(&st), (100, 1000));

    // kept across a restart of CaelBit, and saving the other settings leaves them alone
    st.settings_set_speeds(20, 500);
    st.settings_set(false, true, false);
    let st2 = AppState::new();
    st2.load_settings(path.clone());
    assert_eq!(speeds(&st2), (20, 500));
    assert!(!st2.settings_get().ask_attach_on_open);

    // a settings file from an older CaelBit, and one changed by hand to something out of range
    std::fs::write(
        &path,
        r#"{"ask_attach_on_open":true,"ask_open_on_attach":true,"tables":{}}"#,
    )
    .unwrap();
    let st3 = AppState::new();
    st3.load_settings(path.clone());
    assert_eq!(speeds(&st3), (100, 300));
    std::fs::write(&path, r#"{"freeze_ms":0,"refresh_ms":999999}"#).unwrap();
    let st4 = AppState::new();
    st4.load_settings(path.clone());
    assert_eq!(speeds(&st4), (10, 1000));
    assert_eq!(st4.freeze_period(), Duration::from_millis(10));
}

#[test]
fn stays_responsive_with_100_frozen_entries_at_the_fastest_speed() {
    let mut t = Target::start();
    let st = Arc::new(AppState::new());
    st.attach(t.pid()).unwrap();
    st.set_value(
        st.entry_add_address(t.addr("gold"), ValueType::U32, Some("Gold"), None),
        "5000",
    )
    .unwrap();
    // 100 frozen entries: the gold, held, and 99 more spread over the stand-in game's other
    // numbers, with all three ways of freezing
    let places = [
        ("gold_copy", ValueType::U32, FreezeKind::NoDrop),
        ("health", ValueType::F32, FreezeKind::NoRise),
        ("xp", ValueType::I64, FreezeKind::Hold),
    ];
    let mut ids = vec![st.table_get().entries[0].id];
    for i in 1..100 {
        let (place, vt, kind) = places[i % places.len()];
        let id = st.entry_add_address(t.addr(place), vt, Some(&format!("Entry {i}")), None);
        freeze_kind(&st, &[id], kind);
        ids.push(id);
    }
    assert_eq!(st.entries_freeze(&ids, true).unwrap(), None);
    st.settings_set_speeds(10, 100);
    let ticker = st.clone();
    std::thread::spawn(move || caelbit_app::background::run_ticker(ticker));

    // For one second, keep knocking the gold down and count how often it is put back. At the old
    // speed (10 times a second) that can't happen more than about 10 times. Meanwhile what the
    // window asks for must still be answered quickly.
    let started = std::time::Instant::now();
    let (mut put_back, mut slowest) = (0u32, Duration::ZERO);
    while started.elapsed() < Duration::from_secs(1) {
        t.cmd("gold 1");
        if put_back % 5 == 0 {
            let asked = std::time::Instant::now();
            assert_eq!(st.table_values().len(), 100);
            assert!(st.status().attached.is_some());
            slowest = slowest.max(asked.elapsed());
        }
        let waiting = std::time::Instant::now();
        while t.gold() != 5000 {
            assert!(
                waiting.elapsed() < Duration::from_secs(2),
                "the frozen value was never put back"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        put_back += 1;
    }
    assert!(
        put_back >= 20,
        "frozen values were put back only {put_back} times in a second"
    );
    assert!(
        slowest < Duration::from_millis(250),
        "reading the table took {slowest:?}"
    );
}

/// Give entries one of the three ways to freeze, the way the right-click menu does.
fn freeze_kind(st: &AppState, ids: &[u64], kind: FreezeKind) {
    st.entries_patch(
        ids,
        &EntryPatch {
            freeze: Some(kind),
            ..Default::default()
        },
    )
    .unwrap();
}

#[test]
fn one_way_freeze_lets_a_value_move_one_way_only() {
    let mut t = Target::start();
    let st = Arc::new(AppState::new());
    st.attach(t.pid()).unwrap();
    let id = st.entry_add_address(t.addr("gold"), ValueType::U32, Some("Gold"), None);
    assert_eq!(
        st.table_get().entries[0].entry.freeze,
        FreezeKind::Hold,
        "new entries hold, as before"
    );

    // don't let it drop
    freeze_kind(&st, &[id], FreezeKind::NoDrop);
    assert_eq!(st.table_get().entries[0].entry.freeze, FreezeKind::NoDrop);
    assert!(
        st.table_get().dirty,
        "it is part of the table, so there is something to save"
    );
    st.set_value(id, "1000").unwrap();
    st.set_freeze(id, true).unwrap();
    t.cmd("gold 900");
    tick_once(&st, 1);
    assert_eq!(t.gold(), 1000, "a fall is put back");
    t.cmd("gold 1500");
    tick_once(&st, 2);
    assert_eq!(t.gold(), 1500, "a rise is left alone");
    t.cmd("gold 1200");
    tick_once(&st, 3);
    assert_eq!(
        t.gold(),
        1500,
        "and the higher value is the one kept from then on"
    );

    // don't let it rise: the reverse. Changing the setting leaves the entry frozen.
    freeze_kind(&st, &[id], FreezeKind::NoRise);
    assert!(st.table_values()[0].frozen);
    t.cmd("gold 2000");
    tick_once(&st, 4);
    assert_eq!(t.gold(), 1500, "a rise is put back");
    t.cmd("gold 700");
    tick_once(&st, 5);
    assert_eq!(t.gold(), 700, "a fall is left alone");
    t.cmd("gold 900");
    tick_once(&st, 6);
    assert_eq!(t.gold(), 700);

    // a value you set yourself goes in whichever way it moves, and is the one kept
    st.set_value(id, "5000").unwrap();
    tick_once(&st, 7);
    assert_eq!(t.gold(), 5000);
    t.cmd("gold 6000");
    tick_once(&st, 8);
    assert_eq!(t.gold(), 5000);

    // back to a plain hold
    freeze_kind(&st, &[id], FreezeKind::Hold);
    t.cmd("gold 100");
    tick_once(&st, 9);
    assert_eq!(t.gold(), 5000);
    t.cmd("gold 9000");
    tick_once(&st, 10);
    assert_eq!(t.gold(), 5000);
    st.set_freeze(id, false).unwrap();

    // decimal numbers
    let h = st.entry_add_address(t.addr("health"), ValueType::F32, Some("Health"), None);
    freeze_kind(&st, &[h], FreezeKind::NoDrop);
    st.set_freeze(h, true).unwrap();
    t.cmd("health 62.5");
    tick_once(&st, 11);
    assert_eq!(t.health(), 100.0, "damage is undone");
    t.cmd("health 120.25");
    tick_once(&st, 12);
    assert_eq!(t.health(), 120.25, "healing still works");
    t.cmd("health 119");
    tick_once(&st, 13);
    assert_eq!(t.health(), 120.25);
    st.set_freeze(h, false).unwrap();
    t.cmd("health 1");
    tick_once(&st, 14);
    assert_eq!(t.health(), 1.0, "unfrozen: nothing is put back");

    // text is neither higher nor lower, so it is simply held
    let n = st.entry_add_address(t.addr("name"), ValueType::String, Some("Name"), Some(5));
    freeze_kind(&st, &[n], FreezeKind::NoDrop);
    st.set_freeze(n, true).unwrap();
    st.write_addresses(&[t.addr("name")], ValueType::String, "Zedd!")
        .unwrap();
    tick_once(&st, 15);
    assert_eq!(
        st.table_values()
            .iter()
            .find(|v| v.id == n)
            .unwrap()
            .value
            .as_deref(),
        Some("Kliff")
    );
}

#[test]
fn one_way_freeze_works_with_selections_copies_and_hotkeys() {
    let mut t = Target::start();
    let (gold, copy) = (t.addr("gold"), t.addr("gold_copy"));
    let st = Arc::new(AppState::new());
    st.attach(t.pid()).unwrap();

    // several selected entries get the setting in one go; each then follows its own value
    let a = st.entry_add_address(gold, ValueType::U32, Some("Gold"), None);
    let b = st.entry_add_address(copy, ValueType::U32, Some("Gold copy"), None);
    freeze_kind(&st, &[a, b], FreezeKind::NoDrop);
    assert!(st
        .table_get()
        .entries
        .iter()
        .all(|e| e.entry.freeze == FreezeKind::NoDrop));
    st.entries_set_value(&[a, b], "500").unwrap();
    assert_eq!(st.entries_freeze(&[a, b], true).unwrap(), None);
    t.cmd("gold 100");
    t.cmd("copy 900");
    tick_once(&st, 1);
    assert_eq!(
        t.gold_and_copy(),
        (500, 900),
        "one fell and was put back, the other rose and was left"
    );
    st.entries_freeze(&[a, b], false).unwrap();

    // linked copies share one kept value. It follows the main place, and every place below it is brought up.
    let id = st.link_copies(&[a, b]).unwrap();
    assert_eq!(st.table_get().entries[0].entry.freeze, FreezeKind::NoDrop);
    st.set_value(id, "500").unwrap();
    st.set_freeze(id, true).unwrap();
    t.cmd("copy 100");
    tick_once(&st, 2);
    assert_eq!(
        t.gold_and_copy(),
        (500, 500),
        "a copy that fell is put back"
    );
    t.cmd("gold 800");
    tick_once(&st, 3);
    assert_eq!(
        t.gold_and_copy(),
        (800, 800),
        "the main place rose, so the copy is brought up to it"
    );
    t.cmd("gold 300");
    t.cmd("copy 200");
    tick_once(&st, 4);
    assert_eq!(t.gold_and_copy(), (800, 800));
    t.cmd("copy 950");
    tick_once(&st, 5);
    assert_eq!(
        t.gold_and_copy(),
        (800, 950),
        "a copy that rose ahead of the main place is left alone"
    );
    st.set_freeze(id, false).unwrap();

    // the freeze hotkey freezes the same one-way
    let mut e = st.table_get().entries[0].entry.clone();
    e.hotkeys = vec![Hotkey {
        keys: "F5".into(),
        action: HotkeyAction::ToggleFreeze,
        value: None,
    }];
    st.entry_update(id, e).unwrap();
    assert_eq!(st.table_get().entries[0].entry.freeze, FreezeKind::NoDrop);
    st.set_value(id, "1000").unwrap();
    let keys = Keys::new();
    let mut runner = HotkeyRunner::new();
    press(&mut runner, &st, &keys, &[VK_F5]);
    assert!(st.table_values()[0].frozen);
    t.cmd("gold 2000");
    tick_once(&st, 6);
    t.cmd("gold 1");
    t.cmd("copy 1");
    tick_once(&st, 7);
    assert_eq!(t.gold_and_copy(), (2000, 2000));
    press(&mut runner, &st, &keys, &[VK_F5]);
    t.cmd("gold 1");
    tick_once(&st, 8);
    assert_eq!(t.gold(), 1);

    // saved with the table, and still there when it is opened again
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one-way.toml");
    st.table_save_path(&path).unwrap();
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("freeze = \"no_drop\""));
    st.table_new();
    let opened = st.table_open_path(&path).unwrap();
    assert_eq!(opened.entries[0].entry.freeze, FreezeKind::NoDrop);
    assert!(
        !opened.entries[0].frozen,
        "opening a table never freezes anything by itself"
    );
}

#[test]
fn right_click_actions_on_entries() {
    let mut t = Target::start();
    let gold = t.addr("gold");
    let copy = t.addr("gold_copy");
    let st = Arc::new(AppState::new());
    st.attach(t.pid()).unwrap();
    let a = st.entry_add_address(gold, ValueType::U32, Some("Gold"), None);
    let b = st.entry_add_address(copy, ValueType::U32, Some("Gold copy"), None);

    // group, hex and type changes for several entries at once
    st.entries_patch(
        &[a, b],
        &EntryPatch {
            group: Some("Camp".into()),
            hex: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let tbl = st.table_get();
    assert!(tbl
        .entries
        .iter()
        .all(|e| e.entry.group.as_deref() == Some("Camp") && e.entry.hex));
    assert_eq!(
        st.table_values()[0].value.as_deref(),
        Some("B3557"),
        "734551 shown in hex"
    );
    // values typed for an entry shown in hex are read as hex; hotkey arithmetic stays decimal
    st.entries_set_value(&[a], "B3558").unwrap();
    assert_eq!(t.gold(), 0xB3558);
    st.entries_set_value(&[a], "0x10").unwrap();
    assert_eq!(t.gold(), 0x10);
    st.nudge(a, "1", true).unwrap();
    assert_eq!(t.gold(), 0x11);
    t.cmd("gold 734551");
    st.set_freeze(a, true).unwrap();
    st.entries_patch(
        &[a],
        &EntryPatch {
            value_type: Some(ValueType::U16),
            ..Default::default()
        },
    )
    .unwrap();
    let v = st.table_values().into_iter().find(|v| v.id == a).unwrap();
    assert!(
        !v.frozen,
        "changing the type unfreezes (the frozen bytes were for the old type)"
    );
    assert_eq!(st.table_get().entries[0].entry.value_type, ValueType::U16);
    st.entries_patch(
        &[a],
        &EntryPatch {
            value_type: Some(ValueType::U32),
            hex: Some(false),
            group: Some(" ".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let e0 = &st.table_get().entries[0].entry;
    assert_eq!(
        (e0.value_type, e0.hex, e0.group.clone()),
        (ValueType::U32, false, None)
    );
    assert!(st.entries_patch(&[999], &EntryPatch::default()).is_err());

    // duplicate: placed right after the original
    let d = st.entries_duplicate(&[a]).unwrap();
    let tbl = st.table_get();
    assert_eq!(tbl.entries.len(), 3);
    assert_eq!(
        (tbl.entries[1].id, tbl.entries[1].entry.name.as_str()),
        (d[0], "Gold (2)")
    );

    // copy actions on a linked entry
    st.entry_delete(&d);
    let id = st.link_copies(&[a, b]).unwrap();
    st.entries_set_value(&[id], "2222").unwrap();
    assert_eq!(t.gold_and_copy(), (2222, 2222));
    // make the copy the main place: values are now read from gold_copy
    st.entry_copy_action(id, 0, "make_main").unwrap();
    let e = st.table_get().entries[0].entry.clone();
    assert_eq!(e.address, Some(format!("0x{copy:X}")));
    assert_eq!(e.copies, vec![format!("0x{gold:X}")]);
    t.cmd("copy 31");
    assert_eq!(st.table_values()[0].value.as_deref(), Some("31"));
    // split it off as its own entry
    let nid = st
        .entry_copy_action(id, 0, "split")
        .unwrap()
        .expect("new entry id");
    let tbl = st.table_get();
    assert_eq!(tbl.entries.len(), 2);
    assert!(tbl.entries[0].entry.copies.is_empty());
    assert_eq!(tbl.entries[1].id, nid);
    assert_eq!(st.table_values()[1].addr, Some(gold));
    // remove a copy
    let id2 = st.link_copies(&[id, nid]).unwrap();
    st.entry_copy_action(id2, 0, "remove").unwrap();
    assert!(st.table_get().entries[0].entry.copies.is_empty());
    assert!(st.entry_copy_action(id2, 0, "remove").is_err());
    assert!(st.entry_copy_action(id2, 0, "explode").is_err());

    // writing straight to scan results
    assert_eq!(
        st.write_addresses(&[gold, copy], ValueType::U32, "777")
            .unwrap()
            .warning,
        None
    );
    assert_eq!(t.gold_and_copy(), (777, 777));
    let partial = st
        .write_addresses(&[gold, 0x10], ValueType::U32, "778")
        .unwrap()
        .warning
        .expect("one address fails");
    assert!(partial.contains("0x10"), "{partial}");
    assert_eq!(t.gold(), 778);
    assert!(st.write_addresses(&[0x10], ValueType::U32, "1").is_err());
    assert!(st.write_addresses(&[gold], ValueType::U32, "nope").is_err());
}

#[test]
fn undo_restore_saved_pointers_and_memory_reads() {
    let mut t = Target::start();
    let gold = t.addr("gold");
    let copy = t.addr("gold_copy");
    let static_addr = t.addr("static");
    let st = Arc::new(AppState::new());
    st.attach(t.pid()).unwrap();

    // ---- undo the last next scan
    st.scan_start(
        true,
        u32_opts(),
        ScanKind::Exact {
            value: "734551".into(),
        },
    )
    .unwrap();
    wait(&st);
    let first = st.status().scan_count.unwrap();
    assert!(first >= 2, "gold and its copy both hold 734551");
    t.cmd("gold 734552");
    st.scan_start(
        false,
        u32_opts(),
        ScanKind::Exact {
            value: "734552".into(),
        },
    )
    .unwrap();
    wait(&st);
    assert_eq!(st.status().scan_count, Some(1));
    assert!(st.status().scan_can_undo);
    st.scan_undo().unwrap();
    assert_eq!(st.status().scan_count, Some(first));
    assert!(!st.status().scan_can_undo);
    assert!(st.scan_undo().is_err(), "only one step back");
    assert!(st.scan_results(0, 2000).rows.iter().any(|r| r.addr == gold));

    // ---- restore previous values and undo changes
    let id = st.entry_add_address(gold, ValueType::U32, Some("Gold"), None);
    let b = st.entry_add_address(copy, ValueType::U32, Some("Copy"), None);
    let w = st.entries_set_value(&[id, b], "100").unwrap();
    assert_eq!(t.gold_and_copy(), (100, 100));
    let change = w.change.expect("a change id");
    assert!(st.table_values().iter().all(|v| v.restorable));
    st.entries_set_value(&[id], "200").unwrap();
    assert_eq!(t.gold(), 200);
    st.restore_entry(id).unwrap();
    assert_eq!(t.gold(), 100, "back to before the last change");
    st.restore_entry(id).unwrap();
    assert_eq!(
        t.gold_and_copy(),
        (734552, 100),
        "the other entry keeps its change"
    );
    assert!(st.restore_entry(id).is_err());
    assert!(
        !st.table_values()
            .iter()
            .find(|v| v.id == id)
            .unwrap()
            .restorable
    );
    st.undo_change(change).unwrap();
    assert_eq!(t.gold_and_copy(), (734552, 734551));
    assert!(st.undo_change(change).is_err());
    // a frozen entry keeps the restored value
    st.set_freeze(id, true).unwrap();
    st.entries_set_value(&[id], "300").unwrap();
    st.restore_entry(id).unwrap();
    t.cmd("gold 1");
    tick_once(&st, 1);
    assert_eq!(t.gold(), 734552);
    st.set_freeze(id, false).unwrap();
    // hotkey arithmetic can be restored too
    st.nudge(id, "5", true).unwrap();
    assert_eq!(t.gold(), 734557);
    st.restore_entry(id).unwrap();
    assert_eq!(t.gold(), 734552);
    // and writes straight from the results
    let w = st
        .write_addresses(&[gold, copy], ValueType::U32, "42")
        .unwrap();
    assert_eq!(t.gold_and_copy(), (42, 42));
    st.undo_change(w.change.unwrap()).unwrap();
    assert_eq!(t.gold_and_copy(), (734552, 734551));

    // ---- memory viewer
    let m = st.read_memory(gold - 0x18, 0x40).unwrap();
    assert_eq!(m.ok, vec![(0, 0x40)]);
    assert_eq!(
        u32::from_le_bytes(m.bytes[0x18..0x1C].try_into().unwrap()),
        734552
    );
    assert!(m.module.is_none(), "the heap isn't a module");
    assert!(
        st.read_memory(0x1000, 32).unwrap().ok.is_empty(),
        "unreadable memory reads as nothing"
    );
    let sm = st.read_memory(static_addr, 8).unwrap();
    let module = sm
        .module
        .expect("the static pointer is inside the program file");
    assert!(module.base <= static_addr && static_addr < module.base + module.size);
    assert_eq!(st.resolve_address(&format!("{gold:X}")).unwrap(), gold);
    let player = st
        .resolve_address(&format!(
            "[{}+{:X}]",
            module.name,
            static_addr - module.base
        ))
        .unwrap();
    assert!(st.describe(player).readable);
    assert!(!st.describe(0x10).readable);
    assert!(st.describe(static_addr).place.starts_with(&module.name));
    assert!(st.resolve_address("nosuchmodule.exe+10").is_err());

    // ---- pointer results survive in a file
    let popts = PointerScanOptions {
        max_depth: 3,
        max_offset: 0x200,
        ..Default::default()
    };
    st.pointer_scan_start(gold, popts, ValueType::U32).unwrap();
    wait(&st);
    let n = st.pointer_results(0, 1).total;
    assert!(n > 0);
    assert!(st.status().pointer_dirty);
    let dir = tempfile::tempdir().unwrap();
    let name = st.pointer_file_name();
    assert!(
        name.starts_with("testtarget") && name.ends_with(".caelbit-ptr"),
        "{name}"
    );
    let path = dir.path().join(name);
    st.pointer_save_path(&path).unwrap();
    assert!(!st.status().pointer_dirty);
    st.pointer_clear();
    assert_eq!(st.pointer_results(0, 1).total, 0);
    let out = st.pointer_open_path(&path).unwrap();
    assert_eq!((out.total, out.target), (n, Some(gold)));
    assert!(
        out.rows.iter().any(|r| r.points_to == Some(gold)),
        "the saved chains still lead to gold"
    );
    assert!(!st.status().pointer_dirty);
    let kept = st.pointer_filter("value", "734552").unwrap();
    assert!(kept >= 1);
    let bad = dir.path().join("bad.caelbit-ptr");
    std::fs::write(&bad, "{}").unwrap();
    assert!(st.pointer_open_path(&bad).is_err());
    st.pointer_clear();
    assert!(st.pointer_save_path(&path).is_err(), "nothing to save");
}

#[test]
fn tables_remember_their_programs() {
    let t = Target::start();
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("cfg").join("settings.json");
    let st = Arc::new(AppState::new());
    st.load_settings(settings.clone());
    assert!(
        st.attach_suggestion().is_none(),
        "no program in an empty table"
    );

    // saving while attached fills in the program and remembers the table for it
    let info = st.attach(t.pid()).unwrap();
    assert!(st.table_suggestion().is_none(), "nothing remembered yet");
    st.entry_add_address(t.addr("gold"), ValueType::U32, Some("Gold"), None);
    let path = dir.path().join("game.toml");
    st.table_save_path(&path).unwrap();
    assert_eq!(st.table_get().process.as_deref(), Some(info.name.as_str()));
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(
        saved["tables"][info.name.to_lowercase()].as_str(),
        Some(path.to_str().unwrap())
    );
    assert!(
        st.table_suggestion().is_none(),
        "that table is already open"
    );

    // a new empty table: attaching offers the remembered one
    st.table_new();
    let ts = st.table_suggestion().expect("offer the latest table");
    assert_eq!(
        (ts.name.as_str(), ts.current_empty, ts.current_dirty),
        ("Untitled table", true, false)
    );
    let opened = st.table_open_latest().unwrap();
    assert_eq!(opened.entries.len(), 1);

    // opening a table for a running program offers to attach (when not attached to it yet)
    assert!(st.attach_suggestion().is_none(), "already attached to it");
    st.detach(None);
    let a = st.attach_suggestion().expect("offer to attach");
    assert_eq!(a.program, info.name);
    assert!(a.pids.contains(&t.pid()), "{:?}", a.pids);
    assert_eq!(a.attached_to, None);

    // the settings switch both offers off, and survive a restart of CaelBit
    st.settings_set(false, false, false);
    assert!(st.attach_suggestion().is_none());
    st.attach(t.pid()).unwrap();
    st.table_new();
    assert!(st.table_suggestion().is_none());
    let st2 = AppState::new();
    st2.load_settings(settings.clone());
    let s2 = st2.settings_get();
    assert_eq!(
        (s2.ask_attach_on_open, s2.ask_open_on_attach, s2.remembered),
        (false, false, 1)
    );
    st2.settings_set(true, true, true);
    assert_eq!(st2.settings_get().remembered, 0);

    // a remembered table that was deleted isn't offered
    st.settings_set(true, true, false);
    std::fs::remove_file(&path).unwrap();
    assert!(st.table_suggestion().is_none());
    assert!(st.table_open_latest().is_err());
}

#[test]
fn a_table_files_list_of_folded_groups_is_ignored_and_not_written() {
    // Until 0.12.0 a table file remembered which groups were folded. Every table opens with every
    // group folded now, which is the window's doing: the back end hands it no list, and Save
    // writes none.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("party.toml");
    let old = "name = \"Party\"\nfolded = [\"Character 1 / Abilities\", \"Character 2\"]\n\n[[entry]]\nname = \"Strength\"\ntype = \"u32\"\naddress = \"1000\"\ngroup = \"Character 1 / Abilities\"\n\n[[entry]]\nname = \"Name\"\ntype = \"u32\"\naddress = \"1008\"\ngroup = \"Character 2\"\n";
    std::fs::write(&path, old).unwrap();
    let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap();
    let st = AppState::new();
    let opened = st.table_open_path(&path).unwrap();
    assert_eq!(opened.entries.len(), 2);
    assert!(
        !opened.dirty,
        "a list from an older CaelBit is not a change to save"
    );
    let sent = serde_json::to_value(&opened).unwrap();
    assert!(
        sent.get("folded").is_none(),
        "the window isn't handed a list: {sent}"
    );
    assert!(serde_json::to_value(st.table_get())
        .unwrap()
        .get("folded")
        .is_none());

    // Save writes no list, as a table file and as a one-file table
    st.table_save_path(&path).unwrap();
    assert!(!read(&path).contains("folded"), "{}", read(&path));
    let copy = dir.path().join("party copy.toml");
    st.table_save_path(&copy).unwrap();
    assert!(!read(&copy).contains("folded"), "{}", read(&copy));
    assert_eq!(caelbit_core::table::load(&copy).unwrap().entries.len(), 2);
    let zip = dir.path().join("party.zip");
    st.table_save_path(&zip).unwrap();
    let inside = caelbit_core::pack::Packed::read(&zip).unwrap();
    let text = String::from_utf8(
        inside.files[inside.find(&inside.table_file).unwrap()]
            .1
            .clone(),
    )
    .unwrap();
    assert!(
        text.contains("Strength") && !text.contains("folded"),
        "{text}"
    );

    // and a one-file table that still has the line opens like any other
    let old_zip = dir.path().join("old.zip");
    caelbit_core::pack::Packed {
        top: String::new(),
        table_file: "party.toml".into(),
        files: vec![("party.toml".into(), old.as_bytes().to_vec())],
    }
    .write(&old_zip)
    .unwrap();
    let opened = st.table_open_path(&old_zip).unwrap();
    assert_eq!(opened.entries.len(), 2);
    assert!(serde_json::to_value(&opened)
        .unwrap()
        .get("folded")
        .is_none());
}

#[test]
fn a_group_set_from_a_menu_is_written_the_usual_way() {
    let st = AppState::new();
    let a = st.entry_add(Entry::new("Strength", ValueType::U32, "1000"));
    st.entries_patch(
        &[a],
        &EntryPatch {
            group: Some("Character 1/Abilities".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        st.table_get().entries[0].entry.group.as_deref(),
        Some("Character 1 / Abilities")
    );
    st.entries_patch(
        &[a],
        &EntryPatch {
            group: Some(" Camp ".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        st.table_get().entries[0].entry.group.as_deref(),
        Some("Camp"),
        "a plain name stays as it was typed"
    );
    st.entries_patch(
        &[a],
        &EntryPatch {
            group: Some(" / ".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        st.table_get().entries[0].entry.group,
        None,
        "a name with no parts is no group"
    );
}
