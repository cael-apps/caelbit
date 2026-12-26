//! What a table, a script or a held key can't do: hold up the freezing, fire a hotkey that was
//! pressed in CaelBit, or send this PC to another computer for a script.

use crate::common::attach_game;
use caelbit_app::background::{extensions_once, freeze_once, run_ticker, tick_once, HotkeyRunner};
use caelbit_app::state::{leads_elsewhere, ExtOnOpen};
use caelbit_app::AppState;
use caelbit_core::fake::FakeProcess;
use caelbit_core::process::{MemoryAccess, Module, Region};
use caelbit_core::table::{Hotkey, HotkeyAction};
use caelbit_core::value::ValueType;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const GOLD: u64 = 0x2000_0118;
/// Reading here takes a while.
const SLOW: u64 = 0x2000_8000;

// ------------------------------------------------------------ freezing goes on

/// A program in which one place takes a second to read.
struct SlowSpot(Arc<FakeProcess>);

impl MemoryAccess for SlowSpot {
    fn pid(&self) -> u32 {
        self.0.pid()
    }
    fn pointer_size(&self) -> usize {
        self.0.pointer_size()
    }
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
        if addr == SLOW {
            std::thread::sleep(Duration::from_secs(1));
        }
        self.0.read(addr, buf)
    }
    fn write(&self, addr: u64, data: &[u8]) -> bool {
        self.0.write(addr, data)
    }
    fn regions(&self) -> Vec<Region> {
        self.0.regions()
    }
    fn modules(&self) -> Vec<Module> {
        self.0.modules()
    }
    fn is_alive(&self) -> bool {
        self.0.is_alive()
    }
}

/// Add a script to the table (a file in `dir`) and turn it on.
fn turn_on(st: &AppState, dir: &Path, script: &str) {
    let path = dir.join("script.rhai");
    std::fs::write(&path, script).unwrap();
    st.ext_add_path(&path).unwrap();
    st.ext_enable(0, true).unwrap();
}

fn log_text(st: &AppState) -> String {
    let lines: Vec<String> = st.log_since(0).into_iter().map(|l| l.text).collect();
    lines.join("\n")
}

#[test]
fn a_busy_script_does_not_hold_up_the_freezing() {
    let st = Arc::new(AppState::new());
    let game = attach_game(&st);
    st.attach_program(Arc::new(SlowSpot(game.clone())), "Game.exe");
    let id = st.entry_add_address(GOLD, ValueType::U32, Some("Gold"), None);
    st.entries_freeze(&[id], true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    turn_on(
        &st,
        dir.path(),
        &format!("fn on_tick() {{ this.n = (this.n ?? 0) + 1; read_u32({SLOW}); log(`tick ${{this.n}}`); }}"),
    );
    let ticker = st.clone();
    std::thread::spawn(move || run_ticker(ticker));

    let started = Instant::now();
    let mut slowest = Duration::ZERO;
    while started.elapsed() < Duration::from_secs(4) {
        game.write_u32(GOLD, 1);
        let knocked = Instant::now();
        while game.read_u32(GOLD) != 500 {
            assert!(knocked.elapsed() < Duration::from_secs(5), "never put back");
            std::thread::sleep(Duration::from_millis(5));
        }
        slowest = slowest.max(knocked.elapsed());
    }
    assert!(
        slowest < Duration::from_millis(600),
        "a frozen value was put back only after {slowest:?}"
    );
    // and the script did run meanwhile
    assert!(log_text(&st).contains("tick 2"), "{}", log_text(&st));
}

#[test]
fn a_script_that_takes_too_long_by_itself_is_turned_off_and_the_rest_goes_on() {
    let st = AppState::new();
    let game = attach_game(&st);
    st.attach_program(Arc::new(SlowSpot(game.clone())), "Game.exe");
    let id = st.entry_add_address(GOLD, ValueType::U32, Some("Gold"), None);
    st.entries_freeze(&[id], true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    // (a second's read counts as half a second: see `Clock`)
    turn_on(
        &st,
        dir.path(),
        &format!("fn on_tick() {{ for i in 0..20 {{ find_pattern(\"Game.exe\", \"01 02\"); read_u32({SLOW}); }} }}"),
    );
    let started = Instant::now();
    tick_once(&st, 1);
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    let card = &st.ext_state()[0];
    assert!(!card.enabled);
    let said = card.error.clone().unwrap_or_default();
    assert!(said.contains("took longer than 2 seconds"), "{said}");
    game.write_u32(GOLD, 1);
    freeze_once(&st);
    assert_eq!(game.read_u32(GOLD), 500);
}

// ------------------------------------------------------------ hotkeys

#[test]
fn nothing_of_a_script_runs_by_itself_without_a_program() {
    let st = AppState::new();
    let dir = tempfile::tempdir().unwrap();
    turn_on(&st, dir.path(), r#"fn on_tick() { log("a tick"); }"#);
    extensions_once(&st, 1);
    assert!(!log_text(&st).contains("a tick"), "{}", log_text(&st));
    attach_game(&st);
    extensions_once(&st, 2);
    assert!(log_text(&st).contains("a tick"), "{}", log_text(&st));
}

#[test]
fn a_hotkey_held_in_caelbit_does_not_fire_when_the_game_comes_to_the_front() {
    let st = AppState::new();
    let game = attach_game(&st);
    let id = st.entry_add_address(GOLD, ValueType::U32, Some("Gold"), None);
    let mut e = st.table_get().entries[0].entry.clone();
    e.hotkeys = vec![Hotkey {
        keys: "F1".into(),
        action: HotkeyAction::Increase,
        value: Some("10".into()),
    }];
    st.entry_update(id, e).unwrap();
    const F1: u32 = 0x70;
    let mut runner = HotkeyRunner::new();
    let mut poll = |held: &[u32], caelbit_in_front: bool| {
        runner.poll(&st, &|vk| held.contains(&vk), caelbit_in_front);
        game.read_u32(GOLD)
    };
    assert_eq!(poll(&[F1], true), 500, "ignored in CaelBit's own window");
    assert_eq!(poll(&[F1], false), 500, "still the same press");
    assert_eq!(poll(&[F1], false), 500);
    assert_eq!(poll(&[], false), 500);
    assert_eq!(poll(&[F1], false), 510, "a new press counts");

    // the same for a key that is down while a program is being chosen
    st.detach(None);
    poll(&[F1], false);
    let game = attach_game(&st);
    runner.poll(&st, &|vk| vk == F1, false);
    assert_eq!(game.read_u32(GOLD), 500);
    runner.poll(&st, &|_| false, false);
    runner.poll(&st, &|vk| vk == F1, false);
    assert_eq!(game.read_u32(GOLD), 510);
}

// ------------------------------------------------------------ scripts on other computers

/// A table that lists a good script and one at `place`.
fn table_with(dir: &Path, place: &str) -> std::path::PathBuf {
    std::fs::write(dir.join("good.rhai"), "fn on_tick() { }").unwrap();
    let path = dir.join("game.toml");
    std::fs::write(
        &path,
        format!("format = 1\nname = \"Game\"\n\n[[extension]]\nfile = \"good.rhai\"\n\n[[extension]]\nfile = '{place}'\nname = \"Other\"\n"),
    )
    .unwrap();
    path
}

// (127.0.0.1 is this PC itself, so even a CaelBit that followed the line would ask nobody else)
const ELSEWHERE: [&str; 5] = [
    r"\\127.0.0.1\caelbit-none\x.rhai",
    "//127.0.0.1/caelbit-none/x.rhai",
    r"/\127.0.0.1\caelbit-none\x.rhai",
    r"\\?\UNC\127.0.0.1\caelbit-none\x.rhai",
    r"\??\UNC\127.0.0.1\caelbit-none\x.rhai",
];

#[test]
fn a_script_on_another_computer_is_not_read() {
    for place in ELSEWHERE {
        let dir = tempfile::tempdir().unwrap();
        let path = table_with(dir.path(), place);
        let st = AppState::new();
        st.table_open_path(&path).unwrap();
        let said = st.ext_enable(1, true).unwrap_err();
        assert!(said.contains("another computer"), "{place}: {said}");
        assert!(said.contains(place), "{said}");
        let cards = st.ext_state();
        assert!(!cards[1].enabled);
        assert_eq!(cards[1].error.as_deref(), Some(said.as_str()));
        // packing the table would have to read it too
        let zip = dir.path().join("game.zip");
        let said = st.table_save_path(&zip).unwrap_err();
        assert!(said.contains("another computer"), "{place}: {said}");
        assert!(!zip.exists());
        // the table can still be saved as it is
        st.table_save_path(&path).unwrap();
        assert_eq!(st.table_open_path(&path).unwrap().name, "Game");
    }
}

#[test]
fn a_path_on_this_pc_is_not_taken_for_another_computer() {
    for here in [
        r"script.rhai",
        r"more\script.rhai",
        r"..\script.rhai",
        r"C:\tables\script.rhai",
        r"\tables\script.rhai",
        "/home/me/script.rhai",
        r"\\?\C:\tables\script.rhai",
    ] {
        assert!(!leads_elsewhere(here), "{here}");
    }
    assert!(leads_elsewhere(r"\\.\C:\tables\script.rhai"));
    assert!(leads_elsewhere(r"\??\C:\tables\script.rhai"));
}

#[test]
fn opening_a_table_never_goes_to_another_computer_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let path = table_with(dir.path(), ELSEWHERE[0]);
    let st = AppState::new();
    st.settings_set_extensions_on_open(ExtOnOpen::On);
    let done = st
        .table_open_path(&path)
        .unwrap()
        .extensions_on_open
        .unwrap();
    assert_eq!(done.turned_on, ["good"]);
    assert_eq!(done.failed.len(), 1);
    assert!(
        done.failed[0].error.contains("another computer"),
        "{:?}",
        done.failed
    );
}

#[test]
fn a_script_on_another_computer_is_not_added_to_a_table_either() {
    let st = AppState::new();
    let said = st.ext_add_path(Path::new(ELSEWHERE[0])).unwrap_err();
    assert!(
        said.contains("UNC and raw device paths are blocked"),
        "{said}"
    );
    assert!(st.ext_state().is_empty());
    assert!(!st.table_get().dirty);
}

/// Even when `table.path` points at another computer, `ext_add_path` strictly blocks UNC/device
/// paths pre-open.
#[cfg(windows)]
#[test]
fn a_table_on_another_computer_keeps_the_scripts_next_to_it() {
    let st = AppState::new();
    st.table.lock().unwrap().path = Some(r"\\127.0.0.1\caelbit-none\game.toml".into());
    let said = st.ext_add_path(Path::new(ELSEWHERE[0])).unwrap_err();
    assert!(
        said.contains("UNC and raw device paths are blocked"),
        "{said}"
    );
    assert!(st.table.lock().unwrap().table.extensions.is_empty());
}
