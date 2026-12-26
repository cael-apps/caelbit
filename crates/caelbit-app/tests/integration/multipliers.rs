//! Multipliers: a game can keep 500 gold as 50000000. An entry that says so shows 500 and takes
//! 500, and so does everything else in the table; only the memory holds the large number.

use caelbit_app::background::{freeze_once, HotkeyRunner};
use caelbit_app::state::EntryPatch;
use caelbit_app::AppState;
use caelbit_core::fake::FakeProcess;
use caelbit_core::multiplier::Multiplier;
use caelbit_core::process::{MemoryAccess, RegionKind};
use caelbit_core::table::{Entry, FreezeKind, Hotkey, HotkeyAction, ValueNames};
use caelbit_core::value::ValueType;
use serde_json::json;
use std::sync::Arc;

const GOLD: u64 = 0x2000_0100; // 8 bytes, 100000 times the game's number
const OTHER: u64 = 0x2000_0200; // where a second copy of it is
const FOOD: u64 = 0x2000_0300; // 4 bytes, ten times the game's number
const MEN: u64 = 0x2000_0400; // 4 bytes, the game's number as it is
const MORALE: u64 = 0x2000_0500; // a decimal number: 0.5 for 50%

struct Game {
    memory: Arc<FakeProcess>,
    st: AppState,
}

fn game() -> Game {
    let memory = Arc::new(FakeProcess::new());
    memory.add_region(0x2000_0000, 0x10000, true, RegionKind::Private);
    let st = AppState::new();
    st.attach_program(memory.clone(), "Game.exe");
    let g = Game { memory, st };
    g.write(GOLD, 50_000_000);
    g.write(OTHER, 50_000_000);
    g.memory.write_u32(FOOD, 1234);
    g.memory.write_u32(MEN, 40);
    g.memory.write_f32(MORALE, 0.5);
    g
}

impl Game {
    fn write(&self, addr: u64, n: i64) {
        self.memory.write_bytes(addr, &n.to_le_bytes());
    }
    fn read(&self, addr: u64) -> i64 {
        let mut b = [0u8; 8];
        assert!(self.memory.read(addr, &mut b));
        i64::from_le_bytes(b)
    }
    fn add(&self, e: Entry) -> u64 {
        self.st.entry_add(e)
    }
    /// What the table shows for an entry right now.
    fn shown(&self, id: u64) -> String {
        let v = self.st.table_values().into_iter().find(|v| v.id == id);
        v.unwrap().value.unwrap()
    }
    fn set(&self, id: u64, text: &str) {
        let done = self.st.entries_set_value(&[id], text).unwrap();
        assert_eq!(done.warning, None);
    }
    /// Press one key, with the game in front.
    fn press(&self, vk: u32) {
        let mut keys = HotkeyRunner::new();
        keys.poll(&self.st, &|_| false, false);
        keys.poll(&self.st, &|k| k == vk, false);
    }
    fn log(&self) -> String {
        let lines: Vec<String> = self.st.log_since(0).into_iter().map(|l| l.text).collect();
        lines.join("\n")
    }
}

fn times(m: &str) -> Option<Multiplier> {
    Multiplier::from_text(m).unwrap()
}

fn entry(name: &str, vt: ValueType, addr: u64, m: &str) -> Entry {
    let mut e = Entry::new(name, vt, &format!("{addr:X}"));
    e.multiplier = times(m);
    e
}
fn gold() -> Entry {
    entry("Gold", ValueType::I64, GOLD, "100000")
}
fn food() -> Entry {
    entry("Food", ValueType::I32, FOOD, "10")
}

#[test]
fn the_table_shows_and_takes_the_games_number() {
    let g = game();
    let (gold, food) = (g.add(gold()), g.add(food()));
    assert_eq!(g.shown(gold), "500");
    assert_eq!(g.shown(food), "123.4");
    g.set(gold, "12.5");
    assert_eq!(g.read(GOLD), 1_250_000);
    g.set(gold, "1234,5");
    assert_eq!(g.read(GOLD), 123_450_000);
    assert_eq!(g.shown(gold), "1234.5");

    let morale = g.add(entry("Morale", ValueType::F32, MORALE, "0.01"));
    assert_eq!(g.shown(morale), "50");
    g.set(morale, "75");
    assert_eq!(g.memory.read_f32(MORALE), 0.75);
}

#[test]
fn the_window_also_gets_the_number_in_memory() {
    let g = game();
    g.add(gold());
    g.add(entry("Men", ValueType::U32, MEN, ""));
    let out = serde_json::to_value(g.st.table_values()).unwrap();
    assert_eq!(out[0]["value"], "500");
    assert_eq!(out[0]["in_memory"], "50000000");
    assert_eq!(out[1]["value"], "40");
    assert!(out[1]["in_memory"].is_null(), "{}", out[1]);
    // and the editor's preview, which works on an entry that isn't saved yet
    let typed =
        json!({ "name": "Gold", "type": "i64", "address": "20000100", "multiplier": " 100000 " });
    let seen = g.st.entry_preview(&serde_json::from_value(typed).unwrap());
    assert_eq!(seen.value.as_deref(), Some("500"));
    assert_eq!(seen.in_memory.as_deref(), Some("50000000"));
}

#[test]
fn several_entries_each_read_the_number_with_their_own_multiplier() {
    let g = game();
    let ids = [
        g.add(gold()),
        g.add(food()),
        g.add(entry("Men", ValueType::U32, MEN, "")),
    ];
    g.st.entries_set_value(&ids, "700").unwrap();
    assert_eq!(g.read(GOLD), 70_000_000);
    assert_eq!(g.memory.read_u32(FOOD), 7000);
    assert_eq!(g.memory.read_u32(MEN), 700);
}

#[test]
fn what_cannot_go_in_is_said_in_the_games_numbers() {
    let g = game();
    let (gold, food) = (g.add(gold()), g.add(food()));
    let err = g.st.entries_set_value(&[food], "300000000").unwrap_err();
    assert!(
        err.contains("Food: 300000000 is too large for this entry. The largest number it can hold is 214748364.7."),
        "{err}"
    );
    let err = g.st.entries_set_value(&[gold], "1,500").unwrap_err();
    assert!(err.contains("could mean 1500 or 1.500"), "{err}");
    let err = g.st.entries_set_value(&[gold], "lots").unwrap_err();
    assert!(err.contains("\"lots\" isn't a number"), "{err}");
    assert_eq!(g.read(GOLD), 50_000_000);
    assert_eq!(g.memory.read_u32(FOOD), 1234);
}

#[test]
fn freezing_keeps_the_exact_number_in_memory() {
    let g = game();
    g.write(GOLD, 51_273_941);
    let id = g.add(gold());
    g.st.entries_freeze(&[id], true).unwrap();
    g.write(GOLD, 100);
    freeze_once(&g.st);
    assert_eq!(g.read(GOLD), 51_273_941);
    // a value set while frozen is the one kept from then on
    g.set(id, "600");
    g.write(GOLD, 100);
    freeze_once(&g.st);
    assert_eq!(g.read(GOLD), 60_000_000);
}

#[test]
fn a_one_way_freeze_goes_by_what_is_in_memory() {
    let g = game();
    let mut e = gold();
    e.freeze = FreezeKind::NoDrop;
    let id = g.add(e);
    g.st.entries_freeze(&[id], true).unwrap();
    g.write(GOLD, 50_000_001); // 500.00001: up, by the least there is
    freeze_once(&g.st);
    assert_eq!(g.read(GOLD), 50_000_001);
    g.write(GOLD, 50_000_000);
    freeze_once(&g.st);
    assert_eq!(g.read(GOLD), 50_000_001);
}

#[test]
fn hotkeys_and_the_step_are_in_the_games_numbers() {
    let g = game();
    let key = |keys: &str, action, value: Option<&str>| Hotkey {
        keys: keys.into(),
        action,
        value: value.map(String::from),
    };
    let mut e = gold();
    e.hotkeys = vec![
        key("F1", HotkeyAction::Set, Some("250")),
        key("F2", HotkeyAction::Increase, Some("100")),
        key("F3", HotkeyAction::Decrease, None),
    ];
    let id = g.add(e.clone());
    g.press(0x70);
    assert_eq!(g.read(GOLD), 25_000_000);
    g.press(0x71);
    assert_eq!(g.read(GOLD), 35_000_000);
    g.press(0x72); // no amount and no step: 1 of the game's
    assert_eq!(g.read(GOLD), 34_900_000);
    e.step = Some("0.5".into());
    g.st.entry_update(id, e).unwrap();
    g.press(0x72);
    assert_eq!(g.read(GOLD), 34_850_000);
    // what the game keeps behind the decimals stays as it is
    g.write(GOLD, 51_273_941);
    g.press(0x71);
    assert_eq!(g.read(GOLD), 61_273_941);
}

#[test]
fn a_step_the_game_has_no_number_for_is_said_in_the_log() {
    let g = game();
    let mut e = food();
    e.step = Some("0.01".into());
    e.hotkeys = vec![Hotkey {
        keys: "F2".into(),
        action: HotkeyAction::Increase,
        value: None,
    }];
    g.add(e);
    g.press(0x71);
    assert_eq!(g.memory.read_u32(FOOD), 1234);
    let said = "The step 0.01 is too small for this entry: it changes by 0.1 at least.";
    assert!(g.log().contains(said), "{}", g.log());
}

#[test]
fn names_for_values_go_by_the_games_number() {
    let g = game();
    let mut e = gold();
    e.values = ValueNames::of(&[("0", "Poor"), ("500", "Rich")]);
    let id = g.add(e);
    let name = || g.st.table_values().remove(0).value_name;
    assert_eq!(name().as_deref(), Some("Rich"));
    g.set(id, "poor");
    assert_eq!(g.read(GOLD), 0);
    assert_eq!(name().as_deref(), Some("Poor"));
    // a row picked from the list sends its number
    g.st.entries_set_number(&[id], "500").unwrap();
    assert_eq!(g.read(GOLD), 50_000_000);
}

#[test]
fn linked_copies_share_the_multiplier() {
    let g = game();
    let a = g.add(gold());
    let b = g.add(entry("Gold again", ValueType::I64, OTHER, "100000"));
    let id = g.st.link_copies(&[a, b]).unwrap();
    g.write(OTHER, 1_250_000);
    let v = g.st.table_values().remove(0);
    assert_eq!(v.copies[0].value.as_deref(), Some("12.5"));
    assert!(!v.copies[0].same);
    g.set(id, "30");
    assert_eq!((g.read(GOLD), g.read(OTHER)), (3_000_000, 3_000_000));
    // each becomes an entry of its own again, with the multiplier, both ways of taking them apart
    let new = g.st.unlink_copies(id).unwrap();
    assert_eq!(g.shown(new[0]), "30");
    let id = g.st.link_copies(&[id, new[0]]).unwrap();
    let split = g.st.entry_copy_action(id, 0, "split").unwrap().unwrap();
    assert_eq!(g.shown(split), "30");
}

#[test]
fn entries_with_different_multipliers_cannot_be_linked() {
    let g = game();
    let a = g.add(gold());
    let b = g.add(entry("Income", ValueType::I64, OTHER, "1000"));
    let c = g.add(entry("Plain", ValueType::I64, OTHER, ""));
    for other in [b, c] {
        let err = g.st.link_copies(&[a, other]).unwrap_err();
        assert!(
            err.contains("has a different multiplier than \"Gold\""),
            "{err}"
        );
    }
    assert_eq!(g.st.table_get().entries.len(), 3);
}

#[test]
fn undo_speaks_of_the_games_number() {
    let g = game();
    let id = g.add(gold());
    let done = g.st.entries_set_value(&[id], "600").unwrap();
    assert_eq!(g.st.undo_change(done.change.unwrap()).unwrap(), None);
    assert_eq!(g.read(GOLD), 50_000_000);
    // a place that is left alone is named with what it was
    let done = g.st.entries_set_value(&[id], "600").unwrap();
    g.st.entry_update(id, entry("Gold", ValueType::I64, OTHER, "100000"))
        .unwrap();
    let err = g.st.undo_change(done.change.unwrap()).unwrap_err();
    assert!(err.contains("It was 500 before."), "{err}");
    // also when the entry is gone by then
    let done = g.st.entries_set_value(&[id], "700").unwrap();
    g.st.entry_delete(&[id]);
    g.write(OTHER, 1);
    let err = g.st.undo_change(done.change.unwrap()).unwrap_err();
    assert!(err.contains("It was 500 before."), "{err}");
}

#[test]
fn the_multiplier_can_be_given_to_several_entries_at_once() {
    let g = game();
    let mut plain = entry("Gold", ValueType::I64, GOLD, "");
    plain.hex = true;
    let a = g.add(plain);
    let b = g.add(entry("Again", ValueType::I64, OTHER, ""));
    let mut text = Entry::new("Name", ValueType::String, "20000600");
    text.length = Some(8);
    let t = g.add(text);
    let give = |ids: &[u64], m: &str| {
        let patch: EntryPatch = serde_json::from_value(json!({ "multiplier": m })).unwrap();
        g.st.entries_patch(ids, &patch)
    };
    g.st.entries_freeze(&[a], true).unwrap();
    give(&[a, b, t], "100000").unwrap();
    assert_eq!((g.shown(a), g.shown(b)), ("500".into(), "500".into()));
    let table = g.st.table_get();
    assert!(!table.entries[0].entry.hex, "no hex with a multiplier");
    assert_eq!(table.entries[2].entry.multiplier, None, "text has none");
    assert!(table.entries[0].frozen, "the number in memory is the same");

    // something else is changed: the multiplier stays, and so does what it rules out
    let patch = |p: serde_json::Value| {
        let patch: EntryPatch = serde_json::from_value(p).unwrap();
        g.st.entries_patch(&[a], &patch).unwrap();
        g.st.table_get().entries[0].entry.clone()
    };
    assert_eq!(
        patch(json!({ "group": "Realm" })).multiplier,
        times("100000")
    );
    assert!(!patch(json!({ "hex": true })).hex);
    // what is no multiplier changes nothing
    for wrong in ["0", "-1", "many"] {
        assert!(give(&[a, b], wrong).is_err(), "{wrong}");
    }
    assert_eq!(g.shown(a), "500");
    // nothing typed takes it away, and an entry that becomes text loses it
    give(&[b], "").unwrap();
    assert_eq!(g.shown(b), "50000000");
    assert_eq!(patch(json!({ "value_type": "string" })).multiplier, None);
    assert_eq!(patch(json!({ "value_type": "i64" })).multiplier, None);
}

#[test]
fn an_entry_that_is_saved_from_the_editor_is_tidied_too() {
    let g = game();
    let typed = json!({ "name": "Gold", "type": "i64", "address": "20000100", "multiplier": "100000", "hex": true });
    let id = g.add(serde_json::from_value(typed.clone()).unwrap());
    assert_eq!(g.shown(id), "500");
    assert!(!g.st.table_get().entries[0].entry.hex);
    g.st.entry_update(id, serde_json::from_value(typed).unwrap())
        .unwrap();
    assert!(!g.st.table_get().entries[0].entry.hex);
    // (what the window reads back is a number)
    let out = serde_json::to_value(g.st.table_get()).unwrap();
    assert_eq!(out["entries"][0]["entry"]["multiplier"], 100000);
    // an entry without one is sent as null by the window
    let none = json!({ "name": "Gold", "type": "i64", "address": "20000100", "multiplier": null });
    g.st.entry_update(id, serde_json::from_value(none).unwrap())
        .unwrap();
    assert_eq!(g.shown(id), "50000000");
}

#[test]
fn a_multiplier_is_saved_with_the_table() {
    let g = game();
    g.add(gold());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("game.toml");
    g.st.table_save_path(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("multiplier = 100000"), "{text}");
    g.st.table_open_path(&path).unwrap();
    assert_eq!(g.st.table_values()[0].value.as_deref(), Some("500"));
}

#[test]
fn scans_and_writes_to_an_address_stay_with_the_number_in_memory() {
    let g = game();
    g.add(gold());
    g.st.write_addresses(&[GOLD], ValueType::I64, "700")
        .unwrap();
    assert_eq!(g.read(GOLD), 700);
}
