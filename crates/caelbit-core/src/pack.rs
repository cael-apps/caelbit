//! One-file tables: a table, its extensions and its readmes in one ordinary zip file.
//!
//! The zip holds what a table's folder holds: one table file (`.toml`), the scripts (`.rhai`) the
//! table lists, at the paths it lists them by, and text for a person to read (`.md`, `.txt`). The
//! table file is at the top of the zip, or everything is in one folder at the top, which is what
//! compressing a whole folder gives. Nothing in the table file says that it is packed.
//!
//! CaelBit reads such a file where it is, into memory, and checks all of it first: a zip that
//! breaks a rule is not opened at all, and the error says in a sentence what is wrong with it.
//! Nothing is ever unpacked onto the disk from here.

use crate::table::{self, Table};
use anyhow::{anyhow, bail, Result};
use std::io::{Cursor, Read, Write};
use std::path::Path;

/// The most files a one-file table can hold.
pub const MAX_FILES: usize = 500;
/// The most bytes a one-file table can unpack to, all its files together.
pub const MAX_BYTES: u64 = 100 * 1024 * 1024;
/// The endings a file inside can have: a table, a script, and text for a person to read.
pub const ENDINGS: [&str; 4] = ["toml", "rhai", "md", "txt"];

const ONLY_THESE: &str = "A one-file table holds only .toml, .rhai, .md and .txt files.";

/// A one-file table, read into memory.
#[derive(Debug, Clone, PartialEq)]
pub struct Packed {
    /// "" when the files are at the top of the zip, or "folder/" when everything is in one folder.
    pub top: String,
    /// The table file's name (it is at the top, so this has no folder in it).
    pub table_file: String,
    /// Every file, by its path without `top` and with "/" between folders, in the zip's order.
    pub files: Vec<(String, Vec<u8>)>,
}

/// A path as a table or a zip writes it, brought into shape: "/" between folders, whichever way
/// the slashes pointed, and nothing in it that leads outside. An absolute path ("/x", "C:/x") and
/// one with ".." in it are refused; the error says which it is.
pub fn inner_path(file: &str) -> Result<String> {
    let path = file.trim().replace('\\', "/");
    if path.starts_with('/') {
        bail!("starts at the top of a disk");
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => bail!("leads out of its folder (\"..\")"),
            p if p.contains(':') => bail!("names a disk"),
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        bail!("has no name");
    }
    Ok(parts.join("/"))
}

/// The ending of a file's name in lower case ("rhai"), or "" when it has none.
fn ending(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// Does the file start the way a zip file starts? That is the letters "PK" and two bytes that
/// say what follows (a file, the list of files, or the end of a zip with nothing in it). Text,
/// which is what a table file is, can't have those two bytes, whatever letters it starts with.
pub fn is_zip(path: &Path) -> bool {
    let mut start = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut start))
        .is_ok()
        && matches!(
            start,
            [b'P', b'K', 3, 4] | [b'P', b'K', 5, 6] | [b'P', b'K', 7, 8]
        )
}

/// The moment of writing, the way a zip keeps it (to the second, from 1980 on).
fn now() -> zip::DateTime {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // days since 1970 to a date (Howard Hinnant's "civil from days")
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    zip::DateTime::from_date_and_time(
        year as u16,
        month as u8,
        day as u8,
        (rest / 3600) as u8,
        (rest % 3600 / 60) as u8,
        (rest % 60) as u8,
    )
    .unwrap_or_default()
}

impl Packed {
    /// A one-file table that holds a table file and nothing else yet.
    pub fn new(table_file: &str, table: &Table) -> Result<Packed> {
        let table_file = inner_path(table_file)
            .map_err(|why| anyhow!("The table file's name \"{table_file}\" {why}."))?;
        Ok(Packed {
            top: String::new(),
            files: vec![(table_file.clone(), table::to_toml(table)?.into_bytes())],
            table_file,
        })
    }

    /// Read a one-file table from disk. The error is a sentence that names the file.
    pub fn read(path: &Path) -> Result<Packed> {
        // A file picked by mistake can be any size. Packing never makes text bigger than a little
        // over its own size, so a zip beyond the limit can't be a one-file table: it is refused
        // by its size, before any of it is read into memory.
        let size = std::fs::metadata(path)
            .map_err(|e| anyhow!("Couldn't read {}: {e}", path.display()))?
            .len();
        if size > MAX_BYTES + 1024 * 1024 {
            bail!(
                "{} can't be opened as a table. It is bigger than a one-file table can be ({} MB).",
                path.display(),
                MAX_BYTES / (1024 * 1024)
            );
        }
        let bytes =
            std::fs::read(path).map_err(|e| anyhow!("Couldn't read {}: {e}", path.display()))?;
        Packed::from_bytes(&bytes)
            .map_err(|why| anyhow!("{} can't be opened as a table. {why:#}", path.display()))
    }

    /// Read a one-file table from the bytes of a zip file, with every check. The error says what
    /// is wrong with it, naming the file inside where there is one.
    pub fn from_bytes(bytes: &[u8]) -> Result<Packed> {
        Packed::from_bytes_within(bytes, MAX_FILES, MAX_BYTES)
    }

    fn from_bytes_within(bytes: &[u8], max_files: usize, max_bytes: u64) -> Result<Packed> {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| anyhow!("It isn't a zip file, or it is damaged ({e})."))?;
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut total = 0u64;
        for i in 0..zip.len() {
            let (raw, folder) = {
                let entry = zip
                    .by_index_data(i)
                    .map_err(|e| anyhow!("It is damaged ({e})."))?;
                let name = entry
                    .name()
                    .map_err(|e| anyhow!("A file in it has a name that can't be read ({e})."))?
                    .into_owned();
                let folder = entry.is_dir() || name.ends_with(['/', '\\']);
                (name, folder)
            };
            if folder {
                continue; // an entry for a folder holds nothing
            }
            let path = inner_path(&raw).map_err(|why| {
                anyhow!("\"{raw}\" in it {why}. A file in a one-file table can't point outside it.")
            })?;
            if !ENDINGS.contains(&ending(&path).as_str()) {
                bail!("\"{path}\" in it is not a table, a script or a text file. {ONLY_THESE}");
            }
            if files.iter().any(|(p, _)| p.eq_ignore_ascii_case(&path)) {
                bail!("\"{path}\" is in it twice.");
            }
            if files.len() >= max_files {
                bail!("It holds more than {max_files} files.");
            }
            let mut entry = zip.by_index(i).map_err(|e| match e {
                zip::result::ZipError::UnsupportedArchive(_) | zip::result::ZipError::InvalidPassword => anyhow!("\"{path}\" in it is locked with a password, or packed in a way CaelBit doesn't read."),
                zip::result::ZipError::CompressionMethodNotSupported(_) => anyhow!("\"{path}\" in it is packed in a way CaelBit doesn't read. Make the zip again the ordinary way."),
                other => anyhow!("\"{path}\" in it can't be read ({other})."),
            })?;
            // (counted while unpacking: the size a zip claims for a file can be anything)
            let room = max_bytes - total;
            let mut data = Vec::new();
            (&mut entry)
                .take(room + 1)
                .read_to_end(&mut data)
                .map_err(|e| {
                    anyhow!("\"{path}\" in it can't be read ({e}). The file may be damaged.")
                })?;
            total += data.len() as u64;
            if total > max_bytes {
                bail!(
                    "It unpacks to more than {} MB.",
                    max_bytes.div_ceil(1024 * 1024)
                );
            }
            files.push((path, data));
        }

        // everything in one folder at the top: that folder is left out of the paths
        let first = |p: &str| p.split_once('/').map(|(folder, _)| folder.to_string());
        let top = match files.first().and_then(|(p, _)| first(p)) {
            Some(folder)
                if files
                    .iter()
                    .all(|(p, _)| first(p).as_deref() == Some(folder.as_str())) =>
            {
                format!("{folder}/")
            }
            _ => String::new(),
        };
        for (p, _) in files.iter_mut() {
            *p = p[top.len()..].to_string();
        }

        let tables: Vec<&str> = files
            .iter()
            .map(|(p, _)| p.as_str())
            .filter(|p| ending(p) == "toml")
            .collect();
        let table_file = match tables.as_slice() {
            [] => bail!("There is no table file (.toml) in it."),
            [one] => one.to_string(),
            [a, b, ..] => bail!("It holds more than one table file (\"{a}\" and \"{b}\"). A one-file table holds exactly one."),
        };
        if table_file.contains('/') {
            bail!("The table file \"{table_file}\" is inside a folder. It has to be at the top of the zip, or everything has to be in one folder.");
        }
        let packed = Packed {
            top,
            table_file,
            files,
        };
        // the table has to be one, and every script it lists has to be inside
        let table = packed.table()?;
        for ext in &table.extensions {
            packed.script(&ext.file)?;
        }
        Ok(packed)
    }

    /// The table inside.
    pub fn table(&self) -> Result<Table> {
        let at = self
            .find(&self.table_file)
            .ok_or_else(|| anyhow!("There is no table file (.toml) in it."))?;
        let text = std::str::from_utf8(&self.files[at].1)
            .map_err(|_| anyhow!("The table file \"{}\" in it isn't text.", self.table_file))?;
        table::from_toml(text).map_err(|e| {
            anyhow!(
                "The table file \"{}\" in it can't be read: {e:#}.",
                self.table_file
            )
        })
    }

    /// Where a file is in `files`, by the path a table lists it by. Slashes may point either way,
    /// and capital letters count only when two files differ in nothing else.
    pub fn find(&self, file: &str) -> Option<usize> {
        let path = inner_path(file).ok()?;
        self.files.iter().position(|(p, _)| *p == path).or_else(|| {
            self.files
                .iter()
                .position(|(p, _)| p.to_lowercase() == path.to_lowercase())
        })
    }

    /// The text of a script the table lists. The error says what is wrong: the line points
    /// outside the file, the script isn't inside, or it isn't text.
    pub fn script(&self, file: &str) -> Result<String> {
        if let Err(why) = inner_path(file) {
            bail!("The table lists the script \"{file}\", which {why}. A one-file table can only use scripts that are inside it.");
        }
        let at = self.find(file).ok_or_else(|| {
            anyhow!("The table lists the script \"{file}\", but that file isn't in it.")
        })?;
        String::from_utf8(self.files[at].1.clone())
            .map_err(|_| anyhow!("The script \"{file}\" in it isn't text."))
    }

    /// Put a file in, or replace the one that is there under that path.
    pub fn set(&mut self, file: &str, bytes: Vec<u8>) -> Result<()> {
        let path = inner_path(file).map_err(|why| anyhow!("\"{file}\" {why}."))?;
        if !ENDINGS.contains(&ending(&path).as_str()) {
            bail!("\"{path}\" is not a table, a script or a text file. {ONLY_THESE}");
        }
        match self.find(&path) {
            Some(at) => self.files[at].1 = bytes,
            None => self.files.push((path, bytes)),
        }
        Ok(())
    }

    /// Take a file out. Nothing happens when it isn't there.
    pub fn remove(&mut self, file: &str) {
        if let Some(at) = self.find(file) {
            self.files.remove(at);
        }
    }

    /// The zip file's bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(now());
        for (path, bytes) in &self.files {
            zip.start_file(format!("{}{path}", self.top), options)
                .map_err(|e| anyhow!("Couldn't pack \"{path}\": {e}"))?;
            zip.write_all(bytes)
                .map_err(|e| anyhow!("Couldn't pack \"{path}\": {e}"))?;
        }
        Ok(zip
            .finish()
            .map_err(|e| anyhow!("Couldn't finish the zip file: {e}"))?
            .into_inner())
    }

    /// Write the zip file: to a temporary file first, which then takes the place of `path`, so a
    /// failure halfway leaves the old file as it was.
    pub fn write(&self, path: &Path) -> Result<()> {
        let bytes = self.to_bytes()?;
        // Nothing is written that would not be read again: what is about to be saved goes
        // through the same checks as a file that is opened.
        Packed::from_bytes(&bytes)
            .map_err(|why| anyhow!("This can't be saved as a one-file table. {why:#}"))?;
        let mut name = path
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        name.push(".tmp");
        let tmp = path.with_file_name(name);
        std::fs::write(&tmp, bytes)
            .map_err(|e| anyhow!("Couldn't write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            anyhow!("Couldn't save {}: {e}", path.display())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::ExtensionRef;

    const SCRIPT: &str = "ui_button(\"Give gold\", \"give\");\nfn give() { log(\"gave gold\"); }\n";
    const EXTRA: &str = "ui_label(\"Extra\", \"text\");\nfn text() { \"extra\" }\n";
    const NOTES: &str = "# Notes\n\nMade for CaelBit's tests. Not only ASCII: Ünïcödé.\n";

    /// A small table that lists `scripts`.
    fn table_text(scripts: &[&str]) -> String {
        let mut text = String::from("format = 1\nname = \"Fixture game\"\nversion = 2\nprocess = \"Game.exe\"\n\n[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"1000\"\n");
        for s in scripts {
            text += &format!("\n[[extension]]\nfile = '{s}'\n");
        }
        text
    }

    /// A zip file with exactly these entries, names as given (a name that ends in "/" is a folder).
    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in files {
            if name.ends_with('/') {
                zip.add_directory(name.to_string(), options).unwrap();
            } else {
                zip.start_file(name.to_string(), options).unwrap();
                zip.write_all(bytes).unwrap();
            }
        }
        zip.finish().unwrap().into_inner()
    }

    /// What a zip with these entries is refused with.
    fn refused(files: &[(&str, &[u8])]) -> String {
        format!("{:#}", Packed::from_bytes(&zip_of(files)).unwrap_err())
    }

    fn good() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            (
                "game.toml",
                table_text(&["helper.rhai", "scripts/extra.rhai"]).into_bytes(),
            ),
            ("helper.rhai", SCRIPT.into()),
            ("scripts/extra.rhai", EXTRA.into()),
            ("notes.md", NOTES.into()),
        ]
    }

    fn as_refs<'a>(files: &'a [(&'a str, Vec<u8>)]) -> Vec<(&'a str, &'a [u8])> {
        files.iter().map(|(n, b)| (*n, b.as_slice())).collect()
    }

    #[test]
    fn a_table_packed_and_read_back_is_the_same_files() {
        let table = table::from_toml(&table_text(&["helper.rhai", "scripts/extra.rhai"])).unwrap();
        let mut packed = Packed::new("game.toml", &table).unwrap();
        packed.set("helper.rhai", SCRIPT.into()).unwrap();
        packed.set("scripts\\extra.rhai", EXTRA.into()).unwrap();
        packed.set("notes.md", NOTES.into()).unwrap();
        assert_eq!(
            packed
                .files
                .iter()
                .map(|(p, _)| p.as_str())
                .collect::<Vec<_>>(),
            ["game.toml", "helper.rhai", "scripts/extra.rhai", "notes.md"]
        );

        let back = Packed::from_bytes(&packed.to_bytes().unwrap()).unwrap();
        assert_eq!(
            back, packed,
            "the same files, byte for byte, in the same order"
        );
        assert_eq!(back.top, "");
        assert_eq!(back.table_file, "game.toml");
        assert_eq!(back.table().unwrap(), table);
        assert_eq!(back.script("helper.rhai").unwrap(), SCRIPT);
        assert_eq!(back.script("scripts/extra.rhai").unwrap(), EXTRA);
        assert_eq!(
            back.files[3],
            ("notes.md".to_string(), NOTES.as_bytes().to_vec())
        );
        // the zip is an ordinary one: its first bytes say so, and the names inside are plain
        let bytes = packed.to_bytes().unwrap();
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let names: Vec<String> = (0..zip.len())
            .map(|i| zip.by_index(i).unwrap().name().unwrap().into_owned())
            .collect();
        assert_eq!(
            names,
            ["game.toml", "helper.rhai", "scripts/extra.rhai", "notes.md"]
        );
        assert!(
            zip.by_index(0)
                .unwrap()
                .last_modified()
                .is_some_and(|t| t.year() >= 2026),
            "files carry the moment they were packed"
        );
    }

    #[test]
    fn everything_in_one_folder_at_the_top_opens() {
        let files = good();
        let inside: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|(n, b)| (format!("wrath-2.7.0x/{n}"), b.clone()))
            .collect();
        let refs: Vec<(&str, &[u8])> = inside
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        let packed = Packed::from_bytes(&zip_of(&refs)).unwrap();
        assert_eq!(packed.top, "wrath-2.7.0x/");
        assert_eq!(packed.table_file, "game.toml");
        assert_eq!(
            packed
                .files
                .iter()
                .map(|(p, _)| p.as_str())
                .collect::<Vec<_>>(),
            ["game.toml", "helper.rhai", "scripts/extra.rhai", "notes.md"],
            "paths are the ones the table lists"
        );
        assert_eq!(packed.script("scripts/extra.rhai").unwrap(), EXTRA);
        // written again, the folder is still there
        let back = Packed::from_bytes(&packed.to_bytes().unwrap()).unwrap();
        assert_eq!(back, packed);
    }

    #[test]
    fn the_table_at_the_top_with_scripts_in_a_folder_opens() {
        let files = good();
        let packed = Packed::from_bytes(&zip_of(&as_refs(&files))).unwrap();
        assert_eq!(
            (packed.top.as_str(), packed.table_file.as_str()),
            ("", "game.toml")
        );
        // a table with no extensions and nothing else is a one-file table too
        let alone =
            Packed::from_bytes(&zip_of(&[("only.toml", table_text(&[]).as_bytes())])).unwrap();
        assert_eq!(alone.files.len(), 1);
        // ...and so is one whose only file is in a folder
        let alone =
            Packed::from_bytes(&zip_of(&[("folder/only.toml", table_text(&[]).as_bytes())]))
                .unwrap();
        assert_eq!(
            (alone.top.as_str(), alone.table_file.as_str()),
            ("folder/", "only.toml")
        );
    }

    #[test]
    fn folder_entries_are_passed_over() {
        let table = table_text(&["scripts/extra.rhai"]);
        let packed = Packed::from_bytes(&zip_of(&[
            ("game/", b""),
            ("game/game.toml", table.as_bytes()),
            ("game/scripts/", b""),
            ("game/scripts/extra.rhai", EXTRA.as_bytes()),
            ("game/empty/", b""),
        ]))
        .unwrap();
        assert_eq!(packed.top, "game/");
        assert_eq!(packed.files.len(), 2);
    }

    #[test]
    fn names_with_backslashes_and_other_capitals_are_found() {
        // the table says Helper.rhai and scripts\extra.rhai; the zip has helper.rhai and Scripts/Extra.rhai
        let table = table_text(&["Helper.rhai", "scripts\\extra.rhai", "./notes/../x.rhai"]);
        let err = refused(&[
            ("game.toml", table.as_bytes()),
            ("helper.rhai", SCRIPT.as_bytes()),
            ("Scripts/Extra.rhai", EXTRA.as_bytes()),
        ]);
        assert!(err.contains("x.rhai") && err.contains("\"..\""), "{err}");
        let table = table_text(&["Helper.rhai", "scripts\\extra.rhai"]);
        let packed = Packed::from_bytes(&zip_of(&[
            ("game.toml", table.as_bytes()),
            ("helper.rhai", SCRIPT.as_bytes()),
            ("Scripts\\Extra.rhai", EXTRA.as_bytes()),
        ]))
        .unwrap();
        assert_eq!(packed.script("Helper.rhai").unwrap(), SCRIPT);
        assert_eq!(packed.script("scripts\\extra.rhai").unwrap(), EXTRA);
        assert_eq!(
            packed.files[2].0, "Scripts/Extra.rhai",
            "kept as the zip has it, with the slash the usual way"
        );
        // with two that differ only in their capitals, the exact one is taken
        let table = table_text(&["a.rhai"]);
        let err = refused(&[
            ("game.toml", table.as_bytes()),
            ("A.rhai", b"1"),
            ("a.rhai", b"2"),
        ]);
        assert!(
            err.contains("twice"),
            "two files that Windows could not tell apart: {err}"
        );
    }

    #[test]
    fn a_file_that_is_not_text_is_refused() {
        let table = table_text(&[]);
        for bad in [
            "trainer.exe",
            "hook.dll",
            "wrath.rhai.in",
            "README",
            "photo.JPG",
            "sub/thing.bin",
            ".hidden",
        ] {
            let err = refused(&[("game.toml", table.as_bytes()), (bad, b"x")]);
            assert!(err.contains(&format!("\"{bad}\"")), "{bad}: {err}");
            assert!(
                err.contains("not a table, a script or a text file")
                    && err.contains(".toml, .rhai, .md and .txt"),
                "{bad}: {err}"
            );
        }
        // the four endings are fine in any capitals
        Packed::from_bytes(&zip_of(&[
            ("GAME.TOML", table.as_bytes()),
            ("Notes.MD", b"x"),
            ("read me.Txt", b"x"),
            ("spare.RHAI", b"x"),
        ]))
        .unwrap();
    }

    #[test]
    fn two_tables_or_none_are_refused() {
        let table = table_text(&[]);
        let err = refused(&[("a.toml", table.as_bytes()), ("b.toml", table.as_bytes())]);
        assert!(
            err.contains("more than one table file")
                && err.contains("\"a.toml\"")
                && err.contains("\"b.toml\""),
            "{err}"
        );
        // also when the second is deeper inside
        let err = refused(&[
            ("a.toml", table.as_bytes()),
            ("old/b.toml", table.as_bytes()),
        ]);
        assert!(err.contains("more than one table file"), "{err}");
        let err = refused(&[("notes.md", b"x"), ("helper.rhai", SCRIPT.as_bytes())]);
        assert!(err.contains("no table file"), "{err}");
        // an empty zip
        let err = refused(&[]);
        assert!(err.contains("no table file"), "{err}");
    }

    #[test]
    fn a_table_deeper_than_the_top_is_refused() {
        let table = table_text(&[]);
        // one folder at the top, and the table one level further in
        let err = refused(&[
            ("game/tables/game.toml", table.as_bytes()),
            ("game/notes.md", b"x"),
        ]);
        assert!(
            err.contains("\"tables/game.toml\" is inside a folder"),
            "{err}"
        );
        // files in two folders at the top: there is no top folder, so the table is not at the top
        let err = refused(&[("a/game.toml", table.as_bytes()), ("b/notes.md", b"x")]);
        assert!(
            err.contains("\"a/game.toml\" is inside a folder")
                && err.contains("at the top of the zip, or everything has to be in one folder"),
            "{err}"
        );
        // a file at the top and the table in a folder
        let err = refused(&[("notes.md", b"x"), ("a/game.toml", table.as_bytes())]);
        assert!(err.contains("is inside a folder"), "{err}");
    }

    #[test]
    fn a_path_that_points_outside_is_refused() {
        let table = table_text(&[]);
        for (bad, why) in [
            ("/etc/x.rhai", "top of a disk"),
            ("\\x.rhai", "top of a disk"),
            ("C:/Windows/x.rhai", "names a disk"),
            ("C:\\x.rhai", "names a disk"),
            ("../x.rhai", "\"..\""),
            ("scripts/../../x.rhai", "\"..\""),
            ("a\\..\\x.rhai", "\"..\""),
        ] {
            let err = refused(&[("game.toml", table.as_bytes()), (bad, b"x")]);
            assert!(
                err.contains(&format!("\"{bad}\"")) && err.contains(why),
                "{bad}: {err}"
            );
            assert!(err.contains("can't point outside it"), "{bad}: {err}");
        }
    }

    #[test]
    fn a_listed_script_has_to_be_inside() {
        let table = table_text(&["helper.rhai", "missing.rhai"]);
        let err = refused(&[
            ("game.toml", table.as_bytes()),
            ("helper.rhai", SCRIPT.as_bytes()),
        ]);
        assert!(
            err.contains("lists the script \"missing.rhai\", but that file isn't in it"),
            "{err}"
        );
        // a line that points outside the file, whichever way
        for outside in [
            "../helper.rhai",
            "C:\\Tables\\helper.rhai",
            "/home/x/helper.rhai",
            "scripts/../../helper.rhai",
        ] {
            let table = table_text(&[outside]);
            let err = refused(&[
                ("game.toml", table.as_bytes()),
                ("helper.rhai", SCRIPT.as_bytes()),
            ]);
            assert!(
                err.contains(&format!("lists the script \"{outside}\"")),
                "{outside}: {err}"
            );
            assert!(
                err.contains("can only use scripts that are inside it"),
                "{outside}: {err}"
            );
        }
        // a script that isn't text
        let table = table_text(&["helper.rhai"]);
        let err = refused(&[
            ("game.toml", table.as_bytes()),
            ("helper.rhai", &[0xFF, 0xFE, 0x00, 0x41]),
        ]);
        assert!(err.contains("\"helper.rhai\" in it isn't text"), "{err}");
    }

    #[test]
    fn a_table_that_cannot_be_read_is_refused() {
        let err = refused(&[("game.toml", b"this is [not a table")]);
        assert!(
            err.contains("The table file \"game.toml\" in it can't be read"),
            "{err}"
        );
        let err = refused(&[("game.toml", &[0xFF, 0xFE, 0x00])]);
        assert!(err.contains("\"game.toml\" in it isn't text"), "{err}");
        let err = refused(&[("game.toml", b"format = 99\nname = \"From later\"\n")]);
        assert!(err.contains("newer version of CaelBit"), "{err}");
        let err = refused(&[("game.toml", b"name = \"Odd\"\nversion = 0\n")]);
        assert!(err.contains("whole number from 1 up"), "{err}");
    }

    #[test]
    fn too_many_files_or_bytes_are_refused() {
        let table = table_text(&[]);
        let notes: Vec<(String, Vec<u8>)> = (0..6)
            .map(|i| (format!("note{i}.txt"), vec![b'x'; 1000]))
            .collect();
        let mut files: Vec<(&str, &[u8])> = vec![("game.toml", table.as_bytes())];
        files.extend(notes.iter().map(|(n, b)| (n.as_str(), b.as_slice())));
        let bytes = zip_of(&files);
        // seven files of about 6,200 bytes together
        Packed::from_bytes_within(&bytes, 7, 10_000).unwrap();
        let err = format!(
            "{:#}",
            Packed::from_bytes_within(&bytes, 6, 10_000).unwrap_err()
        );
        assert!(err.contains("more than 6 files"), "{err}");
        let err = format!(
            "{:#}",
            Packed::from_bytes_within(&bytes, 7, 5_000).unwrap_err()
        );
        assert!(err.contains("unpacks to more than"), "{err}");
        // what counts is what comes out, however small the zip is: a megabyte of one letter packs to about a kilobyte
        let big = vec![b'a'; 1024 * 1024];
        let bytes = zip_of(&[("game.toml", table.as_bytes()), ("big.txt", &big)]);
        assert!(bytes.len() < 10_000, "{}", bytes.len());
        let err = format!(
            "{:#}",
            Packed::from_bytes_within(&bytes, 7, 500_000).unwrap_err()
        );
        assert!(err.contains("unpacks to more than 1 MB"), "{err}");
        Packed::from_bytes_within(&bytes, 7, 2 * 1024 * 1024).unwrap();
        // the limits CaelBit has
        assert_eq!((MAX_FILES, MAX_BYTES), (500, 100 * 1024 * 1024));
    }

    #[test]
    fn something_that_is_not_a_zip_or_is_damaged_is_refused() {
        for junk in [
            &b"format = 1\nname = \"A table file, not a zip\"\n"[..],
            b"",
            b"PK\x03\x04 and then nothing that makes sense",
        ] {
            let err = format!("{:#}", Packed::from_bytes(junk).unwrap_err());
            assert!(err.contains("isn't a zip file, or it is damaged"), "{err}");
        }
        // a good zip with its end cut off
        let files = good();
        let bytes = zip_of(&as_refs(&files));
        let err = format!(
            "{:#}",
            Packed::from_bytes(&bytes[..bytes.len() - 30]).unwrap_err()
        );
        assert!(err.contains("isn't a zip file, or it is damaged"), "{err}");
        // a good zip with a file's packed bytes spoiled: the file is named, and nothing is opened
        let mut spoiled = bytes.clone();
        let at = spoiled
            .windows(11)
            .position(|w| w == b"helper.rhai")
            .unwrap()
            + 11;
        for b in &mut spoiled[at..at + 20] {
            *b ^= 0x5A;
        }
        let err = format!("{:#}", Packed::from_bytes(&spoiled).unwrap_err());
        assert!(err.contains("\"helper.rhai\" in it can't be read"), "{err}");
    }

    #[test]
    fn reading_from_disk_names_the_file_and_writing_goes_through_a_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game-v2.zip");
        // an older file is there already
        std::fs::write(&path, b"old").unwrap();
        assert!(!is_zip(&path));
        let files = good();
        let packed = Packed::from_bytes(&zip_of(&as_refs(&files))).unwrap();
        packed.write(&path).unwrap();
        assert!(is_zip(&path));
        assert_eq!(Packed::read(&path).unwrap(), packed);
        let left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["game-v2.zip"], "no temporary file is left behind");

        // a zip that is no table: the sentence names the file on disk and says what is wrong
        let photos = dir.path().join("photos.zip");
        std::fs::write(&photos, zip_of(&[("IMG_001.jpg", b"x")])).unwrap();
        let err = format!("{:#}", Packed::read(&photos).unwrap_err());
        assert!(
            err.contains("photos.zip can't be opened as a table.")
                && err.contains("\"IMG_001.jpg\" in it is not a table, a script or a text file"),
            "{err}"
        );
        let err = format!(
            "{:#}",
            Packed::read(&dir.path().join("nowhere.zip")).unwrap_err()
        );
        assert!(
            err.contains("Couldn't read") && err.contains("nowhere.zip"),
            "{err}"
        );
        // a table file is not a zip
        let toml = dir.path().join("game.toml");
        std::fs::write(&toml, table_text(&[])).unwrap();
        assert!(!is_zip(&toml) && !is_zip(&dir.path().join("nowhere.zip")));
        // ...also one whose text happens to start with the two letters a zip starts with
        let pk = dir.path().join("pk.toml");
        std::fs::write(&pk, "PKMN = 3\nname = \"Starts with PK\"\n").unwrap();
        assert!(
            !is_zip(&pk),
            "what makes a zip is its first four bytes, not the letters PK"
        );
        assert_eq!(table::load(&pk).unwrap().name, "Starts with PK");
        // a zip with nothing in it starts another way than one with files, and is a zip all the same
        let empty = dir.path().join("empty.zip");
        std::fs::write(&empty, zip_of(&[])).unwrap();
        assert!(is_zip(&empty));
        assert!(format!("{:#}", Packed::read(&empty).unwrap_err()).contains("no table file"));
    }

    #[test]
    fn a_file_far_too_big_to_be_a_table_is_not_read() {
        // A file picked by mistake can be any size. One that is bigger than a one-file table can
        // be is refused by its size, before any of it is read into memory.
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("backup.zip");
        let file = std::fs::File::create(&big).unwrap();
        file.set_len(MAX_BYTES + 2 * 1024 * 1024).unwrap(); // (a file with nothing in it, of that size)
        drop(file);
        let err = format!("{:#}", Packed::read(&big).unwrap_err());
        assert!(
            err.contains("backup.zip can't be opened as a table")
                && err.contains("bigger than a one-file table can be"),
            "{err}"
        );
        assert!(err.contains("100 MB"), "{err}");
    }

    #[test]
    fn nothing_is_written_that_would_not_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game-v2.zip");
        let files = good();
        let fine = Packed::from_bytes(&zip_of(&as_refs(&files))).unwrap();
        fine.write(&path).unwrap();
        let before = std::fs::read(&path).unwrap();

        // the table lists a script that was taken out
        let mut gone = fine.clone();
        gone.remove("helper.rhai");
        let err = format!("{:#}", gone.write(&path).unwrap_err());
        assert!(
            err.contains("can't be saved as a one-file table")
                && err.contains("lists the script \"helper.rhai\", but that file isn't in it"),
            "{err}"
        );
        // a second table file got in
        let mut two = fine.clone();
        two.set("other.toml", table_text(&[]).into_bytes()).unwrap();
        let err = format!("{:#}", two.write(&path).unwrap_err());
        assert!(err.contains("more than one table file"), "{err}");
        // each time the file that was there is as it was, and no temporary file is left
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["game-v2.zip"]);
    }

    #[test]
    fn files_can_be_put_in_replaced_and_taken_out() {
        let table = table::from_toml(&table_text(&[])).unwrap();
        let mut packed = Packed::new("game.toml", &table).unwrap();
        packed.set("helper.rhai", b"1".to_vec()).unwrap();
        packed.set("HELPER.rhai", b"2".to_vec()).unwrap();
        assert_eq!(
            packed.files.len(),
            2,
            "the same file, whatever its capitals"
        );
        assert_eq!(packed.files[1], ("helper.rhai".to_string(), b"2".to_vec()));
        assert!(packed
            .set("trainer.exe", b"x".to_vec())
            .unwrap_err()
            .to_string()
            .contains("not a table, a script or a text file"));
        assert!(packed.set("../x.rhai", b"x".to_vec()).is_err());
        packed.remove("Helper.rhai");
        packed.remove("never-there.rhai");
        assert_eq!(packed.files.len(), 1);
        // a table file can't be made with a name that points elsewhere
        assert!(Packed::new("../game.toml", &table).is_err());
        let _ = ExtensionRef::new("x.rhai");
    }

    /// The zips in `tests/fixtures/one-file` were made on a Windows 11 PC (build 26300) on
    /// 2026-12-22, from a folder `fixture-game` holding the files below, each from the files
    /// (`files-…`) and from their folder (`folder-…`):
    ///   - `…-tar.zip`: `tar.exe -a -c -f` (bsdtar 3.8.9, libarchive, the code Explorer's
    ///     "Compress to ZIP file" uses). It writes an entry for each folder, and the sizes after
    ///     each file instead of in front.
    ///   - `…-pwsh7.zip`: `Compress-Archive` in PowerShell 7.7.
    ///   - `…-ps51.zip`: `Compress-Archive` in Windows PowerShell 5.1, which writes the folders
    ///     in a path with backslashes.
    ///   - `…-shell.zip`: the Shell's own compressed folder ("Send to > Compressed (zipped)
    ///     folder"), through `Shell.Application`.
    #[test]
    fn zips_made_by_windows_open() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("one-file");
        let table = "format = 1\nname = \"Fixture game\"\nversion = 2\nprocess = \"Game.exe\"\n\n[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"1000\"\n\n[[extension]]\nfile = \"helper.rhai\"\nname = \"Helper\"\nabout = \"Finds the gold.\"\nneeded = true\n\n[[extension]]\nfile = \"scripts/extra.rhai\"\n";
        for tool in ["tar", "pwsh7", "ps51", "shell"] {
            for (shape, top) in [("files", ""), ("folder", "fixture-game/")] {
                let name = format!("{shape}-{tool}.zip");
                let packed =
                    Packed::read(&dir.join(&name)).unwrap_or_else(|e| panic!("{name}: {e:#}"));
                assert_eq!(packed.top, top, "{name}");
                assert_eq!(packed.table_file, "game.toml", "{name}");
                let mut paths: Vec<&str> = packed.files.iter().map(|(p, _)| p.as_str()).collect();
                paths.sort();
                assert_eq!(
                    paths,
                    ["game.toml", "helper.rhai", "notes.md", "scripts/extra.rhai"],
                    "{name}"
                );
                assert_eq!(
                    std::str::from_utf8(&packed.files[packed.find("game.toml").unwrap()].1)
                        .unwrap(),
                    table,
                    "{name}"
                );
                let t = packed.table().unwrap();
                assert_eq!(
                    (t.name.as_str(), t.version, t.extensions.len()),
                    ("Fixture game", Some(2), 2),
                    "{name}"
                );
                assert_eq!(t.extensions[0].shown_name(), "Helper");
                assert!(t.extensions[0].needed);
                assert_eq!(packed.script("helper.rhai").unwrap(), SCRIPT, "{name}");
                assert_eq!(
                    packed.script("scripts/extra.rhai").unwrap(),
                    EXTRA,
                    "{name}"
                );
                assert_eq!(
                    packed.files[packed.find("notes.md").unwrap()].1,
                    NOTES.as_bytes(),
                    "{name}"
                );
            }
        }
    }
}
