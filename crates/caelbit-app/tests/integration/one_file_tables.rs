//! One-file tables: a table, its extensions and its readmes in one ordinary zip file, which CaelBit
//! reads where it is. (What packing does with readmes is in `readmes.rs`. The folder table these
//! tests pack has a `notes.md` next to it that the table doesn't list: it stays behind.) A folder of text files stays the way a table is written; Save as packs one
//! into a zip and unpacks a zip into a folder.

use crate::common::*;
use caelbit_app::api::SaveKind;
use caelbit_app::state::ExtOnOpen;
use caelbit_app::AppState;
use caelbit_core::pack::Packed;
use caelbit_core::table;
use std::path::{Path, PathBuf};

/// The folder table of `common`, packed by CaelBit into `to`. Returns the CaelBit that did it.
fn packed_from_folder(folder: &Path, to: &Path) -> AppState {
    let st = AppState::new();
    st.table_open_path(&folder_table(folder)).unwrap();
    st.table_save_path(to).unwrap();
    st
}

/// A folder that holds the one-file table `game-v3.zip` and nothing else. Returns the zip's path.
/// The zip also holds a text file its table doesn't list, `notes.md`, as one made by hand or by
/// CaelBit 0.11.0 can: what CaelBit didn't put into a file, it keeps there.
fn only_the_zip(dir: &Path) -> PathBuf {
    let src = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let zip = dir.join("game-v3.zip");
    packed_from_folder(src.path(), &zip);
    let mut packed = Packed::read(&zip).unwrap();
    packed.set("notes.md", NOTES.into()).unwrap();
    packed.write(&zip).unwrap();
    assert_eq!(files_in(dir), ["game-v3.zip"]);
    zip
}

#[test]
fn a_one_file_table_opens_and_its_extension_works_with_nothing_written() {
    let dir = tempfile::tempdir().unwrap();
    let zip = only_the_zip(dir.path());
    let before = std::fs::read(&zip).unwrap();

    let st = AppState::new();
    st.settings_set_extensions_on_open(ExtOnOpen::On);
    attach_game(&st);
    let opened = st.table_open_path(&zip).unwrap();
    assert_eq!(
        (opened.name.as_str(), opened.version, opened.entries.len()),
        ("Game", Some(3), 1)
    );
    assert_eq!(
        opened.path.as_deref(),
        Some(zip.display().to_string().as_str()),
        "the table's file is the zip"
    );
    assert!(!opened.dirty);
    assert!(logged(
        &st,
        "CaelBit",
        &format!("Opened {}, version 3 (1 entries)", zip.display())
    ));
    // both extensions came out of the zip and are on; the first one found the game
    assert_eq!(on(&st), [true, true]);
    assert!(logged(&st, "Helper", "found the game"));
    st.ext_invoke(0, 0, None).unwrap();
    assert!(logged(&st, "Helper", "healed"));
    // the entry that starts from the name the extension gave shows its value
    assert_eq!(gold(&st).as_deref(), Ok("500"));
    // nothing was written anywhere: the folder holds the zip, and the zip is as it was
    assert_eq!(files_in(dir.path()), ["game-v3.zip"]);
    assert_eq!(std::fs::read(&zip).unwrap(), before);
}

#[test]
fn a_one_file_table_is_known_by_how_the_file_starts_not_by_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let zip = only_the_zip(dir.path());
    // the same file under a name that doesn't end in .zip (a download that was renamed, say)
    let renamed = dir.path().join("game-v3.table");
    std::fs::copy(&zip, &renamed).unwrap();
    let st = AppState::new();
    let opened = st.table_open_path(&renamed).unwrap();
    assert_eq!((opened.name.as_str(), opened.version), ("Game", Some(3)));
    assert_eq!(st.table_save_form(), SaveKind::OneFile);
    assert_eq!(
        st.ext_state()[0].path,
        format!("helper.rhai in {}", renamed.display())
    );
    st.ext_enable(0, true).unwrap();
    // Save writes it back as what it is, a one-file table, whatever its name ends in
    st.table_set_info(
        "Game".into(),
        Some("Game.exe".into()),
        Some("saved".into()),
        Some(3),
    );
    st.table_save_path(&renamed).unwrap();
    let saved = Packed::read(&renamed).unwrap();
    assert_eq!(
        (saved.files.len(), saved.table().unwrap().notes.as_deref()),
        (4, Some("saved"))
    );
    assert_eq!(
        files_in(dir.path()),
        ["game-v3.table", "game-v3.zip"],
        "nothing was unpacked next to it"
    );
    assert_eq!(st.table_save_form(), SaveKind::OneFile);

    // ...and a table file whose name ends in .zip is still a table file, also after Save
    let misnamed = dir.path().join("plain.zip");
    std::fs::write(&misnamed, table_text(None, &[])).unwrap();
    let opened = st.table_open_path(&misnamed).unwrap();
    assert_eq!((opened.name.as_str(), opened.entries.len()), ("Game", 1));
    assert_eq!(st.table_save_form(), SaveKind::Table);
    st.table_save_path(&misnamed).unwrap();
    assert!(
        std::fs::read_to_string(&misnamed)
            .unwrap()
            .starts_with("format = 1\n"),
        "still text"
    );
    assert_eq!(st.table_save_form(), SaveKind::Table);
}

/// Save writes the table. The scripts and the text in a one-file table are not CaelBit's to
/// change, so what something else changed in the file since it was opened stays changed, the
/// way the scripts next to a table file are left alone when that table is saved.
#[test]
fn save_keeps_what_changed_in_the_file_since_it_was_opened() {
    let dir = tempfile::tempdir().unwrap();
    let zip = only_the_zip(dir.path());
    let st = AppState::new();
    st.table_open_path(&zip).unwrap();
    st.ext_enable(0, true).unwrap();

    // while it is open, the file is made again elsewhere (a pack script, say): both scripts and
    // the notes are other text now, and a text file was added
    let mut newer = Packed::read(&zip).unwrap();
    newer
        .set(
            "helper.rhai",
            HELPER.replace("healed", "healed better").into_bytes(),
        )
        .unwrap();
    newer
        .set(
            "scripts/extra.rhai",
            EXTRA.replace("\"extra\"", "\"more\"").into_bytes(),
        )
        .unwrap();
    newer
        .set("notes.md", b"# Notes\n\nNewer notes.\n".to_vec())
        .unwrap();
    newer.set("read me.txt", b"new".to_vec()).unwrap();
    newer.write(&zip).unwrap();

    // Reload on one of the two, a change to the table, and Save
    st.ext_reload(0).unwrap();
    st.table_set_info(
        "Game".into(),
        Some("Game.exe".into()),
        Some("from CaelBit".into()),
        Some(3),
    );
    st.table_save_path(&zip).unwrap();
    let saved = Packed::read(&zip).unwrap();
    assert_eq!(
        saved.table().unwrap().notes.as_deref(),
        Some("from CaelBit"),
        "the table is the one that was saved"
    );
    assert!(saved
        .script("helper.rhai")
        .unwrap()
        .contains("healed better"));
    assert!(
        saved
            .script("scripts/extra.rhai")
            .unwrap()
            .contains("\"more\""),
        "the script that wasn't reloaded is not put back to what it was"
    );
    assert_eq!(
        saved.files[saved.find("notes.md").unwrap()].1,
        b"# Notes\n\nNewer notes.\n"
    );
    assert!(saved.find("read me.txt").is_some());
    // what CaelBit itself changed still counts: an extension removed is out, one added is in
    let picked = dir.path().join("more.rhai");
    std::fs::write(&picked, "log(\"more\");\n").unwrap();
    st.ext_remove(1).unwrap();
    st.ext_add_path(&picked).unwrap();
    st.table_save_path(&zip).unwrap();
    let saved = Packed::read(&zip).unwrap();
    assert!(saved.find("scripts/extra.rhai").is_none() && saved.find("more.rhai").is_some());
    assert!(saved.find("read me.txt").is_some());

    // The file was replaced by something that isn't this table at all (another table, without
    // this one's scripts): Save writes this table whole, from what was read when it was opened.
    let other = Packed {
        top: String::new(),
        table_file: "other.toml".into(),
        files: vec![(
            "other.toml".into(),
            table_text(None, &[]).replace("Game", "Other").into_bytes(),
        )],
    };
    other.write(&zip).unwrap();
    st.table_save_path(&zip).unwrap();
    let saved = Packed::read(&zip).unwrap();
    assert_eq!(saved.table().unwrap().name, "Game");
    assert!(
        saved.find("helper.rhai").is_some()
            && saved.find("more.rhai").is_some()
            && saved.find("other.toml").is_none()
    );
}

#[test]
fn nothing_is_saved_that_caelbit_would_refuse_to_open() {
    let dir = tempfile::tempdir().unwrap();
    // a one-file table that lists one script twice (by hand, or once with other capitals)
    let zip = dir.path().join("twice.zip");
    let made = Packed {
        top: String::new(),
        table_file: "game.toml".into(),
        files: vec![
            (
                "game.toml".into(),
                table_text(
                    None,
                    &[
                        "file = \"helper.rhai\"",
                        "file = \"Helper.rhai\"\nname = \"Again\"",
                    ],
                )
                .into_bytes(),
            ),
            ("helper.rhai".into(), HELPER.into()),
        ],
    };
    made.write(&zip).unwrap();
    let st = AppState::new();
    st.table_open_path(&zip).unwrap();
    assert_eq!(st.ext_state().len(), 2);
    // one of the two lines is removed: the script the other line still lists stays inside
    st.ext_remove(1).unwrap();
    st.table_save_path(&zip).unwrap();
    let opened = st
        .table_open_path(&zip)
        .expect("what CaelBit saved, CaelBit opens");
    assert_eq!(opened.entries.len(), 1);
    assert_eq!(st.ext_state().len(), 1);
    st.ext_enable(0, true).unwrap();
    // removing the last line that lists it takes the script out
    st.ext_remove(0).unwrap();
    st.table_save_path(&zip).unwrap();
    assert_eq!(Packed::read(&zip).unwrap().files.len(), 1);

    // only a script can be added to a one-file table: a second table file would spoil it
    for name in ["second.toml", "readme.txt", "script.lua"] {
        let odd = dir.path().join(name);
        std::fs::write(&odd, "x").unwrap();
        let err = st.ext_add_path(&odd).unwrap_err();
        assert!(err.contains(name) && err.contains(".rhai"), "{name}: {err}");
    }
    assert!(st.ext_state().is_empty());

    // a folder table that lists a table file as a script can't be packed: nothing is written
    let folder = dir.path().join("t");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("spare.toml"), table_text(None, &[])).unwrap();
    std::fs::write(
        folder.join("game.toml"),
        table_text(None, &["file = \"spare.toml\""]),
    )
    .unwrap();
    st.table_open_path(&folder.join("game.toml")).unwrap();
    let out = dir.path().join("out.zip");
    let err = st.table_save_path(&out).unwrap_err();
    assert!(
        err.contains("more than one table file") && err.contains("Nothing was saved"),
        "{err}"
    );
    assert!(!out.exists());
    assert_eq!(
        st.table_save_form(),
        SaveKind::Table,
        "still the folder table"
    );
    assert_eq!(
        files_in(dir.path())
            .iter()
            .filter(|f| f.contains("out"))
            .count(),
        0
    );
}

#[test]
fn unpacking_that_fails_halfway_takes_away_what_it_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let zip = only_the_zip(&dir.path().join("z"));
    let st = AppState::new();
    st.table_open_path(&zip).unwrap();
    // where the folder "scripts" should go there is a file of that name, so the second script
    // can't be written (and nothing that would be written is there yet)
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("scripts"), "a file, not a folder").unwrap();
    let err = st.table_save_path(&out.join("game.toml")).unwrap_err();
    assert!(
        err.contains("scripts") && err.contains("taken away again"),
        "{err}"
    );
    assert_eq!(
        files_in(&out),
        ["scripts"],
        "the files written before it failed are gone again"
    );
    // CaelBit still works with the zip, and unpacking into a good folder works
    assert_eq!(st.table_save_form(), SaveKind::OneFile);
    let good = dir.path().join("good");
    std::fs::create_dir_all(&good).unwrap();
    st.table_save_path(&good.join("game.toml")).unwrap();
    assert_eq!(
        files_in(&good),
        ["game.toml", "helper.rhai", "notes.md", "scripts/extra.rhai"]
    );
    assert_eq!(
        std::fs::read(good.join("notes.md")).unwrap(),
        NOTES.as_bytes()
    );
}

#[test]
fn a_zip_that_is_not_a_table_is_refused_and_the_open_table_stays() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    st.table_open_path(&folder_table(&dir.path().join("t")))
        .unwrap();
    let was = st.table_get();

    // a zip of something else
    let photos = dir.path().join("photos.zip");
    let other = Packed {
        top: String::new(),
        table_file: String::new(),
        files: vec![("IMG_001.jpg".into(), vec![1, 2, 3])],
    };
    std::fs::write(&photos, other.to_bytes().unwrap()).unwrap();
    let err = st.table_open_path(&photos).unwrap_err();
    assert!(
        err.contains("photos.zip can't be opened as a table")
            && err.contains("\"IMG_001.jpg\" in it is not a table, a script or a text file"),
        "{err}"
    );

    // a table with something else next to it, as a zip of a whole working folder would be
    let whole = dir.path().join("whole.zip");
    let mut files = vec![
        ("game.toml".to_string(), table_text(None, &[]).into_bytes()),
        ("game.rhai.in".to_string(), b"x".to_vec()),
    ];
    std::fs::write(
        &whole,
        Packed {
            top: String::new(),
            table_file: "game.toml".into(),
            files: files.clone(),
        }
        .to_bytes()
        .unwrap(),
    )
    .unwrap();
    let err = st.table_open_path(&whole).unwrap_err();
    assert!(
        err.contains("\"game.rhai.in\" in it is not a table, a script or a text file"),
        "{err}"
    );

    // a table that lists a script the zip doesn't have: not opened partly, but not at all
    files[1] = ("notes.md".to_string(), b"x".to_vec());
    files[0].1 = table_text(None, &["file = \"gone.rhai\""]).into_bytes();
    std::fs::write(
        &whole,
        Packed {
            top: String::new(),
            table_file: "game.toml".into(),
            files,
        }
        .to_bytes()
        .unwrap(),
    )
    .unwrap();
    let err = st.table_open_path(&whole).unwrap_err();
    assert!(
        err.contains("lists the script \"gone.rhai\", but that file isn't in it"),
        "{err}"
    );

    // a damaged zip
    let bytes = std::fs::read(&whole).unwrap();
    std::fs::write(&whole, &bytes[..bytes.len() / 2]).unwrap();
    let err = st.table_open_path(&whole).unwrap_err();
    assert!(err.contains("isn't a zip file, or it is damaged"), "{err}");

    // every time, the table that was open is still the one that is open
    let now = st.table_get();
    assert_eq!(
        (now.name, now.path, now.entries.len()),
        (was.name, was.path, was.entries.len())
    );
    assert_eq!(st.ext_state().len(), 2);
}

#[test]
fn the_table_offered_for_a_game_can_be_a_one_file_table() {
    let dir = tempfile::tempdir().unwrap();
    let zip = only_the_zip(dir.path());
    let st = AppState::new();
    st.load_settings(dir.path().join("cfg").join("settings.json"));
    attach_game(&st);
    st.table_open_path(&zip).unwrap(); // remembered as the game's table, by its file
    st.table_new();
    let offer = st
        .table_suggestion()
        .expect("the zip is the table for this game");
    assert_eq!(
        (offer.name.as_str(), offer.path.as_str()),
        ("Game", zip.display().to_string().as_str())
    );
    let opened = st.table_open_latest().unwrap();
    assert_eq!(opened.name, "Game");
    assert!(
        opened.extensions_on_open.is_some(),
        "the same question as for any table that comes with extensions"
    );
    // the open one-file table is not offered again
    assert!(st.table_suggestion().is_none());
}

#[test]
fn an_extension_is_shown_by_its_name_and_where_it_comes_from() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    let table_path = folder_table(&folder);
    let st = AppState::new();
    st.table_open_path(&table_path).unwrap();
    let ext = st.ext_state();
    // the first line has a name, a line about it and "needed"; the second is a plain line
    assert_eq!(
        (ext[0].name.as_str(), ext[0].about.as_deref(), ext[0].needed),
        ("Helper", Some("Finds the game's values."), true)
    );
    assert_eq!(
        (ext[1].name.as_str(), ext[1].about.as_deref(), ext[1].needed),
        ("extra", None, false)
    );
    assert_eq!(
        (ext[0].file.as_str(), ext[1].file.as_str()),
        ("helper.rhai", "scripts/extra.rhai")
    );
    // in a folder table an extension's place is its file
    assert!(!ext[0].inside && !ext[1].inside);
    assert_eq!(PathBuf::from(&ext[0].path), folder.join("helper.rhai"));
    assert_eq!(
        PathBuf::from(&ext[1].path),
        folder.join("scripts").join("extra.rhai")
    );
    // the Log has the extension under its name
    st.ext_enable(0, true).unwrap();
    assert!(logged(&st, "Helper", "Turned on"));

    // in a one-file table it is the script's name inside, and the file
    let zip = dir.path().join("game-v3.zip");
    st.table_save_path(&zip).unwrap();
    let ext = st.ext_state();
    assert_eq!(ext[0].path, format!("helper.rhai in {}", zip.display()));
    assert_eq!(
        ext[1].path,
        format!("scripts/extra.rhai in {}", zip.display())
    );
    assert_eq!(
        (ext[0].name.as_str(), ext[0].needed, ext[0].enabled),
        ("Helper", true, true),
        "saving turned nothing off"
    );
    // the window is told that the script is inside the table's file: removing it there takes
    // the only copy out at the next Save, where a script file on disk would stay
    assert!(ext[0].inside && ext[1].inside);
    assert_eq!(serde_json::to_value(&ext[0]).unwrap()["inside"], true);
    let json = serde_json::to_value(&ext[0]).unwrap();
    assert_eq!(
        (json["about"].as_str(), json["needed"].as_bool()),
        (Some("Finds the game's values."), Some(true))
    );
}

#[test]
fn packing_and_unpacking_gives_back_the_same_files() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("written");
    let zip = dir.path().join("handed out").join("game-v3.zip");
    std::fs::create_dir_all(zip.parent().unwrap()).unwrap();
    let st = packed_from_folder(&folder, &zip);
    // CaelBit goes on working with the file just saved
    assert_eq!(
        st.table_get().path.as_deref(),
        Some(zip.display().to_string().as_str())
    );
    assert!(!st.status().table_dirty);
    assert!(logged(&st, "CaelBit", &format!("Saved {}", zip.display())));
    // packing wrote the zip and touched nothing in the folder
    assert_eq!(files_in(zip.parent().unwrap()), ["game-v3.zip"]);
    assert_eq!(
        files_in(&folder),
        [
            "game.toml",
            "helper.rhai",
            "notes.md",
            "other.txt",
            "scripts/extra.rhai",
            "trainer.exe"
        ]
    );

    // someone else opens the zip and saves it as a table file into an empty folder
    let st = AppState::new();
    st.table_open_path(&zip).unwrap();
    let empty = dir.path().join("unpacked");
    std::fs::create_dir_all(&empty).unwrap();
    let out = empty.join("game.toml");
    st.table_save_path(&out).unwrap();
    assert_eq!(
        files_in(&empty),
        ["game.toml", "helper.rhai", "scripts/extra.rhai"]
    );
    // the scripts byte for byte
    assert_eq!(
        std::fs::read(empty.join("helper.rhai")).unwrap(),
        HELPER.as_bytes()
    );
    assert_eq!(
        std::fs::read(empty.join("scripts").join("extra.rhai")).unwrap(),
        EXTRA.as_bytes()
    );
    // the table equal to the one that was packed
    assert_eq!(
        table::load(&out).unwrap(),
        table::load(&folder.join("game.toml")).unwrap()
    );
    // and CaelBit now works with the unpacked table: its scripts are the files on disk
    assert_eq!(
        st.table_get().path.as_deref(),
        Some(out.display().to_string().as_str())
    );
    assert_eq!(
        PathBuf::from(&st.ext_state()[1].path),
        empty.join("scripts").join("extra.rhai")
    );
    st.ext_enable(1, true).unwrap();
    // the zip was only read
    assert_eq!(files_in(zip.parent().unwrap()), ["game-v3.zip"]);
}

#[test]
fn packing_takes_the_table_and_its_scripts_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("game-v3.zip");
    packed_from_folder(&dir.path().join("t"), &zip);
    let packed = Packed::read(&zip).unwrap();
    assert_eq!(packed.top, "", "the table is at the top of the zip");
    assert_eq!(packed.table_file, "game.toml");
    let names: Vec<&str> = packed.files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        names,
        ["game.toml", "helper.rhai", "scripts/extra.rhai"],
        "notes.md, other.txt and trainer.exe stay behind: the table lists none of them"
    );
    // the Log says what went in
    let st = packed_from_folder(&dir.path().join("t2"), &dir.path().join("again.zip"));
    assert!(logged(
        &st,
        "CaelBit",
        ": the table and 2 extensions in one file"
    ));
    // the table inside is an ordinary table file: nothing in it says that it is packed
    let inside = std::str::from_utf8(&packed.files[0].1).unwrap();
    assert_eq!(
        table::from_toml(inside).unwrap(),
        table::load(&dir.path().join("t").join("game.toml")).unwrap()
    );
    assert!(
        !inside.to_lowercase().contains("zip") && !inside.contains("packed"),
        "{inside}"
    );

    // a table without extensions packs too
    let bare = dir.path().join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::write(bare.join("bare.toml"), table_text(None, &[])).unwrap();
    let st = AppState::new();
    st.table_open_path(&bare.join("bare.toml")).unwrap();
    st.table_save_path(&dir.path().join("bare.ZIP")).unwrap();
    let packed = Packed::read(&dir.path().join("bare.ZIP")).unwrap();
    assert_eq!(packed.files.len(), 1);
    assert_eq!(packed.table_file, "bare.toml");

    // a table that was never saved goes in under its name
    let st = AppState::new();
    st.table_set_info("My: game?".into(), None, None, None);
    st.table_save_path(&dir.path().join("new.zip")).unwrap();
    assert_eq!(
        Packed::read(&dir.path().join("new.zip"))
            .unwrap()
            .table_file,
        "My_ game_.toml"
    );
}

#[test]
fn a_script_from_outside_the_folder_goes_in_under_its_file_name() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("far.rhai"), "log(\"far\");\n").unwrap();
    let st = AppState::new();
    st.table_open_path(&folder_table(&folder)).unwrap();
    st.ext_add_path(&elsewhere.join("far.rhai")).unwrap();
    let zip = dir.path().join("game-v3.zip");
    st.table_save_path(&zip).unwrap();

    let packed = Packed::read(&zip).unwrap();
    assert!(packed.find("far.rhai").is_some());
    let listed: Vec<String> = packed
        .table()
        .unwrap()
        .extensions
        .into_iter()
        .map(|e| e.file)
        .collect();
    assert_eq!(
        listed,
        ["helper.rhai", "scripts/extra.rhai", "far.rhai"],
        "the table inside lists it where it is now"
    );
    assert_eq!(
        st.ext_state()[2].path,
        format!("far.rhai in {}", zip.display())
    );
    // the folder table on disk still lists it where it was
    let on_disk = table::load(&folder.join("game.toml")).unwrap();
    assert_eq!(on_disk.extensions.len(), 2, "nothing was saved there");

    // two scripts that would get the same name inside can't be packed
    let st = AppState::new();
    st.table_open_path(&folder.join("game.toml")).unwrap();
    std::fs::write(elsewhere.join("helper.rhai"), "log(\"another helper\");\n").unwrap();
    st.ext_add_path(&elsewhere.join("helper.rhai")).unwrap();
    let twice = dir.path().join("twice.zip");
    let err = st.table_save_path(&twice).unwrap_err();
    assert!(
        err.contains("\"helper.rhai\"") && err.contains("the same name"),
        "{err}"
    );
    assert!(!twice.exists());
    assert_eq!(
        st.table_get().path.as_deref(),
        Some(folder.join("game.toml").display().to_string().as_str()),
        "still the folder table"
    );
}

#[test]
fn a_missing_script_stops_packing_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    let st = AppState::new();
    st.table_open_path(&folder_table(&folder)).unwrap();
    std::fs::remove_file(folder.join("scripts").join("extra.rhai")).unwrap();
    let zip = dir.path().join("game-v3.zip");
    let err = st.table_save_path(&zip).unwrap_err();
    assert!(
        err.contains("extra.rhai") && err.contains("Nothing was saved"),
        "{err}"
    );
    assert!(!zip.exists());
    assert_eq!(
        files_in(dir.path())
            .iter()
            .filter(|f| f.contains("zip"))
            .count(),
        0,
        "no temporary file either"
    );
    // the table is as it was: still the folder table, with its two extensions
    let t = st.table_get();
    assert_eq!(
        t.path.as_deref(),
        Some(folder.join("game.toml").display().to_string().as_str())
    );
    assert_eq!(
        st.ext_state()
            .iter()
            .map(|e| e.file.clone())
            .collect::<Vec<_>>(),
        ["helper.rhai", "scripts/extra.rhai"]
    );
    assert_eq!(
        PathBuf::from(&st.ext_state()[0].path),
        folder.join("helper.rhai")
    );
    // a file that is not a script can't go in
    let odd = folder.join("old.lua");
    std::fs::write(&odd, "print(1)").unwrap();
    std::fs::write(folder.join("scripts").join("extra.rhai"), EXTRA).unwrap();
    st.ext_add_path(&odd).unwrap();
    let err = st.table_save_path(&zip).unwrap_err();
    assert!(
        err.contains("\"old.lua\"") && err.contains(".toml, .rhai, .md and .txt"),
        "{err}"
    );
    assert!(!zip.exists());
}

#[test]
fn unpacking_writes_over_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let zip = only_the_zip(&dir.path().join("z"));
    let st = AppState::new();
    st.table_open_path(&zip).unwrap();

    // a folder where one of the scripts is already there
    let taken = dir.path().join("taken");
    std::fs::create_dir_all(taken.join("scripts")).unwrap();
    std::fs::write(taken.join("scripts").join("extra.rhai"), "mine").unwrap();
    std::fs::write(taken.join("helper.rhai"), "mine too").unwrap();
    let err = st.table_save_path(&taken.join("game.toml")).unwrap_err();
    assert!(
        err.contains("Nothing was written")
            && err.contains("helper.rhai")
            && err.contains("extra.rhai"),
        "{err}"
    );
    assert!(err.contains("never writes over a file"), "{err}");
    assert_eq!(
        files_in(&taken),
        ["helper.rhai", "scripts/extra.rhai"],
        "the table was not written either"
    );
    assert_eq!(
        std::fs::read_to_string(taken.join("helper.rhai")).unwrap(),
        "mine too"
    );
    // the table file itself being there counts as well
    let taken2 = dir.path().join("taken2");
    std::fs::create_dir_all(&taken2).unwrap();
    std::fs::write(taken2.join("game.toml"), "old").unwrap();
    let err = st.table_save_path(&taken2.join("game.toml")).unwrap_err();
    assert!(
        err.contains("Nothing was written") && err.contains("game.toml"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(taken2.join("game.toml")).unwrap(),
        "old"
    );
    // CaelBit still works with the zip
    assert_eq!(
        st.table_get().path.as_deref(),
        Some(zip.display().to_string().as_str())
    );
    assert!(st.ext_state()[0].path.contains(" in "));
    // the same folder under another table name still has the script in the way
    assert!(st.table_save_path(&taken.join("other-name.toml")).is_err());
}

#[test]
fn save_writes_the_whole_file_again_and_keeps_what_caelbit_did_not_change() {
    let dir = tempfile::tempdir().unwrap();
    // a zip made elsewhere: everything in one folder, with a text file the table doesn't list
    let zip = dir.path().join("wrath-v1.zip");
    let made = Packed {
        top: "wrath/".into(),
        table_file: "game.toml".into(),
        files: vec![
            ("read me first.txt".into(), b"Hello.\r\n".to_vec()),
            ("game.toml".into(), table_text(Some(1), &TWO).into_bytes()),
            ("scripts/extra.rhai".into(), EXTRA.into()),
            ("helper.rhai".into(), HELPER.into()),
            ("notes.md".into(), NOTES.into()),
            (
                "spare.rhai".into(),
                b"// a script the table doesn't list\n".to_vec(),
            ),
        ],
    };
    made.write(&zip).unwrap();

    let st = AppState::new();
    st.table_open_path(&zip).unwrap();
    st.table_set_info(
        "Game".into(),
        Some("Game.exe".into()),
        Some("changed".into()),
        Some(2),
    );
    st.table_save_path(&zip).unwrap();
    assert!(!st.status().table_dirty);
    assert_eq!(
        files_in(dir.path()),
        ["wrath-v1.zip"],
        "the file is replaced through a temporary file that is gone again"
    );

    let saved = Packed::read(&zip).unwrap();
    assert_eq!(saved.top, "wrath/", "still in its folder");
    let names: Vec<&str> = saved.files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        names,
        [
            "read me first.txt",
            "game.toml",
            "scripts/extra.rhai",
            "helper.rhai",
            "notes.md",
            "spare.rhai"
        ]
    );
    for (i, (name, bytes)) in saved.files.iter().enumerate() {
        if name != "game.toml" {
            assert_eq!(*bytes, made.files[i].1, "{name} is as it was");
        }
    }
    let t = saved.table().unwrap();
    assert_eq!((t.version, t.notes.as_deref()), (Some(2), Some("changed")));
    // the file keeps its name, whatever version the table has now
    assert_eq!(
        st.table_get().path.as_deref(),
        Some(zip.display().to_string().as_str())
    );

    // saved under another name: a whole one-file table again, and that is the one CaelBit works with
    let copy = dir.path().join("copy.zip");
    st.table_save_path(&copy).unwrap();
    assert_eq!(Packed::read(&copy).unwrap(), saved);
    assert_eq!(
        st.ext_state()[0].path,
        format!("helper.rhai in {}", copy.display())
    );
}

#[test]
fn add_and_remove_change_the_file_at_the_next_save() {
    let dir = tempfile::tempdir().unwrap();
    let zip = only_the_zip(&dir.path().join("z"));
    let before = std::fs::read(&zip).unwrap();
    let st = AppState::new();
    st.table_open_path(&zip).unwrap();

    // a script picked from somewhere on the disk
    let picked = dir.path().join("picked").join("more.rhai");
    std::fs::create_dir_all(picked.parent().unwrap()).unwrap();
    std::fs::write(
        &picked,
        "ui_button(\"More\", \"more\");\nfn more() { log(\"more v1\"); }\n",
    )
    .unwrap();
    st.ext_add_path(&picked).unwrap();
    assert!(st.status().table_dirty, "adding marks the table as changed");
    let ext = st.ext_state();
    assert_eq!(
        (ext[2].file.as_str(), ext[2].name.as_str()),
        ("more.rhai", "more")
    );
    assert_eq!(
        PathBuf::from(&ext[2].path),
        picked,
        "until the table is saved it is read from where it was picked"
    );
    assert!(!ext[2].inside && ext[0].inside);
    assert!(
        st.ext_add_path(&picked).unwrap_err().contains("already"),
        "not twice"
    );
    st.ext_enable(2, true).unwrap();
    st.ext_invoke(2, 0, None).unwrap();
    assert!(logged(&st, "more", "more v1"));
    assert_eq!(
        std::fs::read(&zip).unwrap(),
        before,
        "nothing reaches the file before Save"
    );

    // Remove takes the first script out, also at the next Save
    st.ext_remove(1).unwrap();
    assert_eq!(std::fs::read(&zip).unwrap(), before);

    st.table_save_path(&zip).unwrap();
    let saved = Packed::read(&zip).unwrap();
    let names: Vec<&str> = saved.files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        names,
        ["game.toml", "helper.rhai", "notes.md", "more.rhai"],
        "scripts/extra.rhai is out, more.rhai is in under its file name, and the text file is kept"
    );
    assert_eq!(
        saved.files[saved.find("notes.md").unwrap()].1,
        NOTES.as_bytes()
    );
    assert_eq!(
        saved.script("more.rhai").unwrap(),
        std::fs::read_to_string(&picked).unwrap()
    );
    let listed: Vec<String> = saved
        .table()
        .unwrap()
        .extensions
        .into_iter()
        .map(|e| e.file)
        .collect();
    assert_eq!(listed, ["helper.rhai", "more.rhai"]);
    // from now on it is the copy inside that counts, and the extension that was on stayed on
    let ext = st.ext_state();
    assert_eq!(ext[1].path, format!("more.rhai in {}", zip.display()));
    assert!(ext[1].enabled);
    std::fs::write(
        &picked,
        "ui_button(\"More\", \"more\");\nfn more() { log(\"more v2\"); }\n",
    )
    .unwrap();
    st.ext_reload(1).unwrap();
    st.ext_invoke(1, 0, None).unwrap();
    assert!(
        !logged(&st, "more", "more v2"),
        "the file it was picked from is no longer read"
    );

    // a file name that is inside already can't be added
    let same = dir.path().join("other").join("helper.rhai");
    std::fs::create_dir_all(same.parent().unwrap()).unwrap();
    std::fs::write(&same, "log(\"x\");").unwrap();
    let err = st.ext_add_path(&same).unwrap_err();
    assert!(
        err.contains("\"helper.rhai\"") && err.contains("inside"),
        "{err}"
    );
    assert_eq!(st.ext_state().len(), 2);
    // ...unless the one inside is removed first
    st.ext_remove(0).unwrap();
    st.ext_add_path(&same).unwrap();
    st.table_save_path(&zip).unwrap();
    assert_eq!(
        Packed::read(&zip).unwrap().script("helper.rhai").unwrap(),
        "log(\"x\");"
    );
}

#[test]
fn save_works_when_the_zip_was_moved_away() {
    let dir = tempfile::tempdir().unwrap();
    let zip = only_the_zip(&dir.path().join("z"));
    let st = AppState::new();
    st.table_open_path(&zip).unwrap();
    std::fs::remove_file(&zip).unwrap();
    // turning an extension on needs nothing from the disk: the scripts were read with the table
    st.ext_enable(0, true).unwrap();
    // Reload reads the file again, and says what is wrong; the extension stays as it was
    let err = st.ext_reload(0).unwrap_err();
    assert!(err.contains("game-v3.zip"), "{err}");
    assert_eq!(on(&st), [true, false]);
    assert!(st.ext_state()[0].error.is_none());
    // Save writes the whole table to its place again
    st.table_set_info("Game".into(), Some("Game.exe".into()), None, Some(4));
    st.table_save_path(&zip).unwrap();
    let saved = Packed::read(&zip).unwrap();
    assert_eq!(saved.files.len(), 4);
    assert_eq!(
        saved.files[saved.find("notes.md").unwrap()].1,
        NOTES.as_bytes(),
        "the text file inside is kept"
    );
    assert_eq!(saved.table().unwrap().version, Some(4));
}

#[test]
fn reload_reads_the_script_out_of_the_file_again() {
    let dir = tempfile::tempdir().unwrap();
    let zip = only_the_zip(&dir.path().join("z"));
    let st = AppState::new();
    st.table_open_path(&zip).unwrap();
    st.ext_enable(0, true).unwrap();
    st.ext_invoke(0, 0, None).unwrap();
    assert!(logged(&st, "Helper", "healed"));

    // the file is replaced by a newer one with a changed script (a pack script ran again, say)
    let mut newer = Packed::read(&zip).unwrap();
    newer
        .set(
            "helper.rhai",
            HELPER.replace("healed", "healed better").into_bytes(),
        )
        .unwrap();
    newer.write(&zip).unwrap();
    st.ext_invoke(0, 0, None).unwrap();
    assert!(
        !logged(&st, "Helper", "healed better"),
        "what is on keeps running until Reload"
    );
    st.ext_reload(0).unwrap();
    assert_eq!(on(&st), [true, false]);
    st.ext_invoke(0, 0, None).unwrap();
    assert!(logged(&st, "Helper", "healed better"));
    // Save keeps the script that was read last
    st.table_set_info(
        "Game".into(),
        Some("Game.exe".into()),
        Some("n".into()),
        Some(3),
    );
    st.table_save_path(&zip).unwrap();
    assert!(Packed::read(&zip)
        .unwrap()
        .script("helper.rhai")
        .unwrap()
        .contains("healed better"));

    // a script that is off can't be reloaded; a folder table's script is read from its file
    assert!(st
        .ext_reload(1)
        .unwrap_err()
        .contains("Turn the extension on first"));
    assert!(st.ext_reload(9).is_err());
    let folder = dir.path().join("t");
    st.table_open_path(&folder_table(&folder)).unwrap();
    st.ext_enable(0, true).unwrap();
    std::fs::write(
        folder.join("helper.rhai"),
        HELPER.replace("healed", "healed from the folder"),
    )
    .unwrap();
    st.ext_reload(0).unwrap();
    st.ext_invoke(0, 0, None).unwrap();
    assert!(logged(&st, "Helper", "healed from the folder"));
    // a script that no longer loads is off after Reload, and its card says why
    std::fs::write(folder.join("helper.rhai"), "fn oops( {").unwrap();
    assert!(st.ext_reload(0).is_err());
    assert_eq!(on(&st), [false, false]);
    assert!(st.ext_state()[0].error.is_some());
}

#[test]
fn the_name_save_as_suggests() {
    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new();
    // a table that was never saved: its name, as before
    assert_eq!(st.table_save_name(SaveKind::Table), "Untitled table.toml");
    assert_eq!(st.table_save_form(), SaveKind::Table);
    st.table_set_info("My: game?".into(), None, None, None);
    assert_eq!(st.table_save_name(SaveKind::Table), "My_ game_.toml");
    assert_eq!(st.table_save_name(SaveKind::OneFile), "My_ game_.zip");
    st.table_set_info("  ".into(), None, None, Some(2));
    assert_eq!(st.table_save_name(SaveKind::Table), "Untitled table.toml");

    // a folder table: its file's name, and for a one-file table the version too
    let folder = dir.path().join("t");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("wrath-2.7.0x.toml");
    std::fs::write(&path, table_text(Some(3), &[])).unwrap();
    st.table_open_path(&path).unwrap();
    assert_eq!(st.table_save_name(SaveKind::OneFile), "wrath-2.7.0x-v3.zip");
    assert_eq!(
        st.table_save_name(SaveKind::Table),
        "wrath-2.7.0x.toml",
        "the working file's name never carries the version"
    );
    assert_eq!(st.table_save_form(), SaveKind::Table);

    // packed under that name; the files inside keep theirs
    let zip = dir.path().join(st.table_save_name(SaveKind::OneFile));
    st.table_save_path(&zip).unwrap();
    assert_eq!(st.table_save_form(), SaveKind::OneFile);
    assert_eq!(Packed::read(&zip).unwrap().table_file, "wrath-2.7.0x.toml");
    assert_eq!(st.table_save_name(SaveKind::Table), "wrath-2.7.0x.toml");
    // a higher version in Table details: Save keeps the file's name, Save as suggests the new one
    st.table_set_info("Game".into(), Some("Game.exe".into()), None, Some(4));
    assert_eq!(st.table_save_name(SaveKind::OneFile), "wrath-2.7.0x-v4.zip");
    st.table_save_path(&zip).unwrap();
    assert!(
        zip.is_file() && !dir.path().join("wrath-2.7.0x-v4.zip").exists(),
        "CaelBit never renames a file"
    );
    assert_eq!(
        st.table_get().path.as_deref(),
        Some(zip.display().to_string().as_str())
    );
    // what is inside counts, not the file's name: opened again from the "-v3" file it is version 4
    assert_eq!(st.table_open_path(&zip).unwrap().version, Some(4));
    assert_eq!(st.table_save_name(SaveKind::OneFile), "wrath-2.7.0x-v4.zip");

    // a table without a version is suggested under its own name
    let plain = folder.join("plain.toml");
    std::fs::write(&plain, table_text(None, &[])).unwrap();
    st.table_open_path(&plain).unwrap();
    assert_eq!(st.table_save_name(SaveKind::OneFile), "plain.zip");
    assert_eq!(st.table_save_name(SaveKind::Table), "plain.toml");
    // what the window sends for the two kinds
    assert_eq!(
        serde_json::from_str::<SaveKind>("\"table\"").unwrap(),
        SaveKind::Table
    );
    assert_eq!(
        serde_json::from_str::<SaveKind>("\"one_file\"").unwrap(),
        SaveKind::OneFile
    );
}

#[test]
fn a_folder_table_is_saved_exactly_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("t");
    let path = folder_table(&folder);
    let st = AppState::new();
    st.table_open_path(&path).unwrap();
    st.table_save_path(&path).unwrap();
    // one file was written, the table's, and it reads back as the same table
    assert_eq!(
        files_in(&folder),
        [
            "game.toml",
            "helper.rhai",
            "notes.md",
            "other.txt",
            "scripts/extra.rhai",
            "trainer.exe"
        ]
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        table::to_toml(&table::from_toml(&table_text(Some(3), &TWO)).unwrap()).unwrap()
    );
    assert_eq!(
        std::fs::read(folder.join("helper.rhai")).unwrap(),
        HELPER.as_bytes()
    );
    // saved into another folder, its scripts are listed by where they are, as before
    let moved = dir.path().join("moved");
    std::fs::create_dir_all(&moved).unwrap();
    st.table_save_path(&moved.join("game.toml")).unwrap();
    assert_eq!(
        files_in(&moved),
        ["game.toml"],
        "Save as a table file writes the table file and nothing else"
    );
    let listed: Vec<PathBuf> = table::load(&moved.join("game.toml"))
        .unwrap()
        .extensions
        .into_iter()
        .map(|e| PathBuf::from(e.file))
        .collect();
    assert_eq!(
        listed,
        [
            folder.join("helper.rhai"),
            folder.join("scripts").join("extra.rhai")
        ]
    );
    // a file with another ending than .zip is a table file, as it always was
    st.table_save_path(&moved.join("game.txt")).unwrap();
    assert!(std::fs::read_to_string(moved.join("game.txt"))
        .unwrap()
        .starts_with("format = 1\n"));
}
