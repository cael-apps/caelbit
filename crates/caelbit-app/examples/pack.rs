//! Opens a table and saves it somewhere else, with the code CaelBit's window uses for Open and
//! Save as. A way to make a one-file table (or to unpack one) without the window:
//!
//! ```text
//! cargo run -p caelbit-app --example pack -- <the table> <where to save it>
//! ```
//!
//! The table is a table file (`.toml`) or a one-file table (`.zip`). Saving to a name that ends
//! in `.zip` gives a one-file table: the table, the scripts it lists, and `notes.md` if there is
//! one next to the table. Saving a one-file table to any other name unpacks it next to that file,
//! and writes over nothing.

use caelbit_app::api::SaveKind;
use caelbit_app::AppState;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [from, to] = args.as_slice() else {
        eprintln!("Give two paths: the table to open (.toml, or a one-file table's .zip), and where to save it (.zip packs it into one file).");
        std::process::exit(2);
    };
    let st = AppState::new();
    let done = st.table_open_path(Path::new(from)).and_then(|t| {
        println!(
            "Opened \"{}\"{}: {} entries, {} extensions",
            t.name,
            t.version
                .map(|v| format!(", version {v}"))
                .unwrap_or_default(),
            t.entries.len(),
            st.ext_state().len()
        );
        println!(
            "(as a one-file table CaelBit would suggest the name {})",
            st.table_save_name(SaveKind::OneFile)
        );
        st.table_save_path(Path::new(to))
    });
    match done {
        Ok(path) => println!("Saved {path}"),
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(1);
        }
    }
}
