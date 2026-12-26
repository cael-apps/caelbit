//! CaelBit writes only where it means to: nothing stays frozen in a program it has let go of, an
//! undo leaves memory alone that is used for something else by now, and a short text or a few
//! bytes don't wipe what lies behind them.

use caelbit_app::background::freeze_once;
use caelbit_app::AppState;
use caelbit_core::fake::FakeProcess;
use caelbit_core::process::{MemoryAccess, Module, Region, RegionKind};
use caelbit_core::table::Entry;
use caelbit_core::value::ValueType;
use std::sync::{Arc, Mutex, OnceLock};

const HEAP: u64 = 0x2000_0000;

/// A made-up program with some memory to write to.
fn program() -> Arc<FakeProcess> {
    let fp = Arc::new(FakeProcess::new());
    fp.add_region(HEAP, 0x10000, true, RegionKind::Private);
    fp
}

fn working_with(fp: &Arc<FakeProcess>) -> AppState {
    let st = AppState::new();
    st.attach_program(fp.clone(), "Game.exe");
    st
}

fn bytes_at(fp: &FakeProcess, addr: u64, n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    assert!(fp.read(addr, &mut b));
    b
}

fn log_text(st: &AppState) -> String {
    let lines: Vec<String> = st.log_since(0).into_iter().map(|l| l.text).collect();
    lines.join("\n")
}

// ------------------------------------------------------------ frozen values

#[test]
fn nothing_stays_frozen_when_another_program_is_chosen() {
    let game = program();
    game.write_u32(HEAP + 0x100, 7);
    let st = working_with(&game);
    let id = st.entry_add_address(HEAP + 0x100, ValueType::U32, Some("Gold"), None);
    st.entries_freeze(&[id], true).unwrap();

    let other = program();
    other.write_u32(HEAP + 0x100, 999);
    st.attach_program(other.clone(), "Other.exe"); // straight from one to the other
    assert!(!st.table_values()[0].frozen);
    freeze_once(&st);
    assert_eq!(other.read_u32(HEAP + 0x100), 999);
}

#[test]
fn letting_go_of_the_program_unfreezes_and_the_log_says_so() {
    let game = program();
    let st = working_with(&game);
    let a = st.entry_add_address(HEAP + 0x100, ValueType::U32, Some("Gold"), None);
    let b = st.entry_add_address(HEAP + 0x104, ValueType::U32, Some("Wood"), None);
    st.entry_add_address(HEAP + 0x108, ValueType::U32, Some("Stone"), None);
    st.entries_freeze(&[a, b], true).unwrap();
    st.detach(Some("Detached"));
    assert!(st.table_values().iter().all(|v| !v.frozen));
    assert!(
        log_text(&st).contains("Detached. 2 entries are no longer frozen."),
        "{}",
        log_text(&st)
    );
}

#[test]
fn the_log_says_nothing_about_freezing_when_nothing_was_frozen() {
    let game = program();
    let st = working_with(&game);
    st.entry_add_address(HEAP + 0x100, ValueType::U32, Some("Gold"), None);
    st.detach(Some("Detached"));
    assert!(!log_text(&st).contains("frozen"), "{}", log_text(&st));
}

/// A program that closes, and another is chosen in its place, in the middle of one read or write:
/// the first one after `armed` is set.
struct ClosesMidway {
    inner: Arc<FakeProcess>,
    st: OnceLock<Arc<AppState>>,
    next: Arc<FakeProcess>,
    armed: Mutex<bool>,
}
impl ClosesMidway {
    fn new(next: &Arc<FakeProcess>) -> (Arc<Self>, Arc<AppState>) {
        let st = Arc::new(AppState::new());
        let game = Arc::new(ClosesMidway {
            inner: program(),
            st: OnceLock::new(),
            next: next.clone(),
            armed: Mutex::new(false),
        });
        let _ = game.st.set(st.clone());
        st.attach_program(game.clone(), "Game.exe");
        (game, st)
    }
    fn maybe_close(&self) {
        if std::mem::take(&mut *self.armed.lock().unwrap()) {
            let st = self.st.get().unwrap();
            st.attach_program(self.next.clone(), "Other.exe");
        }
    }
}
impl MemoryAccess for ClosesMidway {
    fn pid(&self) -> u32 {
        self.inner.pid()
    }
    fn pointer_size(&self) -> usize {
        self.inner.pointer_size()
    }
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
        self.maybe_close();
        self.inner.read(addr, buf)
    }
    fn write(&self, addr: u64, data: &[u8]) -> bool {
        self.maybe_close();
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
fn a_value_read_from_a_program_that_is_gone_by_then_is_not_frozen_in_the_next() {
    let other = program();
    let (game, st) = ClosesMidway::new(&other);
    let id = st.entry_add_address(HEAP + 0x100, ValueType::U32, Some("Gold"), None);
    *game.armed.lock().unwrap() = true;
    let said = st.entries_freeze(&[id], true).unwrap_err();
    assert!(said.contains("closed"), "{said}");
    assert!(!st.table_values()[0].frozen);
}

#[test]
fn a_change_in_a_program_that_is_gone_by_then_cannot_be_undone_in_the_next() {
    let other = program();
    other.write_u32(HEAP + 0x100, 999);
    let (game, st) = ClosesMidway::new(&other);
    let id = st.entry_add_address(HEAP + 0x100, ValueType::U32, Some("Gold"), None);
    *game.armed.lock().unwrap() = true; // (the first read is the one that remembers what was there)
    let change = st.entries_set_value(&[id], "9").unwrap().change;
    assert_eq!(change, None);
    assert!(st.restore_entry(id).is_err());
    assert_eq!(other.read_u32(HEAP + 0x100), 999);
}

// ------------------------------------------------------------ undo

/// An entry that follows a pointer at `HEAP` to a value at `HEAP + 0x100`, which holds 5.
fn gold_behind_a_pointer(game: &FakeProcess, st: &AppState) -> u64 {
    game.write_ptr(HEAP, HEAP + 0x100);
    game.write_u32(HEAP + 0x100, 5);
    st.entry_add(Entry::new("Gold", ValueType::U32, &format!("[{HEAP:X}]")))
}

/// What loading a save does: the value lives somewhere else now, and the memory it was in is
/// used for something else.
fn load_a_save(game: &FakeProcess) {
    game.write_ptr(HEAP, HEAP + 0x200);
    game.write_u32(HEAP + 0x200, 50);
    game.write_u32(HEAP + 0x100, 123_456);
}

#[test]
fn undo_leaves_the_old_place_alone_once_the_entry_has_moved() {
    let game = program();
    let st = working_with(&game);
    let id = gold_behind_a_pointer(&game, &st);
    let change = st.entries_set_value(&[id], "9").unwrap().change.unwrap();
    load_a_save(&game);
    let said = st.undo_change(change).expect_err("nothing was put back");
    assert_eq!(game.read_u32(HEAP + 0x100), 123_456, "something else's now");
    assert_eq!(
        game.read_u32(HEAP + 0x200),
        50,
        "the loaded save's own value"
    );
    assert!(said.contains("Gold") && said.contains("moved"), "{said}");
    assert!(
        said.contains("It was 5"),
        "the value to type instead: {said}"
    );
}

#[test]
fn restoring_the_previous_value_leaves_a_moved_entry_alone_too() {
    let game = program();
    let st = working_with(&game);
    let id = gold_behind_a_pointer(&game, &st);
    st.entries_set_value(&[id], "9").unwrap();
    load_a_save(&game);
    assert!(st.restore_entry(id).is_err());
    assert_eq!(game.read_u32(HEAP + 0x100), 123_456);
}

#[test]
fn an_undo_that_puts_nothing_back_leaves_the_frozen_value_as_it_is() {
    let game = program();
    let st = working_with(&game);
    let id = gold_behind_a_pointer(&game, &st);
    st.entries_set_value(&[id], "9").unwrap();
    load_a_save(&game);
    st.entries_freeze(&[id], true).unwrap(); // at 50, the loaded save's value
    assert!(st.restore_entry(id).is_err());
    freeze_once(&st);
    assert_eq!(game.read_u32(HEAP + 0x200), 50);
}

#[test]
fn undo_puts_back_what_is_still_in_place_and_names_what_is_not() {
    let game = program();
    let st = working_with(&game);
    let moved = gold_behind_a_pointer(&game, &st);
    game.write_u32(HEAP + 0x300, 70);
    let stays = st.entry_add_address(HEAP + 0x300, ValueType::U32, Some("Wood"), None);
    let change = st
        .entries_set_value(&[moved, stays], "9")
        .unwrap()
        .change
        .unwrap();
    load_a_save(&game);
    let said = st.undo_change(change).unwrap().expect("a warning");
    assert_eq!(game.read_u32(HEAP + 0x300), 70);
    assert!(said.contains("Gold") && !said.contains("Wood"), "{said}");
}

#[test]
fn an_undo_that_could_do_nothing_can_be_tried_again() {
    let game = program();
    let st = working_with(&game);
    let id = gold_behind_a_pointer(&game, &st);
    let change = st.entries_set_value(&[id], "9").unwrap().change.unwrap();
    game.write_ptr(HEAP, 0); // a save is loading: the value can't be found for a moment
    assert!(st.undo_change(change).is_err());
    assert!(st.restore_entry(id).is_err());
    game.write_ptr(HEAP, HEAP + 0x100);
    assert_eq!(st.undo_change(change).unwrap(), None);
    assert_eq!(game.read_u32(HEAP + 0x100), 5);
    assert!(st.undo_change(change).is_err(), "only once");
}

#[test]
fn undo_puts_the_linked_copies_back_that_have_not_moved() {
    let game = program();
    let st = working_with(&game);
    game.write_u32(HEAP + 0x300, 70);
    game.write_u32(HEAP + 0x400, 71);
    game.write_ptr(HEAP, HEAP + 0x100);
    game.write_u32(HEAP + 0x100, 5);
    let mut e = Entry::new("Wood", ValueType::U32, &format!("{:X}", HEAP + 0x300));
    e.copies = vec![format!("{:X}", HEAP + 0x400), format!("[{HEAP:X}]")];
    let id = st.entry_add(e);
    let change = st.entries_set_value(&[id], "9").unwrap().change.unwrap();
    load_a_save(&game);
    let said = st.undo_change(change).unwrap().expect("a warning");
    assert_eq!(game.read_u32(HEAP + 0x300), 70);
    assert_eq!(game.read_u32(HEAP + 0x400), 71);
    assert_eq!(game.read_u32(HEAP + 0x100), 123_456);
    assert!(said.contains("Wood: a linked copy has moved"), "{said}");
}

#[test]
fn undoing_an_entrys_change_still_goes_over_what_the_game_wrote_since() {
    // (the README says so: 9999 gold, 10 spent, undo: back to 5)
    let game = program();
    let st = working_with(&game);
    let id = gold_behind_a_pointer(&game, &st);
    let change = st.entries_set_value(&[id], "9999").unwrap().change.unwrap();
    game.write_u32(HEAP + 0x100, 9989);
    assert_eq!(st.undo_change(change).unwrap(), None);
    assert_eq!(game.read_u32(HEAP + 0x100), 5);
}

#[test]
fn undoing_a_write_to_a_bare_address_needs_what_was_written_to_be_there_still() {
    // nothing says what a bare address is for, so this is all there is to go by
    let game = program();
    game.write_u32(HEAP + 0x100, 5);
    game.write_u32(HEAP + 0x200, 6);
    let st = working_with(&game);
    let change = st
        .write_addresses(&[HEAP + 0x100, HEAP + 0x200], ValueType::U32, "9")
        .unwrap()
        .change
        .unwrap();
    game.write_u32(HEAP + 0x100, 123_456);
    let said = st.undo_change(change).unwrap().expect("a warning");
    assert_eq!(game.read_u32(HEAP + 0x100), 123_456);
    assert_eq!(game.read_u32(HEAP + 0x200), 6, "this one is put back");
    assert!(said.contains(&format!("0x{:X}", HEAP + 0x100)), "{said}");
}

#[test]
fn undoing_a_write_to_addresses_that_overlap_puts_all_of_it_back() {
    let game = program();
    game.write_bytes(HEAP + 0x100, &[1, 2, 3, 4, 5, 6, 7, 8]);
    let st = working_with(&game);
    let places = [HEAP + 0x100, HEAP + 0x102, HEAP + 0x102];
    let change = st
        .write_addresses(&places, ValueType::U32, "0x0A0B0C0D")
        .unwrap()
        .change
        .unwrap();
    assert_eq!(st.undo_change(change).unwrap(), None);
    assert_eq!(
        bytes_at(&game, HEAP + 0x100, 8),
        [1, 2, 3, 4, 5, 6, 7, 8],
        "as before"
    );
}

#[test]
fn the_change_of_a_deleted_entry_is_undone_only_where_it_still_stands() {
    let game = program();
    let st = working_with(&game);
    let id = gold_behind_a_pointer(&game, &st);
    let change = st.entries_set_value(&[id], "9").unwrap().change.unwrap();
    st.entry_delete(&[id]);
    load_a_save(&game);
    assert!(st.undo_change(change).is_err());
    assert_eq!(game.read_u32(HEAP + 0x100), 123_456);

    let id = gold_behind_a_pointer(&game, &st);
    let change = st.entries_set_value(&[id], "9").unwrap().change.unwrap();
    st.entry_delete(&[id]);
    assert_eq!(st.undo_change(change).unwrap(), None);
    assert_eq!(game.read_u32(HEAP + 0x100), 5);
}

// ------------------------------------------------------------ bytes and text

/// An entry of this kind at `HEAP + 0x100`, where the memory holds `there`. Without a length of
/// its own an entry is 16 bytes long.
fn entry_over(
    game: &FakeProcess,
    st: &AppState,
    vt: ValueType,
    length: Option<u32>,
    there: &[u8],
) -> u64 {
    game.write_bytes(HEAP + 0x100, there);
    let mut e = Entry::new("It", vt, &format!("{:X}", HEAP + 0x100));
    e.length = length;
    st.entry_add(e)
}

const LETTERS: &[u8; 18] = b"ABCDEFGHIJKLMNOPQR";

#[test]
fn typing_one_byte_changes_one_byte() {
    let game = program();
    let st = working_with(&game);
    let id = entry_over(&game, &st, ValueType::Bytes, None, LETTERS);
    st.entries_set_value(&[id], "FF").unwrap();
    assert_eq!(bytes_at(&game, HEAP + 0x100, 18), b"\xFFBCDEFGHIJKLMNOPQR");
    st.restore_entry(id).unwrap();
    assert_eq!(bytes_at(&game, HEAP + 0x100, 18), LETTERS);
}

#[test]
fn a_shorter_text_is_ended_and_the_rest_is_left_alone() {
    let game = program();
    let st = working_with(&game);
    let id = entry_over(&game, &st, ValueType::String, None, LETTERS);
    st.entries_set_value(&[id], "Bob").unwrap();
    assert_eq!(bytes_at(&game, HEAP + 0x100, 18), b"Bob\0EFGHIJKLMNOPQR");
    assert_eq!(st.table_values()[0].value.as_deref(), Some("Bob"));
}

#[test]
fn a_shorter_wide_text_is_ended_by_a_whole_wide_zero() {
    let game = program();
    let st = working_with(&game);
    let id = entry_over(&game, &st, ValueType::Utf16, None, LETTERS);
    st.entries_set_value(&[id], "Hi").unwrap();
    assert_eq!(bytes_at(&game, HEAP + 0x100, 18), b"H\0i\0\0\0GHIJKLMNOPQR");
}

#[test]
fn a_text_as_long_as_the_entry_gets_no_ending_behind_it() {
    let game = program();
    let st = working_with(&game);
    let id = entry_over(&game, &st, ValueType::String, Some(3), LETTERS);
    st.entries_set_value(&[id], "Bob").unwrap();
    assert_eq!(bytes_at(&game, HEAP + 0x100, 6), b"BobDEF");
    st.entries_set_value(&[id], "Alexa").unwrap();
    assert_eq!(
        bytes_at(&game, HEAP + 0x100, 6),
        b"AleDEF",
        "cut, as before"
    );
}

#[test]
fn a_frozen_byte_entry_still_holds_all_its_bytes_after_one_is_typed() {
    let game = program();
    let st = working_with(&game);
    let id = entry_over(&game, &st, ValueType::Bytes, Some(4), LETTERS);
    st.entries_freeze(&[id], true).unwrap();
    st.entries_set_value(&[id], "FF").unwrap();
    game.write_bytes(HEAP + 0x100, &[0; 4]);
    freeze_once(&st);
    assert_eq!(bytes_at(&game, HEAP + 0x100, 5), b"\xFFBCDE");
    // ...and after that is put back
    st.restore_entry(id).unwrap();
    game.write_bytes(HEAP + 0x100, &[0; 4]);
    freeze_once(&st);
    assert_eq!(bytes_at(&game, HEAP + 0x100, 5), b"ABCDE");
}
