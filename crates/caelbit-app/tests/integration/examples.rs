//! The example table and extension in `examples/` must keep working.

use caelbit_core::address::{self, AddrCtx};
use caelbit_core::fake::FakeProcess;
use caelbit_core::process::{Proc, RegionKind};
use caelbit_core::script::{Control, Extension, HostCtx};
use caelbit_core::table;
use caelbit_core::value::ValueType;
use std::path::Path;

fn examples() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"))
}

/// A fake "Game.exe" laid out the way the examples expect.
fn fake_game() -> std::sync::Arc<FakeProcess> {
    let fp = std::sync::Arc::new(FakeProcess::new());
    fp.add_module("Game.exe", 0x1_4000_0000, 0x60_0000);
    fp.add_region(0x2000_0000, 0x10000, true, RegionKind::Private);
    // code: mov rax,[rip+disp] ; test rax,rax ; je +5 ; mov ecx,[rax+18]
    let code = 0x1_4000_1000u64;
    let player_ptr = 0x1_4000_5000u64;
    let disp = (player_ptr - (code + 7)) as u32;
    let mut bytes = vec![0x48, 0x8B, 0x05];
    bytes.extend_from_slice(&disp.to_le_bytes());
    bytes.extend_from_slice(&[0x48, 0x85, 0xC0, 0x74, 0x05, 0x8B, 0x48, 0x18]);
    fp.write_bytes(code, &bytes);
    fp.write_ptr(player_ptr, 0x2000_0000); // player object
    fp.write_u32(0x2000_0018, 500); // gold
    fp.write_ptr(0x2000_0040, 0x2000_1000); // stats
    fp.write_f32(0x2000_101C, 42.0); // health
    fp.write_bytes(0x2000_0080, b"Kliff\0");
    fp
}

#[test]
fn example_table_loads() {
    let t = table::load(&examples().join("example-table.toml")).unwrap();
    assert_eq!(t.name, "Example game");
    assert_eq!(t.entries.len(), 7);
    assert_eq!(t.extensions[0].file, "example-extension.rhai");
    // the table's version, and what it says about its extension
    assert_eq!(t.version, Some(1));
    assert_eq!(t.extensions[0].shown_name(), "Example helpers");
    assert!(
        t.extensions[0].needed
            && t.extensions[0]
                .about
                .as_deref()
                .is_some_and(|a| a.contains("Finds the player"))
    );
    // the readmes it names: its own, and its extension's
    assert_eq!(
        (t.readme_file(), t.extensions[0].readme_file()),
        (Some("example-table.md"), Some("example-extension.md"))
    );
    // a multiplier: the game keeps 100 times the number it shows
    let income = &t.entries[3];
    assert_eq!(income.shown(&50000i64.to_le_bytes()), "500");
    // names for values, both ways: a list of the table's that an entry names, and names of an entry's own
    let difficulty = &t.entries[1];
    assert_eq!(difficulty.list.as_deref(), Some("Levels"));
    assert_eq!(t.value_name(difficulty, &[2]), Some("Hard"));
    assert_eq!(t.value_for_name(difficulty, "easy"), Some("0"));
    let weather = &t.entries[6];
    assert!(weather.list.is_none() && weather.values.len() == 3);
    assert_eq!(t.value_name(weather, &[1]), Some("Rain"));
    assert_eq!(t.value_name(weather, &[9]), None);
    let silver = &t.entries[2];
    assert_eq!(silver.offsets_i64(), vec![0x40, 0x18]);
    assert_eq!(silver.hotkeys.len(), 2);
    let health = &t.entries[4];
    assert_eq!(health.value_type, ValueType::F32);
    assert_eq!(health.pattern.as_ref().unwrap().rip_disp, Some(3));
}

#[test]
fn example_extension_and_table_work_together() {
    let fp = fake_game();
    let host = HostCtx::new();
    let p: Proc = fp.clone();
    *host.proc.write().unwrap() = Some(p);
    *host.addr.lock().unwrap() = AddrCtx::new(fp.as_ref());
    let src = std::fs::read_to_string(examples().join("example-extension.rhai")).unwrap();
    let mut ext = Extension::from_source(
        "example-extension",
        "example-extension.rhai".into(),
        &src,
        host.clone(),
    )
    .unwrap();
    // a status line, then two sections with their own controls: Gold (a button and a number box)
    // and Health (a switch, and a picker for the amount the switch holds health at)
    let shape: Vec<String> = ext
        .controls()
        .iter()
        .map(|c| match c {
            Control::Section { label, .. } => format!("section {label}"),
            Control::Button { .. } => "button".into(),
            Control::Toggle { .. } => "toggle".into(),
            Control::Number { .. } => "number".into(),
            Control::Label { .. } => "label".into(),
            Control::Picker { .. } => "picker".into(),
        })
        .collect();
    assert_eq!(
        shape,
        [
            "label",
            "section Gold",
            "button",
            "number",
            "section Health",
            "toggle",
            "picker"
        ]
    );
    assert_eq!(ext.key_bindings()[0].0, "Ctrl+Shift+G");
    ext.attached().unwrap();
    ext.invoke(2, None).unwrap(); // give gold
    assert_eq!(fp.read_u32(0x2000_0018), 1500);
    ext.invoke(3, Some("777".into())).unwrap(); // set gold
    assert_eq!(fp.read_u32(0x2000_0018), 777);
    ext.refresh_labels();
    match &ext.controls()[0] {
        Control::Label { text, .. } => assert_eq!(text, "gold 777, health 42.0"),
        other => panic!("{other:?}"),
    }
    ext.invoke(5, Some("true".into())).unwrap(); // lock health
    ext.tick().unwrap();
    assert_eq!(fp.read_f32(0x2000_101C), 100.0);

    // the picker beside the switch chooses what health is held at. Its button says 100 before
    // anything is picked, because the script has a function for what it shows
    let picker_text = |ext: &Extension| match &ext.controls()[6] {
        Control::Picker { label, text, .. } => {
            assert_eq!(label, "at");
            text.clone()
        }
        other => panic!("{other:?}"),
    };
    ext.refresh_labels();
    assert_eq!(picker_text(&ext), "100");
    // its list is made when it is opened: three amounts, and what health is at that moment
    fp.write_f32(0x2000_101C, 37.0);
    let shown = ext.picker_rows(6).unwrap();
    let rows: Vec<(&str, &str)> = shown
        .rows
        .iter()
        .map(|(text, note)| (text.as_str(), note.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            ("50", "half"),
            ("100", "full"),
            ("200", "double"),
            ("37", "what it is now")
        ]
    );
    // picking a row hands the script that row's key, and the switch holds health there from then on
    ext.picker_pick(6, shown.list, 2).unwrap();
    assert_eq!(picker_text(&ext), "200");
    assert!(host
        .log
        .lock()
        .unwrap()
        .since(0)
        .iter()
        .any(|l| l.text == "Health will be held at 200"));
    ext.tick().unwrap();
    assert_eq!(fp.read_f32(0x2000_101C), 200.0);
    // "what it is now" is whatever health is when the list is opened
    fp.write_f32(0x2000_101C, 64.0);
    let shown = ext.picker_rows(6).unwrap();
    assert_eq!(
        shown.rows[3],
        ("64".to_string(), "what it is now".to_string())
    );
    ext.picker_pick(6, shown.list, 3).unwrap();
    assert_eq!(picker_text(&ext), "64");
    ext.tick().unwrap();
    assert_eq!(fp.read_f32(0x2000_101C), 64.0);

    // the table's entries resolve, including the pattern one and the name the extension registered
    let t = table::load(&examples().join("example-table.toml")).unwrap();
    let mut ctx = host.addr.lock().unwrap();
    let health = &t.entries[4];
    let a = address::resolve(
        fp.as_ref(),
        &mut ctx,
        health.address.as_deref(),
        health.pattern.as_ref(),
        &health.offsets_i64(),
    )
    .unwrap();
    assert_eq!(a, 0x2000_101C);
    let name = &t.entries[5];
    let a = address::resolve(fp.as_ref(), &mut ctx, name.address.as_deref(), None, &[]).unwrap();
    assert_eq!(a, 0x2000_0080);
}

/// The script in the README's part "A list to pick from" has to be one that works as it stands.
#[test]
fn the_picker_example_in_the_readme_works() {
    let readme = std::fs::read_to_string(examples().join("../README.md")).unwrap();
    let start = readme
        .find("```\nui_picker(\"Item to get\"")
        .expect("the README shows a picker")
        + 4;
    let end = start + readme[start..].find("```").expect("the example ends");
    let host = HostCtx::new();
    let mut ext = Extension::from_source(
        "readme",
        "readme.rhai".into(),
        &readme[start..end],
        host.clone(),
    )
    .unwrap();
    assert!(
        matches!(&ext.controls()[..], [Control::Picker { label, getter: None, .. }] if label == "Item to get")
    );
    // its three rows are the three shapes a row can have
    let shown = ext.picker_rows(0).unwrap();
    assert_eq!(
        shown.rows,
        [
            ("Rope".to_string(), String::new()),
            ("Scroll of Light".to_string(), String::new()),
            ("Potion of Healing".to_string(), "potion".to_string())
        ]
    );
    // each one hands the script its key: the text itself, a text, a number
    for (row, key) in [
        "Rope".to_string(),
        "scroll-light".to_string(),
        0x1F2_A3B4_C5D0_u64.to_string(),
    ]
    .iter()
    .enumerate()
    {
        let shown = ext.picker_rows(0).unwrap();
        ext.picker_pick(0, shown.list, row).unwrap();
        assert!(
            host.log
                .lock()
                .unwrap()
                .since(0)
                .iter()
                .any(|l| l.text == format!("picked {key}")),
            "{key}"
        );
    }
    // with three arguments the button shows the row that was picked last
    assert!(
        matches!(&ext.controls()[0], Control::Picker { text, .. } if text == "Potion of Healing")
    );
}

#[test]
fn example_extension_without_the_game() {
    let fp = std::sync::Arc::new(FakeProcess::new());
    fp.add_module("Other.exe", 0x1_4000_0000, 0x1000);
    let host = HostCtx::new();
    let p: Proc = fp.clone();
    *host.proc.write().unwrap() = Some(p);
    *host.addr.lock().unwrap() = AddrCtx::new(fp.as_ref());
    let src = std::fs::read_to_string(examples().join("example-extension.rhai")).unwrap();
    let mut ext = Extension::from_source(
        "example-extension",
        "example-extension.rhai".into(),
        &src,
        host.clone(),
    )
    .unwrap();
    // "Game.exe" isn't loaded: on_attach reports the problem instead of crashing
    let r = ext.attached();
    let logged = host.log.lock().unwrap().since(0);
    assert!(
        r.is_err() || logged.iter().any(|l| l.level == "warn"),
        "{r:?} {logged:?}"
    );
    ext.refresh_labels();
    ext.invoke(2, None).unwrap(); // (give gold) does nothing without the player
    ext.tick().unwrap();
    // the picker works without the player too: its list has the three amounts and no "now"
    let shown = ext.picker_rows(6).unwrap();
    assert_eq!(
        shown.rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
        ["50", "100", "200"]
    );
    ext.picker_pick(6, shown.list, 0).unwrap();
    assert!(matches!(&ext.controls()[6], Control::Picker { text, .. } if text == "50"));
    ext.invoke(5, Some("true".into())).unwrap(); // lock health: nothing to hold yet
    ext.tick().unwrap();
}

/// The table file in the README's part "The table file format" shows every option, so it has to
/// be a table that opens as it stands, names for values included.
#[test]
fn the_table_file_in_the_readme_opens() {
    let readme = std::fs::read_to_string(examples().join("../README.md")).unwrap();
    let part = readme
        .find("## The table file format")
        .expect("the README has that part");
    let start = part
        + readme[part..]
            .find("```toml\n")
            .expect("it shows a table file")
        + 8;
    let end = start + readme[start..].find("```").expect("the example ends");
    let t = table::from_toml(&readme[start..end])
        .unwrap_or_else(|e| panic!("the README's table file doesn't open: {e:#}"));
    assert_eq!(t.entries.len(), 2);
    // names for values: the first entry has names of its own, and names a list of the table's too
    let silver = &t.entries[0];
    let own: Vec<(&str, &str)> = silver
        .values
        .pairs()
        .iter()
        .map(|(number, name)| (number.as_str(), name.as_str()))
        .collect();
    assert_eq!(own, [("0", "Off"), ("0.5", "Half"), ("1", "On")]);
    assert_eq!(silver.list.as_deref(), Some("Weather"));
    assert_eq!(t.lists.len(), 1);
    assert_eq!(t.lists[0].name, "Weather");
    assert_eq!(t.lists[0].values.len(), 2);
    // the table's version, and an extension's line with everything it can carry
    assert_eq!(t.version, Some(3));
    assert_eq!(t.extensions.len(), 2);
    assert_eq!(
        (
            t.extensions[0].shown_name().as_str(),
            t.extensions[0].needed,
            t.extensions[0].about.is_some()
        ),
        ("My game", true, true)
    );
    assert_eq!(
        (
            t.extensions[1].shown_name().as_str(),
            t.extensions[1].needed,
            t.extensions[1].about.is_some()
        ),
        ("my-game-extras", false, false)
    );
}

/// The example table and its extension, packed into one file and opened from it: what someone
/// gets who is handed the examples as a one-file table.
#[test]
fn the_examples_readmes_are_shown() {
    let st = caelbit_app::AppState::new();
    let opened = st
        .table_open_path(&examples().join("example-table.toml"))
        .unwrap();
    assert_eq!(opened.readme.as_deref(), Some("example-table.md"));
    for (index, title, heading) in [
        (None, "Example game", "Example game"),
        (Some(0), "Example helpers", "Example helpers"),
    ] {
        let out = st.readme(index).unwrap();
        assert_eq!((out.title.as_str(), out.problem.as_deref()), (title, None));
        // each starts with its name as a heading, and is more than a line or two
        let first = serde_json::to_value(&out.blocks[0]).unwrap();
        assert_eq!(
            first,
            serde_json::json!({ "kind": "heading", "level": 1, "spans": [{ "kind": "text", "text": heading }] })
        );
        assert!(out.blocks.len() >= 6, "{title}: {}", out.blocks.len());
        // (the examples show what a readme can hold, so nothing in them should come out cut short)
        assert!(!serde_json::to_string(&out.blocks)
            .unwrap()
            .contains(caelbit_core::readme::CUT_SHORT));
    }
}

#[test]
fn the_examples_work_as_a_one_file_table() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("example-table-v1.zip");
    let st = caelbit_app::AppState::new();
    st.table_open_path(&examples().join("example-table.toml"))
        .unwrap();
    assert_eq!(
        st.table_save_name(caelbit_app::api::SaveKind::OneFile),
        "example-table-v1.zip"
    );
    st.table_save_path(&zip).unwrap();
    // the file holds the table, its script, and the two readmes the table names
    let packed = caelbit_core::pack::Packed::read(&zip).unwrap();
    assert_eq!(
        packed
            .files
            .iter()
            .map(|(p, _)| p.as_str())
            .collect::<Vec<_>>(),
        [
            "example-table.toml",
            "example-extension.rhai",
            "example-table.md",
            "example-extension.md"
        ]
    );
    assert_eq!(
        packed.script("example-extension.rhai").unwrap(),
        std::fs::read_to_string(examples().join("example-extension.rhai")).unwrap()
    );

    let st = caelbit_app::AppState::new();
    let fp: Proc = fake_game();
    st.attach_program(fp, "Game.exe");
    let opened = st.table_open_path(&zip).unwrap();
    assert_eq!(
        (opened.name.as_str(), opened.version, opened.entries.len()),
        ("Example game", Some(1), 7)
    );
    let ext = opened
        .extensions_on_open
        .expect("it comes with its extension");
    assert_eq!(
        (
            ext.extensions[0].name.as_str(),
            ext.extensions[0].needed,
            ext.ask
        ),
        ("Example helpers", true, true)
    );
    // the readmes come out of the zip
    assert!(ext.table_readme && ext.extensions[0].readme);
    assert_eq!(st.readme(None).unwrap().problem, None);
    assert_eq!(st.readme(Some(0)).unwrap().problem, None);
    st.ext_answer(Some(vec![0]), false);
    // the extension found the player, so the entry that starts from its name reads the game
    let name = opened
        .entries
        .iter()
        .find(|e| e.entry.name == "Player name")
        .unwrap();
    let v = st
        .table_values()
        .into_iter()
        .find(|v| v.id == name.id)
        .unwrap();
    assert_eq!(v.value.as_deref(), Some("Kliff"), "{:?}", v.error);
}
