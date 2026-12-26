//! Readmes: a table and each of its extensions can name a Markdown file in the table's folder
//! that says how it is used (`readme = "game.md"` in the table file). CaelBit shows one when
//! asked, as pieces the window draws; a one-file table carries the readmes its table lists.

use crate::common::*;
use caelbit_app::AppState;
use caelbit_core::pack::Packed;
use caelbit_core::readme;
use caelbit_core::table;
use std::path::{Path, PathBuf};

const TABLE_README: &str = "# Game\n\nOpen the table, then turn **Helper** on. Ünïcödé too.\n";
const HELPER_README: &str = "# Helper\n\n- Press *Heal*.\n";

/// The table file of [`readme_table`]: the table names `table_readme`, its first extension names
/// `helper_readme`, and its second extension names none.
fn text_with_readmes(table_readme: &str, helper_readme: &str) -> String {
    let helper = format!("{}\nreadme = {helper_readme:?}", TWO[0]);
    table_text(Some(3), &[&helper, TWO[1]]).replacen(
        "process = ",
        &format!("readme = {table_readme:?}\nprocess = "),
        1,
    )
}

/// The folder table of `common` with readmes: `game.md` for the table and `docs/helper.md` for
/// its first extension. `notes.md` and two more files lie next to it, listed by nothing.
fn readme_table(dir: &Path) -> PathBuf {
    let path = folder_table(dir);
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(dir.join("game.md"), TABLE_README).unwrap();
    std::fs::write(dir.join("docs").join("helper.md"), HELPER_README).unwrap();
    std::fs::write(&path, text_with_readmes("game.md", "docs/helper.md")).unwrap();
    path
}

/// What is wrong with the table's readme, as the window would say it. Panics when it can be shown.
fn problem(st: &AppState, index: Option<usize>) -> String {
    let out = st.readme(index).unwrap();
    assert!(
        out.blocks.is_empty(),
        "nothing of it is shown: {:?}",
        out.blocks
    );
    out.problem.expect("a sentence that says what is wrong")
}

#[test]
fn a_table_and_an_extension_show_their_readmes() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    let opened = st.table_open_path(&readme_table(dir.path())).unwrap();
    // the window is told which of them has one: the table, and each extension
    assert_eq!(opened.readme.as_deref(), Some("game.md"));
    assert_eq!(st.table_get().readme.as_deref(), Some("game.md"));
    let exts = st.ext_state();
    assert_eq!(
        (exts[0].readme.as_deref(), exts[1].readme.as_deref()),
        (Some("docs/helper.md"), None)
    );

    // the table's readme: called by the table's name, and read into the pieces the window draws
    let out = st.readme(None).unwrap();
    assert_eq!(
        (out.title.as_str(), out.file.as_str(), out.problem),
        ("Game", "game.md", None)
    );
    assert_eq!(out.blocks, readme::parse(TABLE_README));
    assert!(out.blocks.len() == 2, "{:?}", out.blocks);
    // an extension's: called by the name the table gives the extension
    let out = st.readme(Some(0)).unwrap();
    assert_eq!(
        (out.title.as_str(), out.file.as_str(), out.problem),
        ("Helper", "docs/helper.md", None)
    );
    assert_eq!(out.blocks, readme::parse(HELPER_README));
    // what goes to the window is plain data
    let sent = serde_json::to_value(st.readme(Some(0)).unwrap()).unwrap();
    assert_eq!(
        sent["blocks"][0],
        serde_json::json!({ "kind": "heading", "level": 1, "spans": [{ "kind": "text", "text": "Helper" }] })
    );
    assert!(sent["problem"].is_null());

    // an extension without one, and one that isn't there, have nothing to show
    assert!(st.readme(Some(1)).unwrap_err().contains("has no readme"));
    assert!(st.readme(Some(9)).is_err());
    // showing a readme changes nothing
    assert!(!st.status().table_dirty);
}

#[test]
fn a_table_without_readmes_has_none() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    assert_eq!(st.table_get().readme, None);
    assert!(st.readme(None).unwrap_err().contains("has no readme"));
    let opened = st.table_open_path(&folder_table(dir.path())).unwrap();
    assert_eq!(opened.readme, None);
    assert!(
        serde_json::to_value(&opened).unwrap()["readme"].is_null(),
        "the window is told there is none"
    );
    assert!(st.ext_state().iter().all(|e| e.readme.is_none()));
    assert!(st.readme(None).is_err() && st.readme(Some(0)).is_err());
    // a new table has none either, also after a table that had one was open
    st.table_open_path(&readme_table(&dir.path().join("with")))
        .unwrap();
    assert_eq!(st.table_new().readme, None);
    assert!(st.readme(None).is_err());
}

#[test]
fn a_readme_in_a_folder_is_read_again_every_time() {
    // (so its author can change the file and click again)
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    st.table_open_path(&readme_table(dir.path())).unwrap();
    assert_eq!(st.readme(None).unwrap().blocks, readme::parse(TABLE_README));
    std::fs::write(dir.path().join("game.md"), "Now it says this.\n").unwrap();
    assert_eq!(
        st.readme(None).unwrap().blocks,
        readme::parse("Now it says this.\n")
    );
    // a file saved with a mark at its start that some editors write (a "byte order mark") reads the same
    std::fs::write(dir.path().join("game.md"), "\u{feff}# Marked\n").unwrap();
    assert_eq!(st.readme(None).unwrap().blocks, readme::parse("# Marked\n"));
}

#[test]
fn a_readme_that_is_listed_but_not_there_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    st.table_open_path(&readme_table(dir.path())).unwrap();
    std::fs::remove_file(dir.path().join("docs").join("helper.md")).unwrap();
    // the extension still has its button (the table lists a readme), and the window gets a sentence
    assert_eq!(st.ext_state()[0].readme.as_deref(), Some("docs/helper.md"));
    let out = st.readme(Some(0)).unwrap();
    assert_eq!(
        (out.title.as_str(), out.file.as_str()),
        ("Helper", "docs/helper.md")
    );
    let why = problem(&st, Some(0));
    assert!(
        why.contains("\"docs/helper.md\"")
            && why.contains("no such file")
            && why.contains(&dir.path().display().to_string()),
        "{why}"
    );
    // the table's own is still fine
    assert_eq!(st.readme(None).unwrap().problem, None);
}

#[test]
fn a_readme_is_a_md_file_inside_the_tables_folder_and_nothing_else_is_read() {
    let outer = tempfile::tempdir().unwrap();
    let dir = outer.path().join("table");
    let path = readme_table(&dir);
    // files a table has no business showing: one outside its folder, and ones that aren't Markdown
    let outside = outer.path().join("secret.md");
    std::fs::write(&outside, "SECRET outside the folder").unwrap();
    std::fs::write(dir.join("secret.txt"), "SECRET in a text file").unwrap();
    let st = AppState::new();
    let open_with = |table_readme: &str| {
        std::fs::write(&path, text_with_readmes(table_readme, "docs/helper.md")).unwrap();
        st.table_open_path(&path).unwrap();
    };

    let full = outside.display().to_string();
    let full_forward = full.replace('\\', "/");
    for out_of_it in [
        "../secret.md",
        "..\\secret.md",
        "docs/../../secret.md",
        full.as_str(),
        full_forward.as_str(),
        "/secret.md",
        "\\\\server\\share\\secret.md",
        "//server/share/secret.md",
        "C:secret.md",
    ] {
        open_with(out_of_it);
        let why = problem(&st, None);
        assert!(
            why.contains("has to be in the table's folder"),
            "{out_of_it}: {why}"
        );
        assert!(!why.contains("SECRET"), "{out_of_it}: {why}");
    }
    std::fs::write(dir.join(".md"), "SECRET with no name").unwrap();
    std::fs::write(dir.join("docs").join(".md"), "SECRET with no name").unwrap();
    for not_markdown in [
        "secret.txt",
        "helper.rhai",
        "game.toml",
        "notes",
        "notes.md.txt",
        ".md",
        "docs/.md",
    ] {
        open_with(not_markdown);
        let why = problem(&st, None);
        assert!(
            why.contains("not a Markdown file (.md)"),
            "{not_markdown}: {why}"
        );
        assert!(!why.contains("SECRET"), "{not_markdown}: {why}");
    }
    // the ending can be written in capitals, and the path with either slash
    std::fs::write(dir.join("docs").join("BIG.MD"), "# Capitals\n").unwrap();
    open_with("docs\\BIG.MD");
    assert_eq!(
        st.readme(None).unwrap().blocks,
        readme::parse("# Capitals\n")
    );
    // an extension's line is held to the same
    std::fs::write(&path, text_with_readmes("game.md", "../secret.md")).unwrap();
    st.table_open_path(&path).unwrap();
    assert!(problem(&st, Some(0)).contains("has to be in the table's folder"));
}

#[test]
fn a_readme_that_is_too_big_or_not_text_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    st.table_open_path(&readme_table(dir.path())).unwrap();
    let file = dir.path().join("game.md");
    // as big as a readme can be: shown
    std::fs::write(&file, "a".repeat(readme::MAX_BYTES)).unwrap();
    assert_eq!(st.readme(None).unwrap().problem, None);
    // one byte more: not shown, with the sizes in the sentence
    std::fs::write(&file, "a".repeat(readme::MAX_BYTES + 1)).unwrap();
    let why = problem(&st, None);
    assert!(why.contains("too big") && why.contains("512 KB"), "{why}");
    // a far bigger file gets the same sentence
    let huge = std::fs::File::create(&file).unwrap();
    huge.set_len(64 * 1024 * 1024).unwrap();
    drop(huge);
    let why = problem(&st, None);
    assert!(why.contains("too big") && why.contains("65536 KB"), "{why}");
    // something that isn't text
    std::fs::write(&file, [0x89, b'P', b'N', b'G', 0xFF, 0xFE, 0x00]).unwrap();
    let why = problem(&st, None);
    assert!(why.contains("isn't text"), "{why}");
    // a folder by that name
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(problem(&st, None).contains("no such file"));

    // inside a one-file table the same holds: too big, and not text
    let zip = dir.path().join("big-v3.zip");
    let files = vec![
        (
            "game.toml".to_string(),
            text_with_readmes("game.md", "docs/helper.md").into_bytes(),
        ),
        ("helper.rhai".to_string(), HELPER.into()),
        ("scripts/extra.rhai".to_string(), EXTRA.into()),
        (
            "game.md".to_string(),
            "a".repeat(readme::MAX_BYTES + 1).into_bytes(),
        ),
        ("docs/helper.md".to_string(), vec![0xFF, 0xFE, 0x00]),
    ];
    Packed {
        top: String::new(),
        table_file: "game.toml".into(),
        files,
    }
    .write(&zip)
    .unwrap();
    st.table_open_path(&zip).unwrap();
    let why = problem(&st, None);
    assert!(
        why.contains("too big") && why.contains("513 KB") && why.contains("512 KB"),
        "{why}"
    );
    assert!(problem(&st, Some(0)).contains("isn't text"));
}

#[test]
fn a_one_file_table_carries_the_readmes_its_table_lists() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("written");
    let zip = dir.path().join("handed out").join("game-v3.zip");
    std::fs::create_dir_all(zip.parent().unwrap()).unwrap();
    let st = AppState::new();
    st.table_open_path(&readme_table(&folder)).unwrap();
    st.table_save_path(&zip).unwrap();
    // the table, its scripts and the readmes it lists; notes.md is listed by nothing and stays behind
    let packed = Packed::read(&zip).unwrap();
    let names: Vec<&str> = packed.files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        names,
        [
            "game.toml",
            "helper.rhai",
            "scripts/extra.rhai",
            "game.md",
            "docs/helper.md"
        ]
    );
    assert_eq!(packed.files[3].1, TABLE_README.as_bytes());
    assert_eq!(packed.files[4].1, HELPER_README.as_bytes());
    assert!(logged(
        &st,
        "CaelBit",
        &format!(
            "Saved {}: the table, 2 extensions and 2 readmes in one file",
            zip.display()
        )
    ));
    // CaelBit goes on with the zip: the readmes come out of it now
    assert_eq!(st.readme(None).unwrap().blocks, readme::parse(TABLE_README));
    assert_eq!(
        st.readme(Some(0)).unwrap().blocks,
        readme::parse(HELPER_README)
    );

    // someone else opens the zip: the readmes are shown out of it, and nothing is unpacked
    let st = AppState::new();
    let opened = st.table_open_path(&zip).unwrap();
    assert_eq!(opened.readme.as_deref(), Some("game.md"));
    assert_eq!(st.ext_state()[0].readme.as_deref(), Some("docs/helper.md"));
    let out = st.readme(None).unwrap();
    assert_eq!(
        (out.title.as_str(), out.problem.clone(), out.blocks),
        ("Game", None, readme::parse(TABLE_README))
    );
    assert_eq!(
        st.readme(Some(0)).unwrap().blocks,
        readme::parse(HELPER_README)
    );
    assert_eq!(files_in(zip.parent().unwrap()), ["game-v3.zip"]);

    // Save writes the file again with its readmes in it
    st.table_set_info(
        "Game".into(),
        Some("Game.exe".into()),
        Some("saved".into()),
        Some(3),
    );
    st.table_save_path(&zip).unwrap();
    let saved = Packed::read(&zip).unwrap();
    assert_eq!(saved.files.len(), 5);
    assert_eq!(
        saved.files[saved.find("docs/helper.md").unwrap()].1,
        HELPER_README.as_bytes()
    );
    assert_eq!(
        (
            saved.table().unwrap().readme_file(),
            saved.table().unwrap().extensions[0].readme_file()
        ),
        (Some("game.md"), Some("docs/helper.md"))
    );

    // saved as a table file into an empty folder, the readmes are files next to the table again
    let empty = dir.path().join("unpacked");
    std::fs::create_dir_all(&empty).unwrap();
    st.table_save_path(&empty.join("game.toml")).unwrap();
    assert_eq!(
        files_in(&empty),
        [
            "docs/helper.md",
            "game.md",
            "game.toml",
            "helper.rhai",
            "scripts/extra.rhai"
        ]
    );
    assert_eq!(
        std::fs::read(empty.join("game.md")).unwrap(),
        TABLE_README.as_bytes()
    );
    std::fs::write(empty.join("docs").join("helper.md"), "Changed on disk.\n").unwrap();
    assert_eq!(
        st.readme(Some(0)).unwrap().blocks,
        readme::parse("Changed on disk.\n"),
        "read from the folder now"
    );
}

#[test]
fn saving_a_table_file_keeps_its_readme_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = readme_table(dir.path());
    let st = AppState::new();
    st.table_open_path(&path).unwrap();
    st.table_set_info(
        "Game".into(),
        Some("Game.exe".into()),
        Some("saved".into()),
        Some(4),
    );
    st.table_save_path(&path).unwrap();
    let saved = table::load(&path).unwrap();
    assert_eq!(
        (
            saved.version,
            saved.readme_file(),
            saved.extensions[0].readme_file(),
            saved.extensions[1].readme_file()
        ),
        (Some(4), Some("game.md"), Some("docs/helper.md"), None)
    );
    assert_eq!(st.readme(None).unwrap().problem, None);
}

#[test]
fn a_readme_listed_more_than_once_is_packed_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = readme_table(dir.path());
    // the table and both of its extensions name the same file, written three ways
    let both = [
        format!("{}\nreadme = \"docs/helper.md\"", TWO[0]),
        format!("{}\nreadme = \"docs\\\\helper.md\"", TWO[1]),
    ];
    let text = table_text(Some(3), &[&both[0], &both[1]]).replacen(
        "process = ",
        "readme = \"./docs/helper.md\"\nprocess = ",
        1,
    );
    std::fs::write(&path, text).unwrap();
    let st = AppState::new();
    st.table_open_path(&path).unwrap();
    let zip = dir.path().join("out").join("game-v3.zip");
    std::fs::create_dir_all(zip.parent().unwrap()).unwrap();
    st.table_save_path(&zip).unwrap();
    let packed = Packed::read(&zip).unwrap();
    let names: Vec<&str> = packed.files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        names,
        [
            "game.toml",
            "helper.rhai",
            "scripts/extra.rhai",
            "docs/helper.md"
        ]
    );
    assert!(logged(
        &st,
        "CaelBit",
        "the table, 2 extensions and 1 readme in one file"
    ));
    // the table inside lists the file by the one name it has in there
    let inside = packed.table().unwrap();
    assert_eq!(
        (
            inside.readme_file(),
            inside.extensions[0].readme_file(),
            inside.extensions[1].readme_file()
        ),
        (
            Some("docs/helper.md"),
            Some("docs/helper.md"),
            Some("docs/helper.md")
        )
    );
    for index in [None, Some(0), Some(1)] {
        assert_eq!(
            st.readme(index).unwrap().blocks,
            readme::parse(HELPER_README)
        );
    }
}

#[test]
fn packing_refuses_a_listed_readme_that_can_not_go_in() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    let path = readme_table(&folder);
    let zip = dir.path().join("game-v3.zip");
    let st = AppState::new();
    let refused = |text: String| {
        std::fs::write(&path, text).unwrap();
        st.table_open_path(&path).unwrap();
        let err = st.table_save_path(&zip).unwrap_err();
        assert!(err.contains("Nothing was saved"), "{err}");
        assert!(!zip.exists(), "no file was written");
        // CaelBit still works with the table file
        assert_eq!(
            st.table_get().path.as_deref(),
            Some(path.display().to_string().as_str())
        );
        err
    };
    // a readme that isn't there: the table's, or an extension's
    let err = refused(text_with_readmes("gone.md", "docs/helper.md"));
    assert!(err.contains("gone.md"), "{err}");
    let err = refused(text_with_readmes("game.md", "docs/gone.md"));
    assert!(err.contains("gone.md"), "{err}");
    // one outside the folder, and one that isn't Markdown
    std::fs::write(dir.path().join("outside.md"), "outside").unwrap();
    let err = refused(text_with_readmes("../outside.md", "docs/helper.md"));
    assert!(err.contains("has to be in the table's folder"), "{err}");
    let err = refused(text_with_readmes("game.md", "helper.rhai"));
    assert!(err.contains("not a Markdown file (.md)"), "{err}");
    // one that whoever gets the file couldn't be shown: too big, not text, or without a name
    std::fs::write(folder.join("game.md"), "a".repeat(readme::MAX_BYTES + 1)).unwrap();
    let err = refused(text_with_readmes("game.md", "docs/helper.md"));
    assert!(
        err.contains("\"game.md\"") && err.contains("too big"),
        "{err}"
    );
    std::fs::write(folder.join("game.md"), TABLE_README).unwrap();
    std::fs::write(folder.join("docs").join("helper.md"), [0xFF, 0xFE, 0x00]).unwrap();
    let err = refused(text_with_readmes("game.md", "docs/helper.md"));
    assert!(
        err.contains("\"docs/helper.md\"") && err.contains("isn't text"),
        "{err}"
    );
    std::fs::write(folder.join("docs").join("helper.md"), HELPER_README).unwrap();
    std::fs::write(folder.join(".md"), "no name").unwrap();
    let err = refused(text_with_readmes(".md", "docs/helper.md"));
    assert!(err.contains("not a Markdown file (.md)"), "{err}");
    // with the lines put right it packs
    std::fs::write(&path, text_with_readmes("game.md", "docs/helper.md")).unwrap();
    st.table_open_path(&path).unwrap();
    st.table_save_path(&zip).unwrap();
    assert!(zip.exists());
}

#[test]
fn saving_a_table_file_into_another_folder_takes_its_readmes_along() {
    // (A script stays where it is and is listed by its whole path from then on. A readme has to
    // be in the table's folder, so it is copied there: without it, both buttons would say that
    // the file isn't there.)
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    std::fs::create_dir_all(&b).unwrap();
    let st = AppState::new();
    st.table_open_path(&readme_table(&a)).unwrap();
    let before = files_in(&a);
    st.table_save_path(&b.join("copy.toml")).unwrap();
    // the table, and the readmes it lists at the paths it lists them by; nothing else of the folder
    assert_eq!(files_in(&b), ["copy.toml", "docs/helper.md", "game.md"]);
    assert_eq!(
        std::fs::read(b.join("game.md")).unwrap(),
        TABLE_README.as_bytes()
    );
    assert_eq!(
        std::fs::read(b.join("docs").join("helper.md")).unwrap(),
        HELPER_README.as_bytes()
    );
    assert_eq!(files_in(&a), before, "the folder it came from is as it was");
    assert!(logged(
        &st,
        "CaelBit",
        &format!(
            "Saved {}, and 2 readmes next to it",
            b.join("copy.toml").display()
        )
    ));
    // both show from the new place, and the table packs from there
    assert_eq!(st.readme(None).unwrap().blocks, readme::parse(TABLE_README));
    assert_eq!(
        st.readme(Some(0)).unwrap().blocks,
        readme::parse(HELPER_README)
    );
    let zip = dir.path().join("copy-v3.zip");
    st.table_save_path(&zip).unwrap();
    let packed = Packed::read(&zip).unwrap();
    assert!(packed.find("game.md").is_some() && packed.find("docs/helper.md").is_some());

    // a file that is already there under that name is left as it is: nothing is written over
    let c = dir.path().join("c");
    std::fs::create_dir_all(&c).unwrap();
    std::fs::write(c.join("game.md"), "mine").unwrap();
    let st = AppState::new();
    st.table_open_path(&a.join("game.toml")).unwrap();
    st.table_save_path(&c.join("game.toml")).unwrap();
    assert_eq!(std::fs::read_to_string(c.join("game.md")).unwrap(), "mine");
    assert_eq!(files_in(&c), ["docs/helper.md", "game.md", "game.toml"]);
    assert!(logged(
        &st,
        "CaelBit",
        &format!(
            "Saved {}, and 1 readme next to it",
            c.join("game.toml").display()
        )
    ));

    // saved under another name in the folder it is in, nothing is copied: the readmes are there
    let st = AppState::new();
    st.table_open_path(&a.join("game.toml")).unwrap();
    st.table_save_path(&a.join("other.toml")).unwrap();
    let mut with_other = before.clone();
    with_other.push("other.toml".into());
    with_other.sort();
    assert_eq!(files_in(&a), with_other);
    assert!(!logged(&st, "CaelBit", "next to it"));
    std::fs::remove_file(a.join("other.toml")).unwrap();

    // a readme that isn't where the table says: the table is saved all the same, and the Log
    // says which one could not come along
    std::fs::remove_file(a.join("docs").join("helper.md")).unwrap();
    // (saved where it is, there is nothing to take along, so nothing is said about it either)
    let st = AppState::new();
    st.table_open_path(&a.join("game.toml")).unwrap();
    st.table_save_path(&a.join("game.toml")).unwrap();
    assert!(!logged(&st, "CaelBit", "Couldn't copy") && !logged(&st, "CaelBit", "next to it"));
    let d = dir.path().join("d");
    std::fs::create_dir_all(&d).unwrap();
    let st = AppState::new();
    st.table_open_path(&a.join("game.toml")).unwrap();
    st.table_save_path(&d.join("game.toml")).unwrap();
    assert_eq!(files_in(&d), ["game.md", "game.toml"]);
    assert!(logged(&st, "CaelBit", "and 1 readme next to it"));
    assert!(
        logged(
            &st,
            "CaelBit",
            "Couldn't copy the readme \"docs/helper.md\""
        ),
        "{:?}",
        st.log_since(0)
            .iter()
            .map(|l| l.text.clone())
            .collect::<Vec<_>>()
    );
    // a table without readmes is saved elsewhere as before: one file
    let e = dir.path().join("e");
    std::fs::create_dir_all(&e).unwrap();
    let st = AppState::new();
    st.table_open_path(&folder_table(&dir.path().join("plain")))
        .unwrap();
    st.table_save_path(&e.join("game.toml")).unwrap();
    assert_eq!(files_in(&e), ["game.toml"]);
}

#[test]
fn removing_an_extension_from_a_one_file_table_takes_its_readme_out_too() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("out").join("game-v3.zip");
    std::fs::create_dir_all(zip.parent().unwrap()).unwrap();
    let st = AppState::new();
    st.table_open_path(&readme_table(&dir.path().join("t")))
        .unwrap();
    st.table_save_path(&zip).unwrap();
    let names = |zip: &Path| {
        Packed::read(zip)
            .unwrap()
            .files
            .iter()
            .map(|(p, _)| p.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(&zip),
        [
            "game.toml",
            "helper.rhai",
            "scripts/extra.rhai",
            "game.md",
            "docs/helper.md"
        ]
    );
    // the extension goes, and at the next Save its script and its readme leave the file with it
    st.ext_remove(0).unwrap();
    assert_eq!(
        names(&zip),
        [
            "game.toml",
            "helper.rhai",
            "scripts/extra.rhai",
            "game.md",
            "docs/helper.md"
        ],
        "nothing changes in the file before Save"
    );
    st.table_save_path(&zip).unwrap();
    assert_eq!(names(&zip), ["game.toml", "scripts/extra.rhai", "game.md"]);
    assert_eq!(
        st.readme(None).unwrap().problem,
        None,
        "the table's own readme is still there"
    );

    // a readme that another line of the table still names stays in the file
    let t2 = dir.path().join("t2");
    let path = readme_table(&t2);
    std::fs::write(
        &path,
        text_with_readmes("docs\\helper.md", "docs/helper.md"),
    )
    .unwrap();
    let zip2 = dir.path().join("out").join("shared-v3.zip");
    let st = AppState::new();
    st.table_open_path(&path).unwrap();
    st.table_save_path(&zip2).unwrap();
    st.ext_remove(0).unwrap();
    st.table_save_path(&zip2).unwrap();
    assert_eq!(
        names(&zip2),
        ["game.toml", "scripts/extra.rhai", "docs/helper.md"]
    );
    assert_eq!(
        st.readme(None).unwrap().blocks,
        readme::parse(HELPER_README)
    );
}

#[test]
fn a_one_file_table_whose_readme_is_not_inside_still_opens() {
    // (a readme is for reading: a table works without it, so its absence stops nothing)
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("game-v3.zip");
    let files = vec![
        (
            "game.toml".to_string(),
            text_with_readmes("game.md", "docs/helper.md").into_bytes(),
        ),
        ("helper.rhai".to_string(), HELPER.into()),
        ("scripts/extra.rhai".to_string(), EXTRA.into()),
        ("docs/helper.md".to_string(), HELPER_README.into()),
    ];
    Packed {
        top: String::new(),
        table_file: "game.toml".into(),
        files,
    }
    .write(&zip)
    .unwrap();
    let st = AppState::new();
    let opened = st.table_open_path(&zip).unwrap();
    assert_eq!(opened.readme.as_deref(), Some("game.md"));
    let why = problem(&st, None);
    assert!(
        why.contains("\"game.md\"") && why.contains("isn't in the table's file"),
        "{why}"
    );
    assert_eq!(
        st.readme(Some(0)).unwrap().blocks,
        readme::parse(HELPER_README)
    );
    // a file of that name next to the zip is not what the table means
    std::fs::write(dir.path().join("game.md"), "next to the zip").unwrap();
    assert!(problem(&st, None).contains("isn't in the table's file"));
    // Save still works, and leaves the file without it
    st.table_save_path(&zip).unwrap();
    assert_eq!(Packed::read(&zip).unwrap().find("game.md"), None);
}

#[test]
fn a_one_file_table_that_already_holds_notes_keeps_them() {
    // a zip made by CaelBit 0.11.0 has notes.md in it: CaelBit writes the table and leaves the rest
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("game-v3.zip");
    let files = vec![
        (
            "game.toml".to_string(),
            table_text(Some(3), &TWO).into_bytes(),
        ),
        ("helper.rhai".to_string(), HELPER.into()),
        ("scripts/extra.rhai".to_string(), EXTRA.into()),
        ("notes.md".to_string(), NOTES.into()),
    ];
    Packed {
        top: String::new(),
        table_file: "game.toml".into(),
        files,
    }
    .write(&zip)
    .unwrap();
    let st = AppState::new();
    st.table_open_path(&zip).unwrap();
    st.table_set_info(
        "Game".into(),
        Some("Game.exe".into()),
        Some("saved".into()),
        Some(3),
    );
    st.table_save_path(&zip).unwrap();
    let saved = Packed::read(&zip).unwrap();
    assert_eq!(
        saved.files[saved.find("notes.md").unwrap()].1,
        NOTES.as_bytes()
    );
    // ...and unpacking writes them out with the rest
    let empty = dir.path().join("unpacked");
    std::fs::create_dir_all(&empty).unwrap();
    st.table_save_path(&empty.join("game.toml")).unwrap();
    assert_eq!(
        files_in(&empty),
        ["game.toml", "helper.rhai", "notes.md", "scripts/extra.rhai"]
    );
}

#[test]
fn the_question_about_a_tables_extensions_says_which_of_them_has_a_readme() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    let asked = st
        .table_open_path(&readme_table(dir.path()))
        .unwrap()
        .extensions_on_open
        .unwrap();
    assert!(asked.ask);
    assert!(asked.table_readme, "the table has one");
    assert_eq!(
        asked
            .extensions
            .iter()
            .map(|e| e.readme)
            .collect::<Vec<_>>(),
        [true, false]
    );
    // a readme can be read before anything is turned on
    assert_eq!(on(&st), [false, false]);
    assert_eq!(
        st.readme(Some(0)).unwrap().blocks,
        readme::parse(HELPER_README)
    );
    assert_eq!(on(&st), [false, false]);
    // a table without readmes
    let st = AppState::new();
    let asked = st
        .table_open_path(&folder_table(&dir.path().join("plain")))
        .unwrap()
        .extensions_on_open
        .unwrap();
    assert!(!asked.table_readme && asked.extensions.iter().all(|e| !e.readme));
}

#[test]
fn an_extensions_readme_stays_with_it_when_another_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = readme_table(dir.path());
    // the second extension has the readme this time
    let second = format!("{}\nreadme = \"docs/helper.md\"", TWO[1]);
    std::fs::write(&path, table_text(Some(3), &[TWO[0], &second])).unwrap();
    let st = AppState::new();
    st.table_open_path(&path).unwrap();
    assert!(st.readme(Some(0)).is_err());
    assert_eq!(st.readme(Some(1)).unwrap().title, "extra");
    st.ext_remove(0).unwrap();
    assert_eq!(st.ext_state()[0].readme.as_deref(), Some("docs/helper.md"));
    assert_eq!(
        st.readme(Some(0)).unwrap().blocks,
        readme::parse(HELPER_README)
    );
    // saved, the line is still its
    st.table_save_path(&path).unwrap();
    assert_eq!(
        table::load(&path).unwrap().extensions[0].readme_file(),
        Some("docs/helper.md")
    );
}
