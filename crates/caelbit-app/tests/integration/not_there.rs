//! Entries that can't be read for a while, because the game doesn't have the value right now: the
//! table shows `??`. Nothing is written then, and nothing is kept to be written later.

use caelbit_app::background::{freeze_once, HotkeyRunner};
use caelbit_app::AppState;
use caelbit_core::fake::FakeProcess;
use caelbit_core::process::RegionKind;
use caelbit_core::table::{Entry, Hotkey, HotkeyAction};
use caelbit_core::value::ValueType;
use std::sync::Arc;

const HEAP: u64 = 0x2000_0000;
const READ_ONLY: u64 = 0x3000_0000;
const F5: u32 = 0x74;

fn game() -> (Arc<FakeProcess>, AppState) {
    let game = Arc::new(FakeProcess::new());
    game.add_region(HEAP, 0x10000, true, RegionKind::Private);
    game.add_region(READ_ONLY, 0x1000, false, RegionKind::Private);
    let st = AppState::new();
    st.attach_program(game.clone(), "Game.exe");
    (game, st)
}

/// An entry that follows the pointer at `HEAP`. The game has the value at `HEAP + 0x100`: 5.
fn treasury() -> Entry {
    Entry::new("Treasury", ValueType::U32, &format!("[{HEAP:X}]"))
}

fn the_game_has_it(game: &FakeProcess, at: u64, n: u32) {
    game.write_ptr(HEAP, at);
    game.write_u32(at, n);
}

fn the_game_does_not_have_it(game: &FakeProcess) {
    game.write_ptr(HEAP, 0);
}

#[test]
fn a_number_typed_for_a_frozen_entry_that_cannot_be_read_is_not_kept_for_later() {
    let (game, st) = game();
    the_game_has_it(&game, HEAP + 0x100, 5);
    let id = st.entry_add(treasury());
    st.entries_freeze(&[id], true).unwrap();
    the_game_does_not_have_it(&game);
    assert!(st.entries_set_value(&[id], "9").is_err());
    the_game_has_it(&game, HEAP + 0x200, 50);
    freeze_once(&st);
    assert_eq!(
        game.read_u32(HEAP + 0x200),
        5,
        "what was frozen, not what was refused"
    );
}

#[test]
fn a_number_that_reached_a_linked_copy_is_kept() {
    let (game, st) = game();
    the_game_has_it(&game, HEAP + 0x100, 5);
    game.write_u32(HEAP + 0x300, 5);
    let id = st.entry_add(Entry {
        copies: vec![format!("{:X}", HEAP + 0x300)],
        ..treasury()
    });
    st.entries_freeze(&[id], true).unwrap();
    the_game_does_not_have_it(&game);
    let said = st.entries_set_value(&[id], "9").unwrap().warning.unwrap();
    assert!(said.contains("Treasury: it can't be read"), "{said}");
    freeze_once(&st);
    assert_eq!(game.read_u32(HEAP + 0x300), 9);
}

#[test]
fn what_is_said_about_an_entry_that_cannot_be_read() {
    let (game, st) = game();
    the_game_does_not_have_it(&game);
    let id = st.entry_add(treasury());
    assert_eq!(
        st.entries_set_value(&[id], "9").unwrap_err(),
        "Treasury: it can't be read right now, so it wasn't changed. Couldn't read memory at 0x0."
    );
    assert_eq!(
        st.entries_freeze(&[id], true).unwrap_err(),
        "Treasury: it can't be read right now, so it wasn't frozen. Couldn't read memory at 0x0."
    );
    // an address that can't be worked out: the same, with what is wrong with it
    let lost = st.entry_add(Entry::new("Men", ValueType::U32, "Helper+8"));
    for said in [
        st.entries_set_value(&[lost], "9").unwrap_err(),
        st.entries_freeze(&[lost], true).unwrap_err(),
    ] {
        assert!(
            said.starts_with("Men: it can't be read right now, so it wasn't ")
                && said.contains("Unknown name \"Helper\""),
            "{said}"
        );
    }
}

#[test]
fn memory_that_can_be_read_but_not_written_is_called_that() {
    let (_, st) = game();
    let id = st.entry_add_address(READ_ONLY, ValueType::U32, Some("Version"), None);
    let said = st.entries_set_value(&[id], "9").unwrap_err();
    assert!(said.contains("the memory may be read-only"), "{said}");
}

#[test]
fn hotkeys_say_it_in_the_log() {
    let (game, st) = game();
    the_game_does_not_have_it(&game);
    for action in [
        HotkeyAction::Set,
        HotkeyAction::Increase,
        HotkeyAction::ToggleFreeze,
    ] {
        st.entry_add(Entry {
            hotkeys: vec![Hotkey {
                keys: "F5".into(),
                action,
                value: Some("9".into()),
            }],
            ..treasury()
        });
    }
    let mut keys = HotkeyRunner::new();
    keys.poll(&st, &|_| false, false);
    keys.poll(&st, &|k| k == F5, false);
    let log: Vec<String> = st.log_since(0).into_iter().map(|l| l.text).collect();
    let said = |what: &str| {
        let text = format!("it can't be read right now, so it wasn't {what}.");
        log.iter().filter(|l| l.contains(&text)).count()
    };
    assert_eq!((said("changed"), said("frozen")), (2, 1), "{log:#?}");
}
