//! Input that makes no sense gets a sentence, and CaelBit goes on working: odd characters in a
//! byte pattern, addresses nested thousands deep, and a scan that fails halfway.

use caelbit_app::AppState;
use caelbit_core::fake::FakeProcess;
use caelbit_core::pointer::PointerScanOptions;
use caelbit_core::process::{MemoryAccess, Module, Region, RegionKind};
use caelbit_core::scan::{ScanKind, ScanOptions};
use caelbit_core::value::ValueType;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const HEAP: u64 = 0x2000_0000;

fn program() -> Arc<FakeProcess> {
    let fp = Arc::new(FakeProcess::new());
    fp.add_module("Game.exe", 0x1_4000_0000, 0x1000);
    fp.add_region(HEAP, 0x10000, true, RegionKind::Private);
    fp.write_u32(HEAP + 0x100, 500);
    fp
}

fn opts(value_type: ValueType) -> ScanOptions {
    ScanOptions {
        value_type,
        aligned: true,
        writable_only: true,
        include_mapped: false,
    }
}

fn exact(value: &str) -> ScanKind {
    ScanKind::Exact {
        value: value.into(),
    }
}

/// Wait for the job and give its error, if it ended with one.
fn ended(st: &AppState) -> Option<String> {
    let job = st.wait_job(Duration::from_secs(5)).expect("a job");
    assert!(!job.running, "the job never ended");
    job.error
}

/// A table file with one entry, opened.
fn open_entry(st: &AppState, lines: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("game.toml");
    std::fs::write(
        &path,
        format!(
            "format = 1\nname = \"Game\"\n\n[[entry]]\nname = \"Gold\"\ntype = \"u32\"\n{lines}\n"
        ),
    )
    .unwrap();
    st.table_open_path(&path).unwrap();
}

#[test]
fn a_scan_for_bytes_with_an_odd_character_says_so_and_the_next_scan_runs() {
    let st = Arc::new(AppState::new());
    st.attach_program(program(), "Game.exe");
    st.scan_start(true, opts(ValueType::Bytes), exact("a€"))
        .unwrap();
    let said = ended(&st).expect("an error");
    assert!(said.contains("a€") && said.contains("hex"), "{said}");
    st.scan_start(true, opts(ValueType::U32), exact("500"))
        .unwrap();
    assert_eq!(ended(&st), None);
    assert_eq!(st.status().scan_count, Some(1));
}

#[test]
fn a_table_with_an_odd_character_in_a_pattern_shows_an_error_and_nothing_else_breaks() {
    let st = AppState::new();
    st.attach_program(program(), "Game.exe");
    open_entry(&st, "pattern = { bytes = \"a€\", module = \"Game.exe\" }");
    let v = &st.table_values()[0];
    assert!(v.value.is_none());
    assert!(v.error.as_ref().unwrap().contains("a€"), "{:?}", v.error);
    assert_eq!(st.resolve_address("Game.exe+10").unwrap(), 0x1_4000_0010);
}

#[test]
fn a_table_with_an_address_nested_thousands_deep_shows_an_error() {
    let st = AppState::new();
    st.attach_program(program(), "Game.exe");
    for (open, close) in [("(", ")"), ("[", "]"), ("-", "")] {
        let deep = format!("{}{HEAP:X}{}", open.repeat(50_000), close.repeat(50_000));
        open_entry(&st, &format!("address = \"{deep}\""));
        let v = &st.table_values()[0];
        let said = v.error.as_ref().expect("an error");
        assert!(said.contains("inside each other"), "{said}");
        assert!(said.len() < 300, "the address itself is not repeated");
    }
}

#[test]
fn a_script_that_looks_up_an_address_nested_thousands_deep_gets_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deep.rhai");
    std::fs::write(
        &path,
        "let s = \"(\";\nwhile s.len() < 100000 { s += s; }\ntry { resolve(s); log(\"found\"); } catch (e) { log(`said: ${e}`); }\n",
    )
    .unwrap();
    let st = AppState::new();
    st.attach_program(program(), "Game.exe");
    st.ext_add_path(&path).unwrap();
    st.ext_enable(0, true).unwrap();
    let log: Vec<String> = st.log_since(0).into_iter().map(|l| l.text).collect();
    assert!(
        log.iter()
            .any(|l| l.contains("said:") && l.contains("inside each other")),
        "{log:?}"
    );
}

/// A program whose memory can be made to fail in a way nothing expects.
struct Broken {
    inner: Arc<FakeProcess>,
    broken: AtomicBool,
}
impl MemoryAccess for Broken {
    fn pid(&self) -> u32 {
        self.inner.pid()
    }
    fn pointer_size(&self) -> usize {
        self.inner.pointer_size()
    }
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
        assert!(!self.broken.load(Ordering::SeqCst), "broken on purpose");
        self.inner.read(addr, buf)
    }
    fn write(&self, addr: u64, data: &[u8]) -> bool {
        self.inner.write(addr, data)
    }
    fn regions(&self) -> Vec<Region> {
        self.inner.regions()
    }
    fn modules(&self) -> Vec<Module> {
        self.inner.modules()
    }
    fn is_alive(&self) -> bool {
        true
    }
}

#[test]
fn a_scan_that_breaks_inside_ends_with_an_error_and_keeps_the_earlier_results() {
    let game = Arc::new(Broken {
        inner: program(),
        broken: AtomicBool::new(true),
    });
    let st = Arc::new(AppState::new());
    st.attach_program(game.clone(), "Game.exe");
    st.scan_start(true, opts(ValueType::U32), exact("500"))
        .unwrap();
    assert!(ended(&st).unwrap().contains("inside CaelBit"));
    assert!(!st.status().scan_busy);

    game.broken.store(false, Ordering::SeqCst);
    st.scan_start(true, opts(ValueType::U32), exact("500"))
        .unwrap();
    assert_eq!(ended(&st), None);
    game.broken.store(true, Ordering::SeqCst);
    st.scan_start(false, opts(ValueType::U32), ScanKind::Unchanged)
        .unwrap();
    assert!(ended(&st).unwrap().contains("inside CaelBit"));
    game.broken.store(false, Ordering::SeqCst);
    assert_eq!(st.status().scan_count, Some(1), "the results from before");
    st.scan_start(false, opts(ValueType::U32), ScanKind::Unchanged)
        .unwrap();
    assert_eq!(ended(&st), None);
}

#[test]
fn a_pointer_scan_that_breaks_inside_ends_with_an_error() {
    let game = Arc::new(Broken {
        inner: program(),
        broken: AtomicBool::new(true),
    });
    let st = Arc::new(AppState::new());
    st.attach_program(game, "Game.exe");
    st.pointer_scan_start(HEAP + 0x100, PointerScanOptions::default(), ValueType::U32)
        .unwrap();
    assert!(ended(&st).unwrap().contains("inside CaelBit"));
}
