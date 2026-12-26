//! What the tests about one-file tables and about choosing extensions share: a made-up game, and
//! a table for it in a folder.
#![allow(dead_code)]

use caelbit_app::AppState;
use caelbit_core::fake::FakeProcess;
use caelbit_core::process::{Proc, RegionKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Finds the game: gives CaelBit the name "Helper", which the table's entry starts from.
pub const HELPER: &str = "ui_button(\"Heal\", \"heal\");\nfn heal() { log(\"healed\"); }\nfn on_attach() { register_symbol(\"Helper\", 0x20000100); log(\"found the game\"); }\n";
pub const EXTRA: &str = "ui_label(\"Extra\", \"text\");\nfn text() { \"extra\" }\n";
pub const NOTES: &str = "# Notes\n\nWhat took time to find out. Not only ASCII: Ünïcödé.\n";

/// The made-up game's table file: one entry that starts from the name "Helper", and these
/// extension lines (each the lines of one `[[extension]]` block).
pub fn table_text(version: Option<u32>, extensions: &[&str]) -> String {
    let mut text = String::from("format = 1\nname = \"Game\"\n");
    if let Some(v) = version {
        text += &format!("version = {v}\n");
    }
    text += "process = \"Game.exe\"\n\n[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"Helper+18\"\n";
    for e in extensions {
        text += &format!("\n[[extension]]\n{e}\n");
    }
    text
}

/// The two extension lines of [`folder_table`].
pub const TWO: [&str; 2] = ["file = \"helper.rhai\"\nname = \"Helper\"\nabout = \"Finds the game's values.\"\nneeded = true", "file = \"scripts/extra.rhai\""];

/// A folder table in `dir`: `game.toml` (version 3) with its two scripts, one of them in a folder
/// of its own, and `notes.md`. Two more files lie next to it that don't belong to the table.
pub fn folder_table(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(dir.join("helper.rhai"), HELPER).unwrap();
    std::fs::write(dir.join("scripts").join("extra.rhai"), EXTRA).unwrap();
    std::fs::write(dir.join("notes.md"), NOTES).unwrap();
    std::fs::write(dir.join("other.txt"), "not the table's").unwrap();
    std::fs::write(dir.join("trainer.exe"), [0x4D, 0x5A, 0x90]).unwrap();
    let path = dir.join("game.toml");
    std::fs::write(&path, table_text(Some(3), &TWO)).unwrap();
    path
}

/// Start working with a made-up program called "Game.exe", which has 500 gold at 0x20000118.
pub fn attach_game(st: &AppState) -> Arc<FakeProcess> {
    let fp = Arc::new(FakeProcess::new());
    fp.add_module("Game.exe", 0x1_4000_0000, 0x1000);
    fp.add_region(0x2000_0000, 0x10000, true, RegionKind::Private);
    fp.write_u32(0x2000_0118, 500);
    let p: Proc = fp.clone();
    st.attach_program(p, "Game.exe");
    fp
}

/// Every file under `dir`, by its path from there with "/" between folders, in order.
pub fn files_in(dir: &Path) -> Vec<String> {
    fn walk(at: &Path, from: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(at).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, from, out);
            } else {
                out.push(
                    p.strip_prefix(from)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// Which of the table's extensions are on, in the table's order.
pub fn on(st: &AppState) -> Vec<bool> {
    st.ext_state().iter().map(|e| e.enabled).collect()
}

/// Is there a line in the Log from `source` with `part` in it?
pub fn logged(st: &AppState, source: &str, part: &str) -> bool {
    st.log_since(0)
        .iter()
        .any(|l| l.source == source && l.text.contains(part))
}

/// What the table's first entry shows right now: its value, or the reason it has none.
pub fn gold(st: &AppState) -> Result<String, String> {
    let v = st.table_values().remove(0);
    v.value.ok_or_else(|| v.error.unwrap_or_default())
}
