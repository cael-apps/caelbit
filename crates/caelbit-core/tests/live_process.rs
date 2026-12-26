//! End-to-end tests against a real running program (the `testtarget` stand-in game), using the
//! real memory backend of the platform (Linux /proc, or Windows ReadProcessMemory – also under Wine).
//! These exercise the same scan / pointer / table / script code the app uses.
#![cfg(any(target_os = "linux", windows))]

use caelbit_core::address::{self, AddrCtx, HexNum, PatternSpec};
use caelbit_core::pointer::{self, PointerScanOptions};
use caelbit_core::process::open_process;
use caelbit_core::scan::{ScanKind, ScanOptions, ScanSession};
use caelbit_core::script::{Extension, HostCtx};
use caelbit_core::table::{self, Entry};
use caelbit_core::util::Progress;
use caelbit_core::value::ValueType;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Target {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    info: serde_json::Value,
}

impl Target {
    fn start() -> Target {
        let mut child = Command::new(env!("CARGO_BIN_EXE_testtarget"))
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
}

impl Drop for Target {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn opts(vt: ValueType) -> ScanOptions {
    ScanOptions {
        value_type: vt,
        aligned: true,
        writable_only: true,
        include_mapped: false,
    }
}

#[test]
fn exact_scan_and_write() {
    let mut t = Target::start();
    let proc = open_process(t.pid()).unwrap();
    let gold = t.addr("gold");
    let prog = Progress::new();
    let mut s = ScanSession::first(
        proc.as_ref(),
        opts(ValueType::U32),
        &ScanKind::Exact {
            value: "734551".into(),
        },
        &prog,
    )
    .unwrap();
    assert!(
        s.rows(0, 100).iter().any(|r| r.addr == gold),
        "gold not in first results"
    );
    t.cmd("gold 734600");
    s.next(
        proc.as_ref(),
        &ScanKind::Exact {
            value: "734600".into(),
        },
        &prog,
    )
    .unwrap();
    assert_eq!(s.count(), 1);
    assert_eq!(s.rows(0, 1)[0].addr, gold);
    // write through the same path the app uses
    assert!(proc.write(
        gold,
        &caelbit_core::value::encode(ValueType::U32, "999").unwrap()
    ));
    assert!(t.cmd("get").contains("\"gold\":999"));
}

#[test]
fn unknown_float_scan() {
    let mut t = Target::start();
    let proc = open_process(t.pid()).unwrap();
    let health = t.addr("health");
    let prog = Progress::new();
    let mut s = ScanSession::first(
        proc.as_ref(),
        opts(ValueType::F32),
        &ScanKind::Unknown,
        &prog,
    )
    .unwrap();
    assert!(s.count() > 1000);
    t.cmd("health 90.5");
    s.next(proc.as_ref(), &ScanKind::Decreased, &prog).unwrap();
    t.cmd("health 95");
    s.next(proc.as_ref(), &ScanKind::Increased, &prog).unwrap();
    s.next(
        proc.as_ref(),
        &ScanKind::Exact { value: "95".into() },
        &prog,
    )
    .unwrap();
    let rows = s.rows(0, 50);
    assert!(
        rows.iter().any(|r| r.addr == health),
        "health missing from {} results",
        s.count()
    );
    assert!(s.count() <= 5, "too many results left: {}", s.count());
}

#[test]
fn pointer_scan_survives_restart_and_tables_resolve() {
    let t = Target::start();
    let proc = open_process(t.pid()).unwrap();
    let gold = t.addr("gold");
    let static_addr = t.addr("static");
    let opts = PointerScanOptions {
        max_depth: 3,
        max_offset: 0x200,
        ..Default::default()
    };
    let prog = Progress::new();
    let map = pointer::build(proc.as_ref(), &opts, &prog).unwrap();
    let paths = pointer::scan(&map, gold, &opts, &prog);
    let modules = proc.modules();
    let exe = modules
        .iter()
        .find(|m| m.contains(static_addr))
        .expect("static inside the test program")
        .clone();
    let want = pointer::PointerPath {
        module: exe.name.clone(),
        base_offset: static_addr - exe.base,
        offsets: vec![0x40, 0x18],
    };
    assert!(
        paths.contains(&want),
        "expected {want:?} among {} paths",
        paths.len()
    );

    // restart the program: addresses change (ASLR), the chain still works
    drop(proc);
    drop(t);
    let mut t2 = Target::start();
    let proc2 = open_process(t2.pid()).unwrap();
    let gold2 = t2.addr("gold");
    if gold == gold2 {
        // Linux and Windows randomize heap addresses; Wine may not. The chain must work either way.
        eprintln!("note: the heap address did not change after the restart");
    }
    let kept = pointer::filter_by_address(proc2.as_ref(), &paths, gold2);
    assert!(kept.contains(&want));

    // the same chain as a table entry, saved and loaded, resolves in the new process
    let mut e = Entry::new("Gold", ValueType::U32, &want.address_expr());
    e.offsets = want.offsets.iter().map(|&o| HexNum(o)).collect();
    let mut tbl = table::Table {
        name: "Test target".into(),
        process: Some(exe.name.clone()),
        ..Default::default()
    };
    tbl.entries.push(e);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.toml");
    table::save(&path, &tbl).unwrap();
    let back = table::load(&path).unwrap();
    let mut ctx = AddrCtx::new(proc2.as_ref());
    let en = &back.entries[0];
    let a = address::resolve(
        proc2.as_ref(),
        &mut ctx,
        en.address.as_deref(),
        en.pattern.as_ref(),
        &en.offsets_i64(),
    )
    .unwrap();
    assert_eq!(a, gold2);

    // pattern-based base: find the marker string inside the program file
    let spec = PatternSpec {
        bytes: "43 41 45 4C 42 49 54 2D 54 45 53 54 4D 41 52 4B".into(),
        module: Some(exe.name.clone()),
        rip_disp: None,
        rip_end: None,
        add: HexNum(0),
    };
    let m = address::resolve_pattern(proc2.as_ref(), &mut ctx, &spec).unwrap();
    assert_eq!(m, t2.addr("marker"));
    let _ = t2.cmd("get");
}

#[test]
fn extension_changes_the_game() {
    let mut t = Target::start();
    let proc = open_process(t.pid()).unwrap();
    let static_addr = t.addr("static");
    let modules = proc.modules();
    let exe = modules
        .iter()
        .find(|m| m.contains(static_addr))
        .unwrap()
        .clone();
    let host = HostCtx::new();
    *host.addr.lock().unwrap() = AddrCtx::new(proc.as_ref());
    *host.proc.write().unwrap() = Some(proc.clone());
    let src = format!(
        r#"
        ui_button("Max gold", "max_gold");
        fn gold() {{ follow(module_base("{name}") + {off}, [0x40, 0x18]) }}
        fn max_gold() {{ write_u32(gold(), 4242); log(`gold set at ${{hex(gold())}}`); }}
        "#,
        name = exe.name,
        off = static_addr - exe.base
    );
    let mut ext = Extension::from_source("live", "live.rhai".into(), &src, host.clone()).unwrap();
    ext.invoke(0, None).unwrap();
    assert!(t.cmd("get").contains("\"gold\":4242"));
}

#[test]
fn process_list_modules_and_exit() {
    let t = Target::start();
    let procs = caelbit_core::process::list_processes();
    let me = procs
        .iter()
        .find(|p| p.pid == t.pid())
        .expect("test program in the process list");
    assert!(
        me.name.to_lowercase().starts_with("testtarget"),
        "unexpected name {}",
        me.name
    );
    let proc = open_process(t.pid()).unwrap();
    assert!(proc.is_alive());
    assert_eq!(proc.pointer_size(), 8);
    let mods = proc.modules();
    assert!(
        mods.iter().any(|m| m.contains(t.addr("static"))),
        "no module contains the static pointer: {mods:?}"
    );
    let gold = t.addr("gold");
    let regions = proc.regions();
    assert!(
        regions
            .iter()
            .any(|r| r.writable && r.base <= gold && gold < r.base + r.size),
        "gold isn't in a writable region"
    );
    let mut buf = [0u8; 4];
    assert!(proc.read(gold, &mut buf));
    assert_eq!(u32::from_le_bytes(buf), 734_551);
    assert!(
        !proc.read(0x10, &mut buf),
        "reading address 0x10 should fail, not crash"
    );
    drop(t); // ends the program
    let mut alive = true;
    for _ in 0..50 {
        if !proc.is_alive() {
            alive = false;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!alive, "the closed program still looks alive");
}
