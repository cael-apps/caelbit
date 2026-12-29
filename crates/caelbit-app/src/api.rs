//! Every operation the window can ask for. The Tauri commands are thin wrappers around these,
//! so the same code can be tested without a window.
//!
//! Errors are plain sentences for the user (`Result<_, String>`).

use crate::state::{
    fingerprint, leads_elsewhere, sanitize_color_theme, unreadable, AppState, AttachInfo,
    ColumnSettings, ExtOnOpen, ExtSlot, JobOut, RememberedTables, ScriptSource, TableState,
    ThemeMode, WindowGeometry, WriteOut, ZOOM_PERCENT,
};
use caelbit_core::address::{self, HexNum};
use caelbit_core::ct;
use caelbit_core::engine;
use caelbit_core::pack::{self, Packed};
use caelbit_core::pointer::{self, PointerScanOptions};
use caelbit_core::process::{self, describe_address, MemoryAccess, Proc, ProcessInfo};
use caelbit_core::readme::{self, Block};
use caelbit_core::scan::{ScanKind, ScanOptions, ScanSession};
use caelbit_core::script::{Control, Extension, LogLine, PickerRows};
use caelbit_core::table::{self, Entry, ExtensionRef, Table, ValueList, ValueNames};
use caelbit_core::util::{self, parse_hex_i64, shex};
use caelbit_core::value::{self, ValueType};
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

type R<T> = Result<T, String>;

fn e2s(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Run a piece of background work so that a mistake inside CaelBit (a panic) becomes an error like
/// any other. Otherwise the thread would just end, the job would never be over, and no other scan
/// could be started.
fn guarded<T>(work: impl FnOnce() -> anyhow::Result<T>) -> R<T> {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    catch_unwind(AssertUnwindSafe(work))
        .map_err(|what| {
            let what = what
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| what.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            format!("Something went wrong inside CaelBit, so this was stopped. ({what})")
        })?
        .map_err(|e| format!("{e:#}"))
}

fn plural(n: u64, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

#[derive(Serialize, Debug)]
pub struct StatusOut {
    pub attached: Option<AttachInfo>,
    pub job: Option<JobOut>,
    pub log_seq: u64,
    pub table_dirty: bool,
    pub table_name: String,
    /// The table's version, if its author gave it one.
    pub table_version: Option<u32>,
    pub scan_count: Option<u64>,
    pub scan_passes: u32,
    pub scan_busy: bool,
    pub scan_can_undo: bool,
    pub pointer_count: usize,
    /// pointer scan results that haven't been saved to a file
    pub pointer_dirty: bool,
    /// Rises when something was changed from outside the window (by Claude).
    pub external_rev: u64,
    /// Rises when a table was opened from outside the window: what the window shows next is
    /// another table, so it starts afresh (every group folded, nothing selected).
    pub tables_opened: u64,
}

#[derive(Serialize, Debug)]
pub struct ResultRow {
    pub addr: u64,
    pub place: String,
    pub value: Option<String>,
    pub prev: String,
}

#[derive(Serialize, Debug)]
pub struct ResultsOut {
    pub total: u64,
    pub value_type: Option<ValueType>,
    pub rows: Vec<ResultRow>,
}

#[derive(Serialize, Debug)]
pub struct EntryOut {
    pub id: u64,
    pub entry: Entry,
    pub frozen: bool,
}

#[derive(Serialize, Debug)]
pub struct TableOut {
    pub name: String,
    /// The table's version: the author's count of how often it was handed out changed.
    pub version: Option<u32>,
    pub process: Option<String>,
    pub notes: Option<String>,
    /// The readme the table names for itself, as its file lists it; `None` when it names none.
    /// (Whether it can be shown is found out when it is asked for: [`AppState::readme`].)
    pub readme: Option<String>,
    pub path: Option<String>,
    pub dirty: bool,
    /// The lists of names for values that entries can share. An entry uses one by its name.
    pub lists: Vec<ValueList>,
    pub entries: Vec<EntryOut>,
    /// Only in the answer to opening a table that comes with extensions: what was done about
    /// them. Reading the table afterwards never has it, so one open can lead to one question.
    pub extensions_on_open: Option<ExtensionsOnOpen>,
}

/// What happened to the extensions a table comes with when the table was opened.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct ExtensionsOnOpen {
    /// What Settings said to do: "ask", "on" (turn them on) or "off" (leave them off).
    pub choice: ExtOnOpen,
    /// The extensions the table lists, in the table's order, each with what was chosen for it
    /// the last time.
    pub extensions: Vec<ExtOnOpenItem>,
    /// The table names a readme for itself (the question offers it to read).
    pub table_readme: bool,
    /// With "ask": there is something to ask about (an extension nothing was chosen for yet, or
    /// one whose script has changed since). Nothing was turned on yet: the window asks, and
    /// hands the answer to [`AppState::ext_answer`].
    pub ask: bool,
    /// The ones that were turned on while opening.
    pub turned_on: Vec<String>,
    /// The ones that should have been turned on and couldn't be.
    pub failed: Vec<ExtFailure>,
}

/// One of the extensions a table comes with, as the question about them shows it.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct ExtOnOpenItem {
    /// Its place among the table's extensions.
    pub index: usize,
    pub name: String,
    /// The table's line about what it does.
    pub about: Option<String>,
    /// The table says its entries can't work without it.
    pub needed: bool,
    /// Where its script is: a file, or a script's name and the one-file table it is in.
    pub path: String,
    /// The table names a readme for it.
    pub readme: bool,
    pub was: ExtWas,
}

/// What CaelBit remembers about an extension of the table that is being opened.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExtWas {
    /// Nothing was ever chosen for it.
    New,
    /// It was turned on, but its script is no longer the text it was then.
    Changed,
    /// It was turned on, and its script is the same text.
    On,
    /// It was turned off. That holds whatever its script says now.
    Off,
}

/// The two kinds of file a table can be saved as.
#[derive(Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SaveKind {
    /// A table file (`.toml`), with its extensions as files next to it.
    Table,
    /// A one-file table: the table, its extensions and its readmes in one zip.
    OneFile,
}

/// An extension that couldn't be turned on, and why.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct ExtFailure {
    pub name: String,
    pub error: String,
}

/// What turning on all of a table's extensions did.
#[derive(Serialize, Debug, Clone, PartialEq, Default)]
pub struct TurnedOn {
    /// The extensions that were off and are on now.
    pub turned_on: Vec<String>,
    /// The ones that couldn't be turned on. Each shows its error in the Extensions tab.
    pub failed: Vec<ExtFailure>,
}

/// One linked copy of an entry, as it is right now.
#[derive(Serialize, Debug)]
pub struct CopyOut {
    pub expr: String,
    pub addr: Option<u64>,
    pub value: Option<String>,
    pub error: Option<String>,
    /// holds the same bytes as the main place
    pub same: bool,
}

#[derive(Serialize, Debug)]
pub struct ValueOut {
    pub id: u64,
    pub addr: Option<u64>,
    pub value: Option<String>,
    /// The name the entry's list has for this value, when the number is on it. The table shows
    /// it where the number would be.
    pub value_name: Option<String>,
    /// For an entry with a multiplier: the number in memory, where `value` is the game's.
    pub in_memory: Option<String>,
    pub error: Option<String>,
    pub frozen: bool,
    pub copies: Vec<CopyOut>,
    /// an earlier value can be put back ("Restore previous value")
    pub restorable: bool,
}

#[derive(Serialize, Debug)]
pub struct PreviewOut {
    pub addr: Option<u64>,
    pub place: Option<String>,
    pub value: Option<String>,
    /// For an entry with a multiplier: the number in memory, where `value` is the game's.
    pub in_memory: Option<String>,
    pub error: Option<String>,
    pub copies: Vec<CopyOut>,
}

#[derive(Serialize, Debug)]
pub struct ImportOut {
    pub file: String,
    pub report: ct::ImportReport,
}

#[derive(Serialize, Debug)]
pub struct PtrRow {
    pub index: usize,
    pub base: String,
    pub offsets: Vec<String>,
    pub points_to: Option<u64>,
    pub value: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct PtrOut {
    pub total: usize,
    pub target: Option<u64>,
    pub value_type: ValueType,
    pub rows: Vec<PtrRow>,
}

#[derive(Serialize, Debug)]
pub struct ExtOut {
    pub index: usize,
    /// The script as the table lists it.
    pub file: String,
    /// Where the script is: a file's path, or a script's name and the one-file table it is in.
    pub path: String,
    /// What it is called: the name the table gives it, or its file's name without the ending.
    pub name: String,
    /// The table's line about what it does.
    pub about: Option<String>,
    /// The table says its entries can't work without it.
    pub needed: bool,
    /// The readme the table names for it, as the table file lists it; `None` when it names none.
    pub readme: Option<String>,
    /// The script is inside the table's file (a one-file table), not a file of its own.
    /// Removing the extension then takes the script out of that file at the next Save.
    pub inside: bool,
    pub enabled: bool,
    pub error: Option<String>,
    pub controls: Vec<Control>,
    pub keys: Vec<(String, String)>,
}

#[derive(Serialize, Debug)]
pub struct ModOut {
    pub name: String,
    pub base: u64,
    pub size: u64,
}

#[derive(Serialize, Debug)]
pub struct MemOut {
    pub addr: u64,
    pub bytes: Vec<u8>,
    pub ok: Vec<(usize, usize)>,
    pub module: Option<ModOut>,
}

#[derive(Serialize, Debug)]
pub struct PlaceOut {
    pub place: String,
    pub readable: bool,
}

#[derive(Serialize, Debug)]
pub struct AttachSuggestion {
    pub program: String,
    /// running copies of it
    pub pids: Vec<u32>,
    /// the program CaelBit is attached to now (a different one), if any
    pub attached_to: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct TableSuggestion {
    pub program: String,
    pub name: String,
    pub path: String,
    pub current_dirty: bool,
    pub current_empty: bool,
}

#[derive(Serialize, Debug)]
pub struct SettingsOut {
    pub ask_attach_on_open: bool,
    pub ask_open_on_attach: bool,
    /// how many programs have a remembered table
    pub remembered: usize,
    /// how often frozen values are rewritten, in milliseconds
    pub freeze_ms: u32,
    /// how often the window reads the table's values again, in milliseconds
    pub refresh_ms: u32,
    /// what to do with a table's extensions when the table is opened
    pub extensions_on_open: ExtOnOpen,
    /// the columns the table of entries shows, their order, and the widths the user dragged
    /// them to
    pub columns: ColumnSettings,
    /// whether the window stays on top of the others
    pub on_top: bool,
    /// window polarity mode ("system", "light", or "dark")
    pub theme_mode: ThemeMode,
    /// color theme identifier (built-in or user custom slug)
    pub color_theme: String,
    /// per-mode Light accent preference ("default", preset ID, or `#rrggbb`)
    pub accent_light: String,
    /// per-mode Dark accent preference ("default", preset ID, or `#rrggbb`)
    pub accent_dark: String,
    /// extra UI contrast boost flag
    pub boost_contrast: bool,
    /// modal backdrop blur flag
    pub backdrop_blur: bool,
    /// opt-in WebView GPU hardware acceleration (takes effect on restart)
    pub gpu_acceleration: bool,
    /// opt-in status-bar RAM metrics display
    pub show_ram_metrics: bool,
    /// display language preference ("system" or canonical BCP 47 tag)
    pub language: String,
    /// UI font preference ("default", "system", or sanitized font family name)
    pub ui_font: String,
    /// Monospace font preference ("default", "system", or sanitized font family name)
    pub mono_font: String,
    /// UI zoom percentage for `#main` (`50`–`250`, default `100`)
    pub zoom_percent: u16,
}

const POINTER_FILE_KIND: &str = "caelbit-pointers";

/// A name that can be a file's name on Windows: the characters a file name can't have become
/// "_". "table" when nothing is left.
pub fn file_name_for(name: &str) -> String {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    if clean.is_empty() {
        "table".into()
    } else {
        clean
    }
}

/// Read a table from its file: a table file, or a one-file table (a zip), which is told by how
/// the file starts and not by its name. Nothing is opened partly: a zip that breaks a rule gives
/// an error and nothing else.
fn load_any(path: &Path) -> R<(Table, Option<Packed>)> {
    util::validate_local_read_file(path)
        .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    if pack::is_zip(path) {
        let packed = Packed::read(path).map_err(|e| format!("{e:#}"))?;
        let table = packed.table().map_err(|e| format!("{e:#}"))?;
        Ok((table, Some(packed)))
    } else {
        table::load(path)
            .map(|t| (t, None))
            .map_err(|e| format!("{e:#}"))
    }
}

/// What is said about a script a table lists on another computer.
fn not_from_elsewhere(file: &str) -> String {
    format!("The table lists a script on another computer: {file}. CaelBit only reads scripts from this PC, or from next to a table you opened yourself. Copy the script into the table's folder and add it from there.")
}

/// The slot for one of the table's extension lines: where its script is read from, and how the
/// extension is shown.
fn new_slot(ts: &TableState, r: &ExtensionRef) -> ExtSlot {
    let source = match (&ts.packed, &ts.path) {
        (Some(_), Some(zip)) => ScriptSource::Packed {
            zip: zip.clone(),
            inner: pack::inner_path(&r.file).unwrap_or_else(|_| r.file.clone()),
        },
        _ if leads_elsewhere(&r.file) => ScriptSource::Elsewhere(r.file.clone()),
        _ => ScriptSource::File(ts.ext_path(&r.file)),
    };
    ExtSlot {
        file: r.file.clone(),
        source,
        name: r.shown_name(),
        about: r.about.clone().filter(|a| !a.trim().is_empty()),
        needed: r.needed,
        readme: r.readme_file().map(str::to_string),
        ext: None,
        error: None,
    }
}

/// A readme, as the window shows it: read into pieces, or a sentence that says why it can't be.
#[derive(Serialize, Debug)]
pub struct ReadmeOut {
    /// Whose readme it is: the table's name, or the extension's.
    pub title: String,
    /// The file, as the table lists it.
    pub file: String,
    /// The pieces the window draws. Empty when there is a `problem`.
    pub blocks: Vec<Block>,
    /// Why the readme can't be shown: the file isn't there, isn't a readme, is too big.
    pub problem: Option<String>,
}

/// Where a readme the table lists is, inside the table's folder (or inside a one-file table),
/// with "/" between folders. A readme is a Markdown file in the table's folder, or in a folder
/// inside it: a line that leads anywhere else is not followed, on this PC or to another one,
/// and neither is one that names another kind of file. The error is a sentence.
fn readme_path(file: &str) -> R<String> {
    let inner = pack::inner_path(file).map_err(|why| format!("The table lists the readme \"{file}\", which {why}. A readme has to be in the table's folder."))?;
    // (a name that is nothing but the ending is no file to show either, and a one-file table
    // couldn't hold it)
    let name = inner.rsplit('/').next().unwrap_or(&inner).to_lowercase();
    if !name.ends_with(".md") || name == ".md" {
        return Err(format!(
            "The table lists the readme \"{file}\", which is not a Markdown file (.md)."
        ));
    }
    Ok(inner)
}

/// A readme's place on disk, for a table that is a file of its own.
fn readme_on_disk(dir: &Path, inner: &str) -> PathBuf {
    inner
        .split('/')
        .fold(dir.to_path_buf(), |p, part| p.join(part))
}

/// Where a readme the table lists is to be read from. This is found out with the table locked;
/// the reading itself comes after, without the lock, so a slow disk holds nothing else up.
enum ReadmeFrom {
    /// Out of the one-file table that is open: the file's bytes, as they were read with the table.
    Inside(Vec<u8>),
    /// A file in the table's folder, as it is at the moment it is read.
    OnDisk { path: PathBuf, folder: PathBuf },
}

fn readme_too_big(file: &str, bytes: u64) -> String {
    format!(
        "The readme \"{file}\" is too big to show: it is {} KB, and a readme can be up to {} KB.",
        bytes.div_ceil(1024),
        readme::MAX_BYTES / 1024
    )
}

/// Where the text of a readme the table lists comes from: the one-file table as it was opened,
/// or the table's folder. Nothing on disk is touched here. The error is a sentence for the window.
fn readme_from(ts: &TableState, file: &str) -> R<ReadmeFrom> {
    let inner = readme_path(file)?;
    match (&ts.packed, ts.dir()) {
        (Some(packed), _) => match packed.find(&inner).map(|at| &packed.files[at].1) {
            // (its size is looked at before it is copied out of the table's files)
            Some(bytes) if bytes.len() > readme::MAX_BYTES => Err(readme_too_big(file, bytes.len() as u64)),
            Some(bytes) => Ok(ReadmeFrom::Inside(bytes.clone())),
            None => Err(format!("The table lists the readme \"{file}\", but that file isn't in the table's file.")),
        },
        (None, Some(folder)) => Ok(ReadmeFrom::OnDisk { path: readme_on_disk(&folder, &inner), folder }),
        (None, None) => Err(format!("The table lists the readme \"{file}\", but the table has no file yet, so there is no folder to look in.")),
    }
}

/// A readme's bytes, from where they are, when there aren't too many of them.
fn readme_bytes(from: ReadmeFrom, file: &str) -> R<Vec<u8>> {
    let bytes = match from {
        ReadmeFrom::Inside(bytes) => bytes,
        ReadmeFrom::OnDisk { path, folder } => {
            let raw_str = path.to_string_lossy();
            if raw_str.trim().is_empty()
                || raw_str.contains('\0')
                || util::is_unc_or_device_path_str(&raw_str)
                || util::has_ntfs_ads_colon(&path)
                || util::has_windows_reserved_component(&path)
                || util::symlink_targets_unc(&path)
            {
                return Err(format!(
                    "Couldn't read the readme {}: blocked path.",
                    path.display()
                ));
            }
            if util::has_relative_symlink_component(&folder, &path) {
                return Err(format!(
                    "Couldn't read the readme {}: symbolic links inside the table's folder are not allowed.",
                    path.display()
                ));
            }
            match std::fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(format!(
                        "The table lists the readme \"{file}\", but there is no such file in the table's folder ({}).",
                        folder.display()
                    ));
                }
                Err(e) => {
                    return Err(format!("Couldn't read the readme {}: {e}", path.display()));
                }
                Ok(meta) => {
                    if util::is_symlink_or_reparse_path(&path, &meta) {
                        return Err(format!(
                            "Couldn't read the readme {}: symbolic links are not allowed.",
                            path.display()
                        ));
                    }
                    if !meta.file_type().is_file() {
                        return Err(format!(
                            "The table lists the readme \"{file}\", but there is no such file in the table's folder ({}).",
                            folder.display()
                        ));
                    }
                    if meta.len() > readme::MAX_BYTES as u64 {
                        return Err(readme_too_big(file, meta.len()));
                    }
                }
            }
            let canon_folder = util::canonical_local_path(&folder).map_err(|_| {
                format!(
                    "Couldn't read the readme {}: blocked folder path.",
                    path.display()
                )
            })?;
            let canon_file = util::validate_local_read_file(&path)
                .map_err(|e| format!("Couldn't read the readme {}: {e}", path.display()))?;
            if !canon_file.starts_with(&canon_folder) {
                return Err(format!(
                    "Couldn't read the readme {}: path resolves outside the table's folder.",
                    path.display()
                ));
            }
            let opened = util::open_verified_local_file(&path)
                .map_err(|e| format!("Couldn't read the readme {}: {e}", path.display()))?;
            if let Ok(meta) = opened.metadata() {
                if meta.len() > readme::MAX_BYTES as u64 {
                    return Err(readme_too_big(file, meta.len()));
                }
            }
            let mut buf = Vec::new();
            opened
                .take((readme::MAX_BYTES + 1) as u64)
                .read_to_end(&mut buf)
                .map_err(|e| format!("Couldn't read the readme {}: {e}", path.display()))?;
            buf
        }
    };
    if bytes.len() > readme::MAX_BYTES {
        return Err(readme_too_big(file, bytes.len() as u64));
    }
    Ok(bytes)
}

/// A readme's text: its bytes when they are text.
fn readme_text(from: ReadmeFrom, file: &str) -> R<String> {
    let text = String::from_utf8(readme_bytes(from, file)?)
        .map_err(|_| format!("The readme \"{file}\" isn't text."))?;
    // (some editors put a mark at the start of a text file; it is not part of the readme)
    Ok(text
        .strip_prefix('\u{feff}')
        .map(str::to_string)
        .unwrap_or(text))
}

/// "a", "a and b", "a, b and c".
fn listed(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

const NOTHING_SAVED: &str = "Nothing was saved.";

/// Save a table that is a file of its own: the table is written to `path`, and its extensions
/// stay the files they are. Saved into another folder, a script is listed by its whole path from
/// then on. A readme can't be: it has to be in the table's folder. So the readmes the table lists
/// are copied to the new folder, at the paths the table lists them by. A file that is already
/// there is left as it is, and a readme that can't be copied doesn't stop the save: what is
/// said about the save says which one stayed behind.
fn save_table_file(ts: &mut TableState, exts: &mut [ExtSlot], path: &Path) -> R<String> {
    let mut t = ts.table.clone();
    // keep extension paths working when the table moves: relative to the new folder when possible
    let new_dir = path.parent().map(Path::to_path_buf);
    for r in t.extensions.iter_mut() {
        let abs = ts.ext_path(&r.file);
        r.file = match new_dir.as_ref().and_then(|d| abs.strip_prefix(d).ok()) {
            Some(rel) => rel.to_string_lossy().replace('\\', "/"),
            None => abs.to_string_lossy().into_owned(),
        };
    }
    table::save(path, &t).map_err(|e| format!("{e:#}"))?;
    let mut what = String::new();
    if let (Some(old), Some(new)) = (ts.dir(), new_dir.as_ref()) {
        if old != *new {
            let (mut copied, mut stayed, mut seen) = (0u64, Vec::new(), Vec::<String>::new());
            for file in t
                .readme_file()
                .into_iter()
                .chain(t.extensions.iter().filter_map(|r| r.readme_file()))
            {
                // (a line that names no readme has nothing to take along; each file once)
                let Ok(inner) = readme_path(file) else {
                    continue;
                };
                if seen.iter().any(|s| s.eq_ignore_ascii_case(&inner)) {
                    continue;
                }
                seen.push(inner.clone());
                let (from, to) = (readme_on_disk(&old, &inner), readme_on_disk(new, &inner));
                if to.exists() {
                    continue;
                }
                let done = if from.is_file() {
                    to.parent()
                        .map_or(Ok(()), std::fs::create_dir_all)
                        .and_then(|_| std::fs::copy(&from, &to).map(|_| ()))
                        .map_err(|e| e.to_string())
                } else {
                    Err(format!("it isn't in {}", old.display()))
                };
                match done {
                    Ok(()) => copied += 1,
                    Err(why) => stayed.push(format!("\"{file}\" ({why})")),
                }
            }
            if copied > 0 {
                what += &format!(", and {} next to it", plural(copied, "readme"));
            }
            if !stayed.is_empty() {
                what += &format!(". Couldn't copy the readme {}", stayed.join(", "));
            }
        }
    }
    // the slots keep where their scripts are; the names they are listed under may have changed
    for (slot, r) in exts.iter_mut().zip(&t.extensions) {
        slot.file = r.file.clone();
    }
    ts.table = t;
    Ok(what)
}

/// Pack a table that is a file of its own (or has no file yet) into a one-file table at `path`:
/// the table, every script it lists, and every readme it lists. Nothing else in the folder goes
/// in. From then on the one file is the table CaelBit works with.
fn pack_into(ts: &mut TableState, exts: &mut [ExtSlot], path: &Path) -> R<String> {
    let mut t = ts.table.clone();
    let table_file = match &ts.path {
        Some(p) => format!(
            "{}.toml",
            p.file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "table".into())
        ),
        None => format!("{}.toml", file_name_for(&t.name)),
    };
    let mut packed = Packed {
        top: String::new(),
        table_file: table_file.clone(),
        files: Vec::new(),
    };
    // what is inside already: each path, and the file it came from
    let mut inside: Vec<(String, String)> =
        vec![(table_file.clone(), "the table itself".to_string())];
    for r in t.extensions.iter_mut() {
        if leads_elsewhere(&r.file) {
            return Err(format!("{} {NOTHING_SAVED}", not_from_elsewhere(&r.file)));
        }
        let src = ts.ext_path(&r.file);
        // a script the table lists from outside its folder goes in under its file name
        let inner = match pack::inner_path(&r.file) {
            Ok(inner) => inner,
            Err(_) => src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| r.file.clone()),
        };
        if let Some((_, other)) = inside.iter().find(|(i, _)| i.eq_ignore_ascii_case(&inner)) {
            return Err(format!("Two of the table's files would have the same name, \"{inner}\", inside the one file: {other} and {}. Give one of them another file name, then save again. {NOTHING_SAVED}", src.display()));
        }
        let mut f = util::open_verified_local_file(&src).map_err(|e| {
            format!(
                "Couldn't read the script {}: {e}. {NOTHING_SAVED}",
                src.display()
            )
        })?;
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes).map_err(|e| {
            format!(
                "Couldn't read the script {}: {e}. {NOTHING_SAVED}",
                src.display()
            )
        })?;
        if std::str::from_utf8(&bytes).is_err() {
            return Err(format!(
                "The script {} isn't text. {NOTHING_SAVED}",
                src.display()
            ));
        }
        packed
            .set(&inner, bytes)
            .map_err(|e| format!("{e:#} {NOTHING_SAVED}"))?;
        inside.push((inner.clone(), src.display().to_string()));
        r.file = inner;
    }
    // The readmes the table lists, its own and each extension's, at the paths it lists them by
    // (a file that is listed more than once goes in once). A listed readme that can't go in
    // stops the packing: what is handed out should hold what its table says it holds.
    let mut readmes = 0;
    let lines =
        std::iter::once(&mut t.readme).chain(t.extensions.iter_mut().map(|r| &mut r.readme));
    for line in lines {
        let Some(file) = line
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let inner = readme_path(&file).map_err(|why| format!("{why} {NOTHING_SAVED}"))?;
        if packed.find(&inner).is_none() {
            let folder = match ts.dir() {
                Some(dir) => dir,
                None => return Err(format!("The table lists the readme \"{file}\", but the table has no file yet, so there is no folder to look in. Save it as a table file next to its readme first. {NOTHING_SAVED}")),
            };
            let src = readme_on_disk(&folder, &inner);
            // (whoever gets the file should be able to read what it holds: a readme that CaelBit
            // couldn't show, because it is too big or isn't text, doesn't go in)
            let bytes = readme_bytes(ReadmeFrom::OnDisk { path: src, folder }, &file)
                .map_err(|why| format!("{why} {NOTHING_SAVED}"))?;
            if std::str::from_utf8(&bytes).is_err() {
                return Err(format!("The readme \"{file}\" isn't text. {NOTHING_SAVED}"));
            }
            packed
                .set(&inner, bytes)
                .map_err(|e| format!("{e:#} {NOTHING_SAVED}"))?;
            readmes += 1;
        }
        // (inside the file it is listed by the one name it has in there)
        *line = Some(inner);
    }
    let text = table::to_toml(&t).map_err(|e| format!("{e:#}"))?;
    packed.files.insert(0, (table_file, text.into_bytes()));
    packed
        .write(path)
        .map_err(|e| format!("{e:#} {NOTHING_SAVED}"))?;
    // the scripts that are running stay on; from now on they belong to the one file
    for (slot, r) in exts.iter_mut().zip(&t.extensions) {
        slot.file = r.file.clone();
        slot.readme = r.readme_file().map(str::to_string);
        slot.source = ScriptSource::Packed {
            zip: path.to_path_buf(),
            inner: r.file.clone(),
        };
    }
    let mut holds = vec!["the table".to_string()];
    if !t.extensions.is_empty() {
        holds.push(plural(t.extensions.len() as u64, "extension"));
    }
    if readmes > 0 {
        holds.push(plural(readmes, "readme"));
    }
    let what = format!(": {} in one file", listed(&holds));
    ts.table = t;
    ts.packed = Some(packed);
    Ok(what)
}

/// What a one-file table's file holds, as the starting point for saving it. That is the file as
/// it is on disk now, when it still is this table's: a one-file table that has every script the
/// table uses from inside it. Scripts and text in the file are not CaelBit's to change, so what
/// something else changed there since the table was opened stays changed, the way the scripts
/// next to a table file are left alone when that table is saved. When the file is gone, or is
/// no longer this table's, it is what was read when the table was opened.
fn file_now(ts: &TableState, exts: &[ExtSlot]) -> R<Packed> {
    let read = ts
        .packed
        .clone()
        .ok_or("This table is not a one-file table.")?;
    let on_disk = ts
        .path
        .as_deref()
        .filter(|p| util::validate_local_read_file(p).is_ok())
        .filter(|p| pack::is_zip(p))
        .and_then(|p| Packed::read(p).ok());
    Ok(match on_disk {
        Some(now)
            if exts.iter().all(|s| {
                !matches!(s.source, ScriptSource::Packed { .. }) || now.find(&s.file).is_some()
            }) =>
        {
            now
        }
        _ => read,
    })
}

/// Write a one-file table again, whole: over its own file, or as another file. CaelBit writes
/// the table; a script that was added goes in, one that was removed is left out, and everything
/// else in the file is kept as it is.
fn save_one_file(ts: &mut TableState, exts: &mut [ExtSlot], path: &Path) -> R<String> {
    let mut packed = file_now(ts, exts)?;
    for gone in &ts.packed_removed {
        packed.remove(gone);
    }
    // scripts added since the file was read are copied in now, under their file names
    for slot in exts.iter() {
        if let ScriptSource::File(src) = &slot.source {
            let mut f = util::open_verified_local_file(src).map_err(|e| {
                format!(
                    "Couldn't read the script {}: {e}. {NOTHING_SAVED}",
                    src.display()
                )
            })?;
            let mut bytes = Vec::new();
            f.read_to_end(&mut bytes).map_err(|e| {
                format!(
                    "Couldn't read the script {}: {e}. {NOTHING_SAVED}",
                    src.display()
                )
            })?;
            if std::str::from_utf8(&bytes).is_err() {
                return Err(format!(
                    "The script {} isn't text. {NOTHING_SAVED}",
                    src.display()
                ));
            }
            packed
                .set(&slot.file, bytes)
                .map_err(|e| format!("{e:#} {NOTHING_SAVED}"))?;
        }
    }
    let text = table::to_toml(&ts.table).map_err(|e| format!("{e:#}"))?;
    let table_file = packed.table_file.clone();
    packed
        .set(&table_file, text.into_bytes())
        .map_err(|e| format!("{e:#}"))?;
    packed
        .write(path)
        .map_err(|e| format!("{e:#} {NOTHING_SAVED}"))?;
    for slot in exts.iter_mut() {
        slot.source = ScriptSource::Packed {
            zip: path.to_path_buf(),
            inner: pack::inner_path(&slot.file).unwrap_or_else(|_| slot.file.clone()),
        };
    }
    ts.packed = Some(packed);
    ts.packed_removed.clear();
    Ok(String::new())
}

/// Unpack a one-file table: the table goes to `path`, and its scripts and text files next to it
/// at their paths. If any file that would be written is already there, nothing is written.
/// From then on the unpacked table is the one CaelBit works with.
fn unpack_into(ts: &mut TableState, exts: &mut [ExtSlot], path: &Path) -> R<String> {
    let mut packed = file_now(ts, exts)?;
    for gone in &ts.packed_removed {
        packed.remove(gone);
    }
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let place = |inner: &str| inner.split('/').fold(dir.clone(), |p, part| p.join(part));
    let mut writes: Vec<(PathBuf, Vec<u8>)> = packed
        .files
        .iter()
        .filter(|(inner, _)| *inner != packed.table_file)
        .map(|(inner, bytes)| (place(inner), bytes.clone()))
        .collect();
    // scripts added since the file was read go next to the table as well
    for slot in exts.iter() {
        if let ScriptSource::File(src) = &slot.source {
            let mut f = util::open_verified_local_file(src).map_err(|e| {
                format!(
                    "Couldn't read the script {}: {e}. {NOTHING_SAVED}",
                    src.display()
                )
            })?;
            let mut bytes = Vec::new();
            f.read_to_end(&mut bytes).map_err(|e| {
                format!(
                    "Couldn't read the script {}: {e}. {NOTHING_SAVED}",
                    src.display()
                )
            })?;
            writes.push((
                place(&pack::inner_path(&slot.file).unwrap_or_else(|_| slot.file.clone())),
                bytes,
            ));
        }
    }
    let there: Vec<String> = std::iter::once(path)
        .chain(writes.iter().map(|(p, _)| p.as_path()))
        .filter(|p| p.exists())
        .map(|p| p.display().to_string())
        .collect();
    if !there.is_empty() {
        let shown = there.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
        let more = if there.len() > 5 {
            format!(" and {} more", there.len() - 5)
        } else {
            String::new()
        };
        return Err(format!(
            "Nothing was written: {shown}{more} {} already there. Unpacking a one-file table never writes over a file. Choose an empty folder for it.",
            if there.len() == 1 { "is" } else { "are" }
        ));
    }
    // If a file can't be written, the ones written before it are taken away again: a folder
    // that holds half a table would be in the way of the next try.
    let mut written: Vec<&Path> = Vec::new();
    let mut failed = None;
    for (file, bytes) in &writes {
        let made = match file.parent() {
            Some(parent) => std::fs::create_dir_all(parent)
                .map_err(|e| format!("Couldn't make the folder {}: {e}", parent.display())),
            None => Ok(()),
        };
        match made.and_then(|_| {
            std::fs::write(file, bytes)
                .map_err(|e| format!("Couldn't write {}: {e}", file.display()))
        }) {
            Ok(()) => written.push(file),
            Err(why) => {
                failed = Some(why);
                break;
            }
        }
    }
    if failed.is_none() {
        failed = table::save(path, &ts.table)
            .map_err(|e| format!("{e:#}"))
            .err();
    }
    if let Some(why) = failed {
        for file in written {
            let _ = std::fs::remove_file(file);
        }
        return Err(format!(
            "{why}. The table was not unpacked: what had been written was taken away again."
        ));
    }
    for slot in exts.iter_mut() {
        slot.source = ScriptSource::File(place(
            &pack::inner_path(&slot.file).unwrap_or_else(|_| slot.file.clone()),
        ));
    }
    ts.packed = None;
    ts.packed_removed.clear();
    Ok(match writes.len() {
        0 => String::new(),
        n => format!(", and {} next to it", plural(n as u64, "file")),
    })
}

/// The saved pointer results file (JSON).
#[derive(Serialize, serde::Deserialize)]
struct PointerFile {
    kind: String,
    format: u32,
    process: Option<String>,
    target: Option<u64>,
    value_type: ValueType,
    paths: Vec<pointer::PointerPath>,
}

/// Programs that can be chosen.
pub fn list_processes() -> Vec<ProcessInfo> {
    process::list_processes()
}

impl AppState {
    // ------------------------------------------------------------ program

    pub fn attach(&self, pid: u32) -> R<AttachInfo> {
        let name = process::list_processes()
            .into_iter()
            .find(|p| p.pid == pid)
            .map(|p| p.name)
            .unwrap_or_else(|| format!("pid {pid}"));
        let proc = process::open_process(pid).map_err(|e| format!("{e:#}"))?;
        Ok(self.attach_program(proc, &name))
    }

    /// Start working with a program that is already open (`attach` opens it by its number first).
    pub fn attach_program(&self, proc: Proc, name: &str) -> AttachInfo {
        self.detach(None);
        let (modules, engine) = {
            let mut ctx = self.host.addr.lock().unwrap();
            ctx.clear_symbols();
            ctx.refresh(proc.as_ref());
            (
                ctx.modules.len(),
                engine::detect(&ctx.modules).map(|e| e.label().to_string()),
            )
        };
        let pid = proc.pid();
        let info = AttachInfo {
            pid,
            name: name.to_string(),
            bits: if proc.pointer_size() == 4 { 32 } else { 64 },
            modules,
            engine,
        };
        *self.host.proc.write().unwrap() = Some(proc);
        *self.info.lock().unwrap() = Some(info.clone());
        let engine = info
            .engine
            .as_ref()
            .map(|e| format!(". Game engine: {e}"))
            .unwrap_or_default();
        self.log(
            "info",
            &format!("Attached to {name} (pid {pid}, {}-bit){engine}", info.bits),
        );
        for slot in self.exts.lock().unwrap().iter_mut() {
            if let Some(ext) = slot.ext.as_mut() {
                if let Err(e) = ext.attached() {
                    self.host.log(&ext.name, "error", &format!("{e:#}"));
                }
            }
        }
        info
    }

    pub fn status(&self) -> StatusOut {
        let log_seq = self.host.log.lock().unwrap().last_seq();
        let (scan_count, scan_passes, scan_can_undo) = match self.scan.lock().unwrap().as_ref() {
            Some(s) => (Some(s.count()), s.passes, s.can_undo()),
            None => (None, 0, false),
        };
        let (table_dirty, table_name, table_version) = {
            let ts = self.table.lock().unwrap();
            (ts.dirty, ts.table.name.clone(), ts.table.version)
        };
        // one lock at a time: temporaries in the struct below would live until its end
        let (pointer_count, pointer_dirty) = {
            let p = self.pointers.lock().unwrap();
            (p.paths.len(), p.unsaved())
        };
        let attached = self.info.lock().unwrap().clone();
        let scan_busy = *self.scan_busy.lock().unwrap();
        StatusOut {
            attached,
            job: self.job_out(),
            log_seq,
            table_dirty,
            table_name,
            table_version,
            scan_count,
            scan_passes,
            scan_busy,
            scan_can_undo,
            pointer_count,
            pointer_dirty,
            external_rev: self.external_rev(),
            tables_opened: self.tables_opened(),
        }
    }

    /// Wait until the current job (scan or pointer scan) is done. For tests and scripts.
    pub fn wait_job(&self, timeout: Duration) -> Option<JobOut> {
        let start = Instant::now();
        loop {
            let j = self.job_out();
            match &j {
                Some(job) if job.running => {}
                _ => return j,
            }
            if start.elapsed() > timeout {
                return j;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    // ------------------------------------------------------------ scanning

    pub fn scan_start(
        self: &Arc<Self>,
        first: bool,
        options: ScanOptions,
        kind: ScanKind,
    ) -> R<()> {
        let proc = self.require_proc()?;
        if first && !kind.allowed_first() {
            return Err("That scan type needs an earlier scan to compare with.".into());
        }
        if !first && self.scan.lock().unwrap().is_none() {
            return Err("Do a first scan before a next scan".into());
        }
        let progress = self.start_job("scan")?;
        *self.scan_busy.lock().unwrap() = true;
        let st = Arc::clone(self);
        let pid = proc.pid();
        std::thread::spawn(move || {
            // Keep the results only if we're still attached to the same program. Checking while
            // holding the scan lock is safe because `detach` clears the program before the scan.
            let store = |s: ScanSession| -> bool {
                let mut g = st.scan.lock().unwrap();
                if st.proc().map(|p| p.pid()) == Some(pid) {
                    *g = Some(s);
                    true
                } else {
                    false
                }
            };
            const GONE: &str = "The program closed (or CaelBit detached) during the scan.";
            let result = if first {
                match guarded(|| ScanSession::first(proc.as_ref(), options, &kind, &progress)) {
                    Ok(s) => {
                        let n = s.count();
                        if store(s) {
                            Ok(plural(n, "result"))
                        } else {
                            Err(GONE.to_string())
                        }
                    }
                    Err(e) => Err(e),
                }
            } else {
                let taken = st.scan.lock().unwrap().take();
                match taken {
                    None => Err("No scan to continue".to_string()),
                    Some(mut s) => {
                        // (the results stay as they were until a scan is through)
                        let r = guarded(|| s.next(proc.as_ref(), &kind, &progress));
                        let n = s.count();
                        if store(s) {
                            r.map(|_| plural(n, "result"))
                        } else {
                            Err(GONE.to_string())
                        }
                    }
                }
            };
            *st.scan_busy.lock().unwrap() = false;
            st.finish_job(result);
        });
        Ok(())
    }

    /// Bring back the results from before the last next scan.
    pub fn scan_undo(&self) -> R<String> {
        if *self.scan_busy.lock().unwrap() {
            return Err("Wait for the scan to finish (or cancel it)".into());
        }
        let mut g = self.scan.lock().unwrap();
        let s = g.as_mut().ok_or("There's no scan to undo")?;
        s.undo().map_err(|e| e.to_string())?;
        Ok(plural(s.count(), "result"))
    }

    pub fn scan_reset(&self) -> R<()> {
        if *self.scan_busy.lock().unwrap() {
            return Err("Wait for the scan to finish (or cancel it)".into());
        }
        *self.scan.lock().unwrap() = None;
        Ok(())
    }

    pub fn job_cancel(&self) {
        if let Some(j) = self.job.lock().unwrap().as_ref() {
            j.progress.request_cancel();
        }
    }

    pub fn scan_results(&self, start: u64, count: usize) -> ResultsOut {
        let g = self.scan.lock().unwrap();
        let Some(s) = g.as_ref() else {
            return ResultsOut {
                total: 0,
                value_type: None,
                rows: Vec::new(),
            };
        };
        let vt = s.opts.value_type;
        let rows = s.rows(start, count.min(2000));
        let proc = self.proc();
        let mods = self.host.addr.lock().unwrap().modules.clone();
        let out = rows
            .into_iter()
            .map(|r| {
                let value = proc
                    .as_ref()
                    .and_then(|p| process::read_vec(p.as_ref(), r.addr, r.prev.len()))
                    .map(|b| value::decode(vt, &b, false));
                ResultRow {
                    addr: r.addr,
                    place: describe_address(&mods, r.addr),
                    value,
                    prev: value::decode(vt, &r.prev, false),
                }
            })
            .collect();
        ResultsOut {
            total: s.count(),
            value_type: Some(vt),
            rows: out,
        }
    }

    pub fn write_address(&self, addr: u64, value_type: ValueType, text: &str) -> R<()> {
        let proc = self.require_proc()?;
        let bytes = value::encode(value_type, text).map_err(e2s)?;
        if proc.write(addr, &bytes) {
            Ok(())
        } else {
            Err(format!("Couldn't write to 0x{addr:X}"))
        }
    }

    // ------------------------------------------------------------ table

    pub fn table_get(&self) -> TableOut {
        let ts = self.table.lock().unwrap();
        TableOut {
            name: ts.table.name.clone(),
            version: ts.table.version,
            process: ts.table.process.clone(),
            notes: ts.table.notes.clone(),
            readme: ts.table.readme_file().map(str::to_string),
            path: ts.path.as_ref().map(|p| p.display().to_string()),
            dirty: ts.dirty,
            lists: ts.table.lists.clone(),
            entries: ts
                .rows
                .iter()
                .zip(&ts.table.entries)
                .map(|(r, e)| EntryOut {
                    id: r.id,
                    entry: e.clone(),
                    frozen: r.frozen.is_some(),
                })
                .collect(),
            extensions_on_open: None,
        }
    }

    /// Give the table a list of names for values that entries can share, or replace what the list
    /// of that name holds. With nothing in `values` the list is taken away. An entry uses the list
    /// by naming it (`list`).
    pub fn table_set_list(&self, name: &str, values: ValueNames) -> R<()> {
        if name.trim().is_empty() {
            return Err("Give the list a name".into());
        }
        let mut ts = self.table.lock().unwrap();
        ts.table.set_list(name, values);
        ts.dirty = true;
        Ok(())
    }

    /// Read an entry's main place and its copies.
    fn read_with_copies(
        &self,
        proc: &dyn MemoryAccess,
        e: &Entry,
    ) -> (Option<u64>, Result<Vec<u8>, String>, Vec<CopyOut>) {
        let places = self.resolve_places(proc, e);
        let len = e.byte_len();
        let read = |a: u64| {
            let mut b = vec![0u8; len];
            if proc.read(a, &mut b) {
                Ok(b)
            } else {
                Err(unreadable(a))
            }
        };
        let (addr, main) = match &places.main {
            Ok(a) => (Some(*a), read(*a)),
            Err(err) => (None, Err(err.clone())),
        };
        let copies = places
            .copies
            .into_iter()
            .map(|(expr, r)| match r {
                Ok(a) => match read(a) {
                    Ok(b) => CopyOut {
                        same: main.as_ref().map(|m| *m == b).unwrap_or(false),
                        value: Some(e.shown(&b)),
                        expr,
                        addr: Some(a),
                        error: None,
                    },
                    Err(err) => CopyOut {
                        expr,
                        addr: Some(a),
                        value: None,
                        error: Some(err),
                        same: false,
                    },
                },
                Err(err) => CopyOut {
                    expr,
                    addr: None,
                    value: None,
                    error: Some(err),
                    same: false,
                },
            })
            .collect();
        (addr, main, copies)
    }

    pub fn table_values(&self) -> Vec<ValueOut> {
        let items: Vec<(u64, Entry, bool)> = {
            let ts = self.table.lock().unwrap();
            ts.rows
                .iter()
                .zip(&ts.table.entries)
                .map(|(r, e)| (r.id, e.clone(), r.frozen.is_some()))
                .collect()
        };
        let Some(proc) = self.proc() else {
            return items
                .into_iter()
                .map(|(id, _, frozen)| ValueOut {
                    id,
                    addr: None,
                    value: None,
                    value_name: None,
                    in_memory: None,
                    error: None,
                    frozen,
                    copies: Vec::new(),
                    restorable: false,
                })
                .collect();
        };
        // read everything first; what was read gets its names afterwards, with the table's lists at hand
        let read: Vec<_> = items
            .into_iter()
            .map(|(id, e, frozen)| {
                let restorable = self.restorable(id);
                let (addr, bytes, copies) = self.read_with_copies(proc.as_ref(), &e);
                (id, e, frozen, restorable, addr, bytes, copies)
            })
            .collect();
        let ts = self.table.lock().unwrap();
        read.into_iter()
            .map(
                |(id, e, frozen, restorable, addr, bytes, copies)| match bytes {
                    Ok(b) => {
                        let value_name = ts.table.value_name(&e, &b).map(str::to_string);
                        ValueOut {
                            id,
                            addr,
                            value: Some(e.shown(&b)),
                            value_name,
                            in_memory: e.in_memory(&b),
                            error: None,
                            frozen,
                            copies,
                            restorable,
                        }
                    }
                    Err(err) => ValueOut {
                        id,
                        addr,
                        value: None,
                        value_name: None,
                        in_memory: None,
                        error: Some(err),
                        frozen,
                        copies,
                        restorable,
                    },
                },
            )
            .collect()
    }

    /// Change several entries (and their copies) at once. The result says if some places failed,
    /// and gives the change id for undo.
    pub fn entries_set_value(&self, ids: &[u64], text: &str) -> R<WriteOut> {
        self.set_values(ids, text)
    }

    /// A row was picked from an entry's list of names for its values: write that row's number to
    /// the entries (and their copies). The number is read the way the list has it, whatever the
    /// names are and whether or not an entry is shown in hex.
    pub fn entries_set_number(&self, ids: &[u64], number: &str) -> R<WriteOut> {
        self.set_numbers(ids, number)
    }

    /// Freeze or unfreeze several entries at once. `Ok(Some(text))`: some didn't work.
    pub fn entries_freeze(&self, ids: &[u64], on: bool) -> R<Option<String>> {
        self.set_freeze_many(ids, on)
    }

    /// Add several scan results as ONE entry: the first address is read, all are written together.
    pub fn entry_add_linked(
        &self,
        addrs: &[u64],
        value_type: ValueType,
        name: Option<&str>,
    ) -> R<u64> {
        let (first, rest) = addrs.split_first().ok_or("Select the addresses to add")?;
        let mods = self.host.addr.lock().unwrap().modules.clone();
        let mut e = Entry::new(
            name.unwrap_or("New entry"),
            value_type,
            &describe_address(&mods, *first),
        );
        e.copies = rest
            .iter()
            .filter(|a| *a != first)
            .map(|a| describe_address(&mods, *a))
            .collect();
        if !value_type.is_numeric() {
            e.length = self
                .scan
                .lock()
                .unwrap()
                .as_ref()
                .map(|s| s.value_size() as u32);
        }
        Ok(self.table.lock().unwrap().push(e))
    }

    pub fn entry_add(&self, entry: Entry) -> u64 {
        self.table.lock().unwrap().push(entry)
    }

    /// Add an address from the scan results. Uses "module+offset" when it's inside a program file,
    /// so the entry keeps working after the program restarts.
    pub fn entry_add_address(
        &self,
        addr: u64,
        value_type: ValueType,
        name: Option<&str>,
        length: Option<u32>,
    ) -> u64 {
        let place = describe_address(&self.host.addr.lock().unwrap().modules, addr);
        let mut e = Entry::new(name.unwrap_or("New entry"), value_type, &place);
        e.length = length;
        if e.length.is_none() && !value_type.is_numeric() {
            // text / byte results: use the length that was searched for
            e.length = self
                .scan
                .lock()
                .unwrap()
                .as_ref()
                .map(|s| s.value_size() as u32);
        }
        self.table.lock().unwrap().push(e)
    }

    pub fn entry_update(&self, id: u64, mut entry: Entry) -> R<()> {
        entry.tidy();
        let mut ts = self.table.lock().unwrap();
        let i = ts.index_of(id).ok_or("That entry no longer exists")?;
        let old = &ts.table.entries[i];
        let moved = old.value_type != entry.value_type
            || old.byte_len() != entry.byte_len()
            || old.address != entry.address
            || old.pattern != entry.pattern
            || old.offsets != entry.offsets;
        ts.table.entries[i] = entry;
        if moved {
            // the frozen bytes belong to the old place/type
            ts.rows[i].frozen = None;
        }
        ts.dirty = true;
        Ok(())
    }

    pub fn entry_delete(&self, ids: &[u64]) {
        let mut ts = self.table.lock().unwrap();
        let mut i = 0;
        while i < ts.rows.len() {
            if ids.contains(&ts.rows[i].id) {
                ts.rows.remove(i);
                ts.table.entries.remove(i);
            } else {
                i += 1;
            }
        }
        ts.dirty = true;
    }

    pub fn entry_move(&self, id: u64, delta: i64) -> R<()> {
        let mut ts = self.table.lock().unwrap();
        let i = ts.index_of(id).ok_or("That entry no longer exists")?;
        let j = (i as i64 + delta).clamp(0, ts.rows.len() as i64 - 1) as usize;
        if i != j {
            let r = ts.rows.remove(i);
            ts.rows.insert(j, r);
            let e = ts.table.entries.remove(i);
            ts.table.entries.insert(j, e);
            ts.dirty = true;
        }
        Ok(())
    }

    pub fn entry_preview(&self, entry: &Entry) -> PreviewOut {
        let Some(proc) = self.proc() else {
            return PreviewOut {
                addr: None,
                place: None,
                value: None,
                in_memory: None,
                error: Some("Not attached to a program".into()),
                copies: Vec::new(),
            };
        };
        let (addr, val, copies) = self.read_with_copies(proc.as_ref(), entry);
        let place = addr.map(|a| describe_address(&self.host.addr.lock().unwrap().modules, a));
        match val {
            Ok(b) => PreviewOut {
                addr,
                place,
                value: Some(entry.shown(&b)),
                in_memory: entry.in_memory(&b),
                error: None,
                copies,
            },
            Err(e) => PreviewOut {
                addr,
                place,
                value: None,
                in_memory: None,
                error: Some(e),
                copies,
            },
        }
    }

    /// Re-create the extension slots from the table's list (all start turned off; what happens
    /// next when a table was opened is up to [`Self::extensions_on_open`]).
    fn reload_ext_slots(&self) {
        let ts = self.table.lock().unwrap();
        let mut exts = self.exts.lock().unwrap();
        for slot in exts.iter_mut() {
            if let Some(ext) = slot.ext.as_mut() {
                let _ = ext.detached();
            }
        }
        // (letting go of the old ones takes the names they gave with them)
        *exts = ts
            .table
            .extensions
            .iter()
            .map(|r| new_slot(&ts, r))
            .collect();
    }

    pub fn table_new(&self) -> TableOut {
        self.table
            .lock()
            .unwrap()
            .set_table(Table::default(), None, None);
        self.reload_ext_slots();
        self.table_get()
    }

    /// Open a table from its file: a table file (`.toml`), or a one-file table (a zip), which is
    /// read where it is, into memory. Nothing is unpacked or written to disk.
    pub fn table_open_path(&self, path: &Path) -> R<TableOut> {
        self.open_table(path, true)
    }

    /// Open a table for Claude, from outside the window. It is the same opening, except that it
    /// is not the person's own: which table CaelBit offers for a game stays as it was. A table
    /// with unsaved changes is only replaced with `discard_unsaved`, and the file has to be a
    /// table on this PC (a path to another computer would make Windows sign in there).
    pub fn table_open_from_outside(&self, path: &str, discard_unsaved: bool) -> R<TableOut> {
        if leads_elsewhere(path) {
            return Err("That path leads to another computer. Only a table on this PC can be opened this way; the person can open the other one in CaelBit's window.".into());
        }
        let path = Path::new(path.trim());
        if !path.is_absolute() {
            return Err("Give the table's full path, from the drive on, such as C:\\Tables\\my-game\\my-game.toml.".into());
        }
        let known = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("toml") || e.eq_ignore_ascii_case("zip"));
        if !known {
            return Err("A table is a .toml file, or a one-file table that ends in .zip.".into());
        }
        if self.window_busy() {
            return Err("CaelBit's window has a dialog open, or a value is being typed there, and that belongs to the table that is open now. Ask the person to finish it, then try again.".into());
        }
        let (dirty, name) = {
            let ts = self.table.lock().unwrap();
            (ts.dirty, ts.table.name.clone())
        };
        if dirty && !discard_unsaved {
            return Err(format!("The table that is open, \"{name}\", has unsaved changes, and opening another one would throw them away. Ask the person to save it first, or whether the changes can go. If they can, pass \"discard_unsaved\": true."));
        }
        let out = self.open_table(path, false)?;
        self.opened_from_outside();
        Ok(out)
    }

    /// `by_the_person`: opened in the window. Then CaelBit remembers the table for its game.
    fn open_table(&self, path: &Path, by_the_person: bool) -> R<TableOut> {
        let (t, packed) = load_any(path)?;
        let n = t.entries.len();
        let version = t
            .version
            .map(|v| format!(", version {v}"))
            .unwrap_or_default();
        let attached = self.info.lock().unwrap().as_ref().map(|i| i.name.clone());
        let (name, program) = (t.name.clone(), t.process.clone());
        self.table
            .lock()
            .unwrap()
            .set_table(t, Some(path.to_path_buf()), packed);
        if by_the_person {
            // what was chosen for this table's extensions is in use again: it is the newest
            let moved = self
                .settings
                .lock()
                .unwrap()
                .table_extensions
                .touch(&name, program.as_deref());
            if moved {
                self.save_settings();
            }
            // the table it's for, and the program it's being used with right now
            let same =
                matches!((&program, &attached), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b));
            self.remember_table(&[program, if same { None } else { attached }], path);
        }
        self.reload_ext_slots();
        self.log(
            "info",
            &format!("Opened {}{version} ({n} entries)", path.display()),
        );
        // Opening a table is the one moment its extensions may be turned on without a click on
        // each: nothing of the kind happens when CaelBit starts or when a program is chosen.
        let extensions_on_open = self.extensions_on_open();
        Ok(TableOut {
            extensions_on_open,
            ..self.table_get()
        })
    }

    /// The table's current file (if saved before) and its name (for a suggested file name).
    pub fn table_file(&self) -> (Option<PathBuf>, String) {
        let ts = self.table.lock().unwrap();
        (ts.path.clone(), ts.table.name.clone())
    }

    /// What kind of file the table is now: a one-file table, or a table file of its own (which is
    /// also what a table that was never saved will be, unless the user chooses otherwise).
    pub fn table_save_form(&self) -> SaveKind {
        if self.table.lock().unwrap().packed.is_some() {
            SaveKind::OneFile
        } else {
            SaveKind::Table
        }
    }

    /// The file name to suggest when the table is saved as `kind`. A table file gets the table
    /// file's own name; a one-file table gets that name and the table's version, if it has one
    /// ("wrath-2.7.0x.toml" at version 3 gives "wrath-2.7.0x-v3.zip"). A table that was never
    /// saved goes by its name. The version is never read out of a file's name.
    pub fn table_save_name(&self, kind: SaveKind) -> String {
        let ts = self.table.lock().unwrap();
        let stem = match (&ts.packed, &ts.path) {
            (Some(packed), _) => table::file_stem(&packed.table_file),
            (None, Some(path)) => path
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "table".into()),
            (None, None) => file_name_for(&ts.table.name),
        };
        match (kind, ts.table.version) {
            (SaveKind::Table, _) => format!("{stem}.toml"),
            (SaveKind::OneFile, Some(v)) => format!("{stem}-v{v}.zip"),
            (SaveKind::OneFile, None) => format!("{stem}.zip"),
        }
    }

    /// Save the table to `path`. A path that ends in ".zip" is a one-file table (the table, its
    /// extensions and its readmes in one file); any other is a table file. Saving a table that is
    /// a file of its own as a one-file table packs it; saving a one-file table as a table file
    /// unpacks it next to that file. Either way CaelBit goes on working with the file just saved.
    pub fn table_save_path(&self, path: &Path) -> R<String> {
        let attached = self.info.lock().unwrap().as_ref().map(|i| i.name.clone());
        let mut ts = self.table.lock().unwrap();
        let mut exts = self.exts.lock().unwrap();
        // Saved to its own file, a table stays the kind of file it is, whatever that file is
        // called. Saved anywhere else, the name's ending says which kind is wanted.
        let own = ts.path.as_deref() == Some(path);
        let to_zip = if own {
            ts.packed.is_some()
        } else {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        };
        // a table saved while attached learns which program it's for
        if ts.table.process.is_none() {
            ts.table.process = attached.clone();
        }
        let program = ts.table.process.clone();
        // the lists of names for values go into the file without the ones no entry uses any more
        ts.table.tidy_lists();
        let what = match (ts.packed.is_some(), to_zip) {
            (false, false) => save_table_file(&mut ts, &mut exts, path),
            (false, true) => pack_into(&mut ts, &mut exts, path),
            (true, true) => save_one_file(&mut ts, &mut exts, path),
            (true, false) => unpack_into(&mut ts, &mut exts, path),
        }?;
        ts.path = Some(path.to_path_buf());
        ts.dirty = false;
        // the file now says this name and program: what is remembered for the table goes along
        let now = (ts.table.name.clone(), ts.table.process.clone());
        let was = ts.known_as.replace(now.clone());
        drop(exts);
        drop(ts);
        if let Some(was) = was.filter(|was| *was != now) {
            let moved = self
                .settings
                .lock()
                .unwrap()
                .table_extensions
                .rename((&was.0, was.1.as_deref()), (&now.0, now.1.as_deref()));
            if moved {
                self.save_settings();
            }
        }
        self.remember_table(&[program, attached], path);
        self.log("info", &format!("Saved {}{what}", path.display()));
        Ok(path.display().to_string())
    }

    /// Table details. `version`: the table's version, a whole number from 1 up; `None` (or 0)
    /// for a table without one.
    pub fn table_set_info(
        &self,
        name: String,
        process: Option<String>,
        notes: Option<String>,
        version: Option<u32>,
    ) {
        let mut ts = self.table.lock().unwrap();
        ts.table.name = if name.trim().is_empty() {
            "Untitled table".into()
        } else {
            name
        };
        ts.table.process = process.filter(|p| !p.trim().is_empty());
        ts.table.notes = notes.filter(|n| !n.trim().is_empty());
        ts.table.version = version.filter(|v| *v >= 1);
        ts.dirty = true;
    }

    /// Add the simple entries from a Cheat Engine table to the current table.
    pub fn ct_import_path(&self, path: &Path) -> R<ImportOut> {
        let mut file = util::open_verified_local_file(path)
            .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        if bytes.starts_with(b"PK") {
            return Err(
                "This file is compressed (zip). Extract it first, then import the .CT file inside."
                    .into(),
            );
        }
        let text = String::from_utf8_lossy(&bytes);
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Imported".into());
        let imp = ct::import(&text, &stem).map_err(|e| format!("{e:#}"))?;
        let mut ts = self.table.lock().unwrap();
        if ts.table.entries.is_empty() && ts.path.is_none() {
            ts.table.name = stem;
        }
        for e in imp.table.entries {
            ts.push(e);
        }
        ts.dirty = true;
        drop(ts);
        self.log(
            "info",
            &format!(
                "Imported {} entries from {}",
                imp.report.imported,
                path.display()
            ),
        );
        Ok(ImportOut {
            file: path.display().to_string(),
            report: imp.report,
        })
    }

    // ------------------------------------------------------------ pointer scanner

    pub fn pointer_scan_start(
        self: &Arc<Self>,
        target: u64,
        options: PointerScanOptions,
        value_type: ValueType,
    ) -> R<()> {
        let proc = self.require_proc()?;
        if !(1..=7).contains(&options.max_depth) {
            return Err("Max steps must be between 1 and 7".into());
        }
        let progress = self.start_job("pointer_scan")?;
        let st = Arc::clone(self);
        let process = self.info.lock().unwrap().as_ref().map(|i| i.name.clone());
        std::thread::spawn(move || {
            let found = guarded(|| {
                let map = pointer::build(proc.as_ref(), &options, &progress)?;
                let paths = pointer::scan(&map, target, &options, &progress);
                Ok((map.len(), paths))
            });
            let result = found.map(|(n, paths)| {
                let found = paths.len();
                let mut p = st.pointers.lock().unwrap();
                p.dirty = !paths.is_empty();
                p.paths = paths;
                p.target = Some(target);
                p.value_type = value_type;
                p.process = process;
                format!(
                    "{} (from {})",
                    plural(found as u64, "pointer chain"),
                    plural(n as u64, "pointer")
                )
            });
            let result = match result {
                Ok(m) if progress.cancelled() => Err(format!("Cancelled ({m} so far)")),
                other => other,
            };
            st.finish_job(result);
        });
        Ok(())
    }

    pub fn pointer_results(&self, start: usize, count: usize) -> PtrOut {
        let p = self.pointers.lock().unwrap();
        let proc = self.proc();
        let mods = self.host.addr.lock().unwrap().modules.clone();
        let vt = p.value_type;
        let rows = p
            .paths
            .iter()
            .enumerate()
            .skip(start)
            .take(count.min(1000))
            .map(|(index, path)| {
                let points_to = proc
                    .as_ref()
                    .and_then(|pr| pointer::resolve_path(pr.as_ref(), &mods, path));
                let value = match (proc.as_ref(), points_to) {
                    (Some(pr), Some(a)) if vt.is_numeric() => {
                        process::read_vec(pr.as_ref(), a, vt.size())
                            .map(|b| value::decode(vt, &b, false))
                    }
                    _ => None,
                };
                PtrRow {
                    index,
                    base: path.address_expr(),
                    offsets: path.offsets.iter().map(|&o| shex(o)).collect(),
                    points_to,
                    value,
                }
            })
            .collect();
        PtrOut {
            total: p.paths.len(),
            target: p.target,
            value_type: vt,
            rows,
        }
    }

    /// After a restart: keep the chains that lead to `text` (mode "address", hex) or whose value equals `text` (mode "value").
    pub fn pointer_filter(&self, mode: &str, text: &str) -> R<usize> {
        let proc = self.require_proc()?;
        let (paths, vt) = {
            let p = self.pointers.lock().unwrap();
            (p.paths.clone(), p.value_type)
        };
        if paths.is_empty() {
            return Err("There are no pointer chains to filter. Run a pointer scan first.".into());
        }
        let new_target;
        let kept = if mode == "address" {
            let a = parse_hex_i64(text)
                .filter(|v| *v > 0)
                .ok_or("Type the new address in hex, like 1F2A3B4C5D0")? as u64;
            new_target = Some(a);
            pointer::filter_by_address(proc.as_ref(), &paths, a)
        } else {
            new_target = None;
            let bytes = value::encode(vt, text).map_err(e2s)?;
            pointer::filter_by_value(proc.as_ref(), &paths, &bytes)
        };
        let n = kept.len();
        let mut p = self.pointers.lock().unwrap();
        if new_target.is_some() {
            p.target = new_target;
        }
        p.dirty = p.dirty || n != p.paths.len();
        p.paths = kept;
        Ok(n)
    }

    pub fn pointer_add(&self, index: usize, name: &str) -> R<u64> {
        let (path, vt) = {
            let p = self.pointers.lock().unwrap();
            (
                p.paths
                    .get(index)
                    .cloned()
                    .ok_or("That pointer chain no longer exists")?,
                p.value_type,
            )
        };
        let mut e = Entry::new(name, vt, &path.address_expr());
        e.offsets = path.offsets.iter().map(|&o| HexNum(o)).collect();
        Ok(self.table.lock().unwrap().push(e))
    }

    pub fn pointer_clear(&self) {
        let mut p = self.pointers.lock().unwrap();
        p.paths.clear();
        p.target = None;
        p.dirty = false;
    }

    /// A file name to suggest when saving the pointer results.
    pub fn pointer_file_name(&self) -> String {
        let p = self.pointers.lock().unwrap();
        let game = p
            .process
            .as_deref()
            .map(|n| {
                n.trim_end_matches(".exe")
                    .trim_end_matches(".EXE")
                    .to_string()
            })
            .unwrap_or_else(|| "pointers".into());
        let clean: String = game
            .chars()
            .map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
            .collect();
        match p.target {
            Some(t) => format!("{clean} pointers to {t:X}.caelbit-ptr"),
            None => format!("{clean} pointers.caelbit-ptr"),
        }
    }

    /// Save the pointer results so they can be filtered after restarting the game, even if CaelBit closes.
    pub fn pointer_save_path(&self, path: &Path) -> R<String> {
        let file = {
            let p = self.pointers.lock().unwrap();
            if p.paths.is_empty() {
                return Err("There are no pointer chains to save.".into());
            }
            PointerFile {
                kind: POINTER_FILE_KIND.into(),
                format: 1,
                process: p.process.clone(),
                target: p.target,
                value_type: p.value_type,
                paths: p.paths.clone(),
            }
        };
        let text = serde_json::to_string(&file).map_err(e2s)?;
        util::atomic_write_bytes(path, text.as_bytes())
            .map_err(|e| format!("Couldn't save {}: {e}", path.display()))?;
        self.pointers.lock().unwrap().dirty = false;
        self.log(
            "info",
            &format!(
                "Saved {} to {}",
                plural(file.paths.len() as u64, "pointer chain"),
                path.display()
            ),
        );
        Ok(path.display().to_string())
    }

    /// Load saved pointer results (replacing the current ones).
    pub fn pointer_open_path(&self, path: &Path) -> R<PtrOut> {
        let mut file = util::open_verified_local_file(path)
            .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        let file: PointerFile = serde_json::from_str(&text)
            .map_err(|e| format!("{} isn't a CaelBit pointer file ({e})", path.display()))?;
        if file.kind != POINTER_FILE_KIND {
            return Err(format!("{} isn't a CaelBit pointer file", path.display()));
        }
        let n = file.paths.len();
        {
            let mut p = self.pointers.lock().unwrap();
            p.paths = file.paths;
            p.target = file.target;
            p.value_type = file.value_type;
            p.process = file.process;
            p.dirty = false;
        }
        self.log(
            "info",
            &format!(
                "Opened {} from {}",
                plural(n as u64, "pointer chain"),
                path.display()
            ),
        );
        Ok(self.pointer_results(0, 200))
    }

    // ------------------------------------------------------------ tables and programs

    /// After opening a table: should CaelBit offer to attach to its program?
    pub fn attach_suggestion(&self) -> Option<AttachSuggestion> {
        if !self.settings.lock().unwrap().ask_attach_on_open {
            return None;
        }
        let program = self.table.lock().unwrap().table.process.clone()?;
        let attached = self.info.lock().unwrap().clone();
        if attached
            .as_ref()
            .is_some_and(|a| a.name.eq_ignore_ascii_case(&program))
        {
            return None; // already working with it
        }
        let pids: Vec<u32> = process::list_processes()
            .into_iter()
            .filter(|p| p.name.eq_ignore_ascii_case(&program))
            .map(|p| p.pid)
            .collect();
        Some(AttachSuggestion {
            program,
            pids,
            attached_to: attached.map(|a| a.name),
        })
    }

    /// After attaching: should CaelBit offer to open the latest table used with this program?
    pub fn table_suggestion(&self) -> Option<TableSuggestion> {
        if !self.settings.lock().unwrap().ask_open_on_attach {
            return None;
        }
        let program = self.info.lock().unwrap().as_ref()?.name.clone();
        let path = self.table_for_program(&program)?;
        let ts = self.table.lock().unwrap();
        if ts.path.as_deref() == Some(path.as_path()) {
            return None; // it's already open
        }
        let name = load_any(&path).map(|(t, _)| t.name).unwrap_or_else(|_| {
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        Some(TableSuggestion {
            program,
            name,
            path: path.display().to_string(),
            current_dirty: ts.dirty,
            current_empty: ts.table.entries.is_empty(),
        })
    }

    /// Open the latest table for the attached program (the one `table_suggestion` offered).
    pub fn table_open_latest(&self) -> R<TableOut> {
        let program = self
            .info
            .lock()
            .unwrap()
            .as_ref()
            .map(|i| i.name.clone())
            .ok_or("Choose a program first")?;
        let path = self
            .table_for_program(&program)
            .ok_or("There's no saved table for this program")?;
        self.table_open_path(&path)
    }

    pub fn settings_get(&self) -> SettingsOut {
        let s = self.settings.lock().unwrap();
        SettingsOut {
            ask_attach_on_open: s.ask_attach_on_open,
            ask_open_on_attach: s.ask_open_on_attach,
            remembered: s.tables.len(),
            freeze_ms: s.freeze_ms(),
            refresh_ms: s.refresh_ms(),
            extensions_on_open: s.extensions_on_open,
            columns: s.columns.clone(),
            on_top: s.on_top,
            theme_mode: s.theme_mode,
            color_theme: sanitize_color_theme(&s.color_theme),
            accent_light: cael_core::themes::sanitize_accent_pref(&s.accent_light),
            accent_dark: cael_core::themes::sanitize_accent_pref(&s.accent_dark),
            boost_contrast: s.boost_contrast,
            backdrop_blur: s.backdrop_blur,
            gpu_acceleration: s.gpu_acceleration,
            show_ram_metrics: s.show_ram_metrics,
            language: cael_core::i18n::sanitize_config_language(&s.language),
            ui_font: cael_core::fonts::sanitize_font_pref(&s.ui_font),
            mono_font: cael_core::fonts::sanitize_font_pref(&s.mono_font),
            zoom_percent: s.zoom_percent(),
        }
    }

    /// Update the persisted UI zoom percentage (clamped to `50..=250`) and return the clamped value.
    pub fn settings_set_zoom(&self, zoom_percent: u16) -> u16 {
        let clamped = zoom_percent.clamp(ZOOM_PERCENT.0, ZOOM_PERCENT.1);
        self.settings.lock().unwrap().zoom_percent = clamped;
        self.save_settings();
        clamped
    }

    /// Update the display language preference (`None` leaves the current value unchanged) and
    /// return the normalized [`SettingsOut`].
    pub fn settings_set_language(&self, language: Option<String>) -> SettingsOut {
        if let Some(raw) = language {
            let clean = cael_core::i18n::sanitize_config_language(&raw);
            self.settings.lock().unwrap().language = clean;
            self.save_settings();
        }
        self.settings_get()
    }

    /// Update opt-in performance settings (`gpu_acceleration`, `show_ram_metrics`) and persist.
    pub fn settings_set_performance(&self, gpu_acceleration: bool, show_ram_metrics: bool) {
        {
            let mut s = self.settings.lock().unwrap();
            s.gpu_acceleration = gpu_acceleration;
            s.show_ram_metrics = show_ram_metrics;
        }
        self.save_settings();
    }

    /// Saved window placement in physical pixels, if any.
    pub fn window_geometry(&self) -> Option<WindowGeometry> {
        self.settings.lock().unwrap().window_geometry
    }

    /// Record updated window geometry in memory without writing to disk immediately
    /// so high-frequency move/resize events can be coalesced by a debounced saver.
    pub fn update_window_geometry_in_memory(&self, geom: WindowGeometry) -> bool {
        let mut s = self.settings.lock().unwrap();
        if s.window_geometry == Some(geom) {
            return false;
        }
        s.window_geometry = Some(geom);
        true
    }

    /// Update appearance settings (`theme_mode`, `color_theme`, `boost_contrast`, `backdrop_blur`,
    /// optional `ui_font`/`mono_font`, and optional `accent_light`/`accent_dark`), save them, and
    /// return the normalized [`SettingsOut`].
    #[allow(clippy::too_many_arguments)]
    pub fn settings_set_appearance(
        &self,
        theme_mode: ThemeMode,
        color_theme: &str,
        boost_contrast: bool,
        backdrop_blur: bool,
        ui_font: Option<String>,
        mono_font: Option<String>,
        accent_light: Option<String>,
        accent_dark: Option<String>,
    ) -> SettingsOut {
        let clean_theme = sanitize_color_theme(color_theme);
        {
            let mut s = self.settings.lock().unwrap();
            s.theme_mode = theme_mode;
            s.color_theme = clean_theme;
            s.boost_contrast = boost_contrast;
            s.backdrop_blur = backdrop_blur;
            if let Some(uf) = ui_font {
                s.ui_font = cael_core::fonts::sanitize_font_pref(&uf);
            }
            if let Some(mf) = mono_font {
                s.mono_font = cael_core::fonts::sanitize_font_pref(&mf);
            }
            if let Some(al) = accent_light {
                s.accent_light = cael_core::themes::sanitize_accent_pref(&al);
            }
            if let Some(ad) = accent_dark {
                s.accent_dark = cael_core::themes::sanitize_accent_pref(&ad);
            }
        }
        self.save_settings();
        self.settings_get()
    }

    /// Remember which columns the table of entries shows, their order and how wide the user
    /// dragged them.
    /// What doesn't make sense is left out or brought into range ([`ColumnSettings::tidy`]).
    pub fn settings_set_columns(
        &self,
        shown: Vec<String>,
        order: Vec<String>,
        widths: std::collections::BTreeMap<String, f64>,
    ) {
        self.settings.lock().unwrap().columns = ColumnSettings::tidy(&shown, &order, widths);
        self.save_settings();
    }

    /// Remember whether the window stays on top of the others. (The window itself is told by
    /// whoever has it.)
    pub fn settings_set_on_top(&self, on: bool) {
        self.settings.lock().unwrap().on_top = on;
        self.save_settings();
    }

    /// Choose what happens to a table's extensions when the table is opened.
    pub fn settings_set_extensions_on_open(&self, choice: ExtOnOpen) {
        self.settings.lock().unwrap().extensions_on_open = choice;
        self.save_settings();
    }

    /// Set how often frozen values are rewritten and how often the window refreshes the table's
    /// values (both in milliseconds). Values outside the limits are brought inside them.
    pub fn settings_set_speeds(&self, freeze_ms: u32, refresh_ms: u32) {
        {
            let mut s = self.settings.lock().unwrap();
            s.freeze_ms = freeze_ms;
            s.refresh_ms = refresh_ms;
            s.freeze_ms = s.freeze_ms();
            s.refresh_ms = s.refresh_ms();
        }
        self.save_settings();
    }

    pub fn settings_set(
        &self,
        ask_attach_on_open: bool,
        ask_open_on_attach: bool,
        forget_tables: bool,
    ) {
        {
            let mut s = self.settings.lock().unwrap();
            s.ask_attach_on_open = ask_attach_on_open;
            s.ask_open_on_attach = ask_open_on_attach;
            if forget_tables {
                s.tables.clear();
            }
        }
        self.save_settings();
    }

    // ------------------------------------------------------------ memory viewer

    /// Read a block of memory for the viewer. Unreadable parts come back as zeros and are left
    /// out of `ok` (readable byte ranges, relative to `addr`).
    pub fn read_memory(&self, addr: u64, len: usize) -> R<MemOut> {
        let proc = self.require_proc()?;
        let len = len.clamp(1, 65536);
        let mut bytes = vec![0u8; len];
        let mut ok: Vec<(usize, usize)> = Vec::new();
        if proc.read(addr, &mut bytes) {
            ok.push((0, len));
        } else {
            const PAGE: u64 = 4096;
            let mut pos = 0usize;
            while pos < len {
                let here = addr.wrapping_add(pos as u64);
                let n = ((PAGE - here % PAGE) as usize).min(len - pos);
                if proc.read(here, &mut bytes[pos..pos + n]) {
                    match ok.last_mut() {
                        Some(last) if last.1 == pos => last.1 = pos + n,
                        _ => ok.push((pos, pos + n)),
                    }
                } else {
                    bytes[pos..pos + n].fill(0);
                }
                pos += n;
            }
        }
        let module = self
            .host
            .addr
            .lock()
            .unwrap()
            .modules
            .iter()
            .find(|m| m.contains(addr))
            .map(|m| ModOut {
                name: m.name.clone(),
                base: m.base,
                size: m.size,
            });
        Ok(MemOut {
            addr,
            bytes,
            ok,
            module,
        })
    }

    /// Work out an address written in the address syntax ("Game.exe+10", "[1F00]+8", a symbol...).
    pub fn resolve_address(&self, expr: &str) -> R<u64> {
        let proc = self.require_proc()?;
        let ctx = self.host.addr.lock().unwrap();
        address::eval_expr(proc.as_ref(), &ctx, expr).map_err(|e| e.to_string())
    }

    /// "Game.exe+0x1234" (or plain hex) for an address, and whether it can be read.
    pub fn describe(&self, addr: u64) -> PlaceOut {
        let readable = self
            .proc()
            .map(|p| p.read(addr, &mut [0u8; 1]))
            .unwrap_or(false);
        PlaceOut {
            place: describe_address(&self.host.addr.lock().unwrap().modules, addr),
            readable,
        }
    }

    // ------------------------------------------------------------ extensions

    /// The readme of the table (`index` is `None`) or of one of its extensions (its place among
    /// them), read into the pieces the window draws. A readme that is listed but can't be shown
    /// comes back with a sentence that says why (`problem`) and no pieces. An error only when
    /// there is no readme to ask for. Nothing is changed by this, and nothing is loaded from
    /// anywhere but the table's own folder or file.
    pub fn readme(&self, index: Option<usize>) -> R<ReadmeOut> {
        let (title, file, from) = {
            let ts = self.table.lock().unwrap();
            let (title, file) = match index {
                None => (
                    ts.table.name.clone(),
                    ts.table
                        .readme_file()
                        .map(str::to_string)
                        .ok_or("This table has no readme.")?,
                ),
                Some(i) => {
                    let exts = self.exts.lock().unwrap();
                    let slot = exts.get(i).ok_or("There is no such extension.")?;
                    (
                        slot.name.clone(),
                        slot.readme
                            .clone()
                            .ok_or_else(|| format!("\"{}\" has no readme.", slot.name))?,
                    )
                }
            };
            let from = readme_from(&ts, &file);
            (title, file, from)
        };
        // (the file is read, and read into pieces, with nothing locked: a slow disk or a long
        // readme must not hold up the values that are being frozen)
        Ok(match from.and_then(|from| readme_text(from, &file)) {
            Ok(text) => ReadmeOut {
                title,
                file,
                blocks: readme::parse(&text),
                problem: None,
            },
            Err(problem) => ReadmeOut {
                title,
                file,
                blocks: Vec::new(),
                problem: Some(problem),
            },
        })
    }

    pub fn ext_state(&self) -> Vec<ExtOut> {
        let exts = self.exts.lock().unwrap();
        exts.iter()
            .enumerate()
            .map(|(index, s)| ExtOut {
                index,
                file: s.file.clone(),
                path: s.source.shown(),
                name: s.name.clone(),
                about: s.about.clone(),
                needed: s.needed,
                readme: s.readme.clone(),
                inside: matches!(s.source, ScriptSource::Packed { .. }),
                enabled: s.ext.is_some(),
                error: s.error.clone(),
                controls: s.ext.as_ref().map(|e| e.controls()).unwrap_or_default(),
                keys: s.ext.as_ref().map(|e| e.key_bindings()).unwrap_or_default(),
            })
            .collect()
    }

    /// Add a script to the table's extensions. For a one-file table the script is copied into
    /// the file at the next Save, under its file name; until then it is read from where it was
    /// picked.
    pub fn ext_add_path(&self, path: &Path) -> R<()> {
        util::validate_local_read_file(path)
            .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        let mut ts = self.table.lock().unwrap();
        let line = if ts.packed.is_some() {
            let file = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .ok_or("That isn't a file.")?;
            let inside = ts.packed.as_ref().is_some_and(|p| p.find(&file).is_some());
            let listed =
                ts.table.extensions.iter().any(|e| {
                    pack::inner_path(&e.file).is_ok_and(|i| i.eq_ignore_ascii_case(&file))
                });
            if inside || listed {
                return Err(format!("This table already has a file called \"{file}\" inside it. Give the script you are adding another file name, or remove the other one first."));
            }
            let script = Path::new(&file)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("rhai"));
            if !script {
                return Err(format!("\"{file}\" can't be added to a one-file table. Only a script can: a file whose name ends in .rhai."));
            }
            ExtensionRef::new(file)
        } else {
            if ts
                .table
                .extensions
                .iter()
                .any(|e| ts.ext_path(&e.file) == path)
            {
                return Err("That extension is already in the table".into());
            }
            ExtensionRef::new(
                match ts.dir().and_then(|d| {
                    path.strip_prefix(&d)
                        .ok()
                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                }) {
                    Some(rel) => rel,
                    None => path.to_string_lossy().into_owned(),
                },
            )
        };
        if leads_elsewhere(&line.file) {
            return Err(format!("This script is on another computer: {}. A table can only list scripts on this PC. Copy it into the table's folder and add it from there.", line.file));
        }
        let slot = ExtSlot {
            source: ScriptSource::File(path.to_path_buf()),
            ..new_slot(&ts, &line)
        };
        ts.table.extensions.push(line);
        ts.dirty = true;
        drop(ts);
        self.exts.lock().unwrap().push(slot);
        Ok(())
    }

    pub fn ext_remove(&self, index: usize) -> R<()> {
        let mut slot = {
            let mut exts = self.exts.lock().unwrap();
            if index >= exts.len() {
                return Err("No such extension".into());
            }
            exts.remove(index)
        };
        if let Some(ext) = slot.ext.as_mut() {
            let _ = ext.detached();
        }
        let mut ts = self.table.lock().unwrap();
        // the table's lines and the slots are in the same order
        let at = match ts.table.extensions.get(index) {
            Some(e) if e.file == slot.file => Some(index),
            _ => ts.table.extensions.iter().position(|e| e.file == slot.file),
        };
        if let Some(i) = at {
            ts.table.extensions.remove(i);
            ts.dirty = true;
        }
        // Out of a one-file table: its script is left out when the file is next saved, unless
        // another line of the table still lists the same script.
        if let ScriptSource::Packed { inner, .. } = &slot.source {
            let still_listed =
                ts.table.extensions.iter().any(|e| {
                    pack::inner_path(&e.file).is_ok_and(|i| i.eq_ignore_ascii_case(inner))
                });
            if !still_listed {
                if let Some(packed) = ts.packed.as_mut() {
                    packed.remove(inner);
                }
                ts.packed_removed.push(inner.clone());
            }
            // ...and so is its readme, unless the table or another of its extensions names the
            // same file.
            if let Some(inner) = slot.readme.as_deref().and_then(|r| readme_path(r).ok()) {
                let names_it = |line: Option<&str>| {
                    line.and_then(|l| readme_path(l).ok())
                        .is_some_and(|i| i.eq_ignore_ascii_case(&inner))
                };
                let still_named = names_it(ts.table.readme_file())
                    || ts
                        .table
                        .extensions
                        .iter()
                        .any(|e| names_it(e.readme_file()));
                if !still_named {
                    if let Some(packed) = ts.packed.as_mut() {
                        packed.remove(&inner);
                    }
                    ts.packed_removed.push(inner);
                }
            }
        }
        Ok(())
    }

    /// The text of a script, from where it is: its file, or the one-file table that is open
    /// (whose files were read into memory with the table).
    fn script_text(&self, source: &ScriptSource) -> R<String> {
        match source {
            ScriptSource::File(path) => {
                let mut file = util::open_verified_local_file(path)
                    .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
                let mut text = String::new();
                file.read_to_string(&mut text)
                    .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
                Ok(text)
            }
            ScriptSource::Elsewhere(file) => Err(not_from_elsewhere(file)),
            ScriptSource::Packed { zip, inner } => {
                let ts = self.table.lock().unwrap();
                match ts.packed.as_ref() {
                    Some(packed) => packed.script(inner).map_err(|e| format!("{e:#}")),
                    None => Err(format!(
                        "{} is no longer the table that is open.",
                        zip.display()
                    )),
                }
            }
        }
    }

    /// Turn one extension on: read its script and run it. Gives the fingerprint of the text
    /// that was read, or `None` when the extension was on already. This is not yet a choice:
    /// whoever calls decides whether to remember it.
    fn turn_on(&self, index: usize) -> R<Option<String>> {
        // (the script is read and started without the list of extensions being held, so two
        // calls for one extension have to take turns here)
        let _one_at_a_time = self.ext_gate.lock().unwrap();
        let (source, name) = {
            let exts = self.exts.lock().unwrap();
            let slot = exts.get(index).ok_or("No such extension")?;
            if slot.ext.is_some() {
                return Ok(None);
            }
            (slot.source.clone(), slot.name.clone())
        };
        let loaded = self.script_text(&source).and_then(|text| {
            let path = match &source {
                ScriptSource::File(path) => path.clone(),
                ScriptSource::Packed { inner, .. } => PathBuf::from(inner),
                ScriptSource::Elsewhere(file) => PathBuf::from(file),
            };
            Extension::from_source(&name, path, &text, self.host.clone())
                .map(|ext| (ext, fingerprint(&text)))
                .map_err(|e| format!("{e:#}"))
        });
        let mut exts = self.exts.lock().unwrap();
        let slot = exts
            .get_mut(index)
            .filter(|s| s.source == source && s.ext.is_none())
            .ok_or("No such extension")?;
        match loaded {
            Ok((mut ext, print)) => {
                slot.error = None;
                if self.proc().is_some() {
                    if let Err(e) = ext.attached() {
                        self.host.log(&ext.name, "error", &format!("{e:#}"));
                    }
                }
                // a picker with a text function shows what the script says from the start
                ext.refresh_pickers();
                self.host.log(&ext.name, "info", "Turned on");
                slot.ext = Some(ext);
                Ok(Some(print))
            }
            Err(msg) => {
                slot.error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    /// Turn one extension off. The names it gave CaelBit go with it.
    fn turn_off(&self, index: usize) -> R<()> {
        let mut exts = self.exts.lock().unwrap();
        let slot = exts.get_mut(index).ok_or("No such extension")?;
        if let Some(mut ext) = slot.ext.take() {
            let _ = ext.detached();
            self.host.log(&ext.name, "info", "Turned off");
        }
        Ok(())
    }

    /// Remember what was chosen for some of the table's extensions: each by its place, on or
    /// off, and for "on" the fingerprint of its script. Nothing is remembered for a table that
    /// has no file yet.
    fn remember_exts(&self, choices: &[(usize, bool, String)]) {
        if choices.is_empty() {
            return;
        }
        let (key, listed) = {
            let ts = self.table.lock().unwrap();
            (
                ts.remembered_as(),
                ts.table
                    .extensions
                    .iter()
                    .map(|e| e.file.clone())
                    .collect::<Vec<_>>(),
            )
        };
        let Some((table, program)) = key else { return };
        let files: Vec<Option<String>> = {
            let exts = self.exts.lock().unwrap();
            choices
                .iter()
                .map(|(i, _, _)| exts.get(*i).map(|s| s.file.clone()))
                .collect()
        };
        {
            let mut settings = self.settings.lock().unwrap();
            for ((_, on, print), file) in choices.iter().zip(&files) {
                if let Some(file) = file {
                    settings.table_extensions.set(
                        &table,
                        program.as_deref(),
                        file,
                        *on,
                        print,
                        &listed,
                    );
                }
            }
        }
        self.save_settings();
    }

    /// The switch on an extension's card: turn it on or off. This is a choice, and CaelBit
    /// remembers it for the table. An extension that couldn't be turned on chose nothing.
    pub fn ext_enable(&self, index: usize, on: bool) -> R<()> {
        if on {
            if let Some(print) = self.turn_on(index)? {
                self.remember_exts(&[(index, true, print)]);
            }
        } else {
            self.turn_off(index)?;
            self.remember_exts(&[(index, false, String::new())]);
        }
        Ok(())
    }

    /// Turn an extension on or off for Claude, from outside the window. This is not the person's
    /// choice, so nothing is remembered: the next time the table is opened, it goes by what they
    /// chose themselves.
    pub fn ext_switch_from_outside(&self, index: usize, on: bool) -> R<()> {
        if on {
            self.turn_on(index).map(|_| ())
        } else {
            self.turn_off(index)
        }
    }

    /// Reload on an extension's card: read its script again and start it afresh. A script in a
    /// one-file table is read out of the file again. This is not a choice: nothing that is
    /// remembered changes, whatever the script says now and whether or not it still loads.
    pub fn ext_reload(&self, index: usize) -> R<()> {
        let source = {
            let exts = self.exts.lock().unwrap();
            let slot = exts.get(index).ok_or("No such extension")?;
            if slot.ext.is_none() {
                return Err("Turn the extension on first".into());
            }
            slot.source.clone()
        };
        if let ScriptSource::Packed { zip, inner } = &source {
            util::validate_local_read_file(zip)
                .map_err(|e| format!("Couldn't read {}: {e}", zip.display()))?;
            // (if the file can't be read, the extension stays as it is)
            let fresh = Packed::read(zip)
                .and_then(|p| p.script(inner))
                .map_err(|e| format!("{e:#}"))?;
            let mut ts = self.table.lock().unwrap();
            if let Some(packed) = ts.packed.as_mut() {
                packed
                    .set(inner, fresh.into_bytes())
                    .map_err(|e| format!("{e:#}"))?;
            }
        }
        self.turn_off(index)?;
        self.turn_on(index).map(|_| ())
    }

    /// What is remembered about each of the table's extensions, in the table's order.
    fn exts_were(&self) -> Vec<ExtWas> {
        let slots: Vec<(String, ScriptSource)> = self
            .exts
            .lock()
            .unwrap()
            .iter()
            .map(|s| (s.file.clone(), s.source.clone()))
            .collect();
        let key = self.table.lock().unwrap().remembered_as();
        let chosen = match key {
            Some((table, program)) => self
                .settings
                .lock()
                .unwrap()
                .table_extensions
                .get(&table, program.as_deref())
                .cloned()
                .unwrap_or_default(),
            None => Default::default(),
        };
        slots
            .iter()
            .map(
                |(file, source)| match chosen.get(&RememberedTables::file_key(file)) {
                    None => ExtWas::New,
                    Some(c) if !c.on => ExtWas::Off,
                    // an "on" holds only while the script is the text it was chosen as
                    Some(c) => match self.script_text(source) {
                        Ok(text) if fingerprint(&text) == c.text => ExtWas::On,
                        _ => ExtWas::Changed,
                    },
                },
            )
            .collect()
    }

    /// Turn on the extensions at these places, in the table's order. The Log says which were
    /// turned on and which couldn't be. With no program attached they are simply switched on:
    /// their `on_attach` runs when one is attached. Also gives, for each that was turned on, its
    /// place and its script's fingerprint.
    fn turn_on_these(&self, which: &[usize]) -> (TurnedOn, Vec<(usize, String)>) {
        let names: Vec<String> = self
            .exts
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.name.clone())
            .collect();
        let mut which = which.to_vec();
        which.sort_unstable();
        which.dedup();
        let mut out = TurnedOn::default();
        let mut prints = Vec::new();
        for i in which {
            let Some(name) = names.get(i).cloned() else {
                continue;
            };
            match self.turn_on(i) {
                Ok(Some(print)) => {
                    out.turned_on.push(name);
                    prints.push((i, print));
                }
                Ok(None) => {}
                Err(error) => {
                    self.log("error", &format!("Couldn't turn on \"{name}\", an extension that came with the table: {error}"));
                    out.failed.push(ExtFailure { name, error });
                }
            }
        }
        match out.turned_on.as_slice() {
            [] => {}
            [one] => self.log(
                "info",
                &format!("Turned on the extension that came with the table: {one}"),
            ),
            many => self.log(
                "info",
                &format!(
                    "Turned on {} extensions that came with the table: {}",
                    many.len(),
                    many.join(", ")
                ),
            ),
        }
        (out, prints)
    }

    /// A table was opened just now: do with the extensions it comes with what Settings says, and
    /// say what that was. `None` for a table without extensions.
    ///
    /// - "Ask": extensions that were chosen for before are put back as they were. If there is
    ///   one nothing was chosen for yet, or whose script has changed, nothing is turned on here:
    ///   the window asks about those and calls [`Self::ext_answer`], which then turns everything
    ///   on in the table's order.
    /// - "Turn them on": every extension, except one the user turned off for this table.
    /// - "Leave them off": nothing.
    fn extensions_on_open(&self) -> Option<ExtensionsOnOpen> {
        let were = self.exts_were();
        let extensions: Vec<ExtOnOpenItem> = self
            .ext_state()
            .into_iter()
            .zip(&were)
            .map(|(e, was)| ExtOnOpenItem {
                index: e.index,
                name: e.name,
                about: e.about,
                needed: e.needed,
                path: e.path,
                readme: e.readme.is_some(),
                was: *was,
            })
            .collect();
        if extensions.is_empty() {
            return None;
        }
        let choice = self.settings.lock().unwrap().extensions_on_open;
        let ask = choice == ExtOnOpen::Ask
            && were
                .iter()
                .any(|w| matches!(w, ExtWas::New | ExtWas::Changed));
        let which: Vec<usize> = match choice {
            ExtOnOpen::On => (0..were.len())
                .filter(|&i| were[i] != ExtWas::Off)
                .collect(),
            ExtOnOpen::Ask if !ask => (0..were.len()).filter(|&i| were[i] == ExtWas::On).collect(),
            _ => Vec::new(),
        };
        let (done, _) = self.turn_on_these(&which);
        let table_readme = self.table.lock().unwrap().table.readme_file().is_some();
        Some(ExtensionsOnOpen {
            choice,
            extensions,
            table_readme,
            ask,
            turned_on: done.turned_on,
            failed: done.failed,
        })
    }

    /// The answer to the question CaelBit asks when a table is opened that comes with extensions
    /// nothing was chosen for yet.
    ///
    /// `on`: the places of the extensions that were ticked, for the answer "Turn on"; `None`
    /// for "Not now". Either way the extensions that were chosen for before come back as they
    /// were. With "Turn on", the ticked ones are turned on with them, in the table's order (an
    /// extension the table needs counts as ticked), and what was ticked and unticked is
    /// remembered: an extension that couldn't be turned on chose nothing. "Not now" remembers
    /// nothing, so the same question comes again next time. `always`, with "Turn on": from now
    /// on turn extensions on without asking (the same as choosing that in Settings).
    pub fn ext_answer(&self, on: Option<Vec<usize>>, always: bool) -> TurnedOn {
        let were = self.exts_were();
        let needed: Vec<bool> = self.exts.lock().unwrap().iter().map(|s| s.needed).collect();
        let asked = |i: usize| matches!(were.get(i), Some(ExtWas::New | ExtWas::Changed));
        let ticked = |i: usize| {
            on.as_ref()
                .is_some_and(|t| t.contains(&i) || needed.get(i) == Some(&true))
        };
        let which: Vec<usize> = (0..were.len())
            .filter(|&i| were[i] == ExtWas::On || (asked(i) && ticked(i)))
            .collect();
        if on.is_some() && always {
            self.settings_set_extensions_on_open(ExtOnOpen::On);
        }
        let (done, prints) = self.turn_on_these(&which);
        if on.is_some() {
            let mut choices: Vec<(usize, bool, String)> = prints
                .into_iter()
                .filter(|(i, _)| asked(*i))
                .map(|(i, print)| (i, true, print))
                .collect();
            choices.extend(
                (0..were.len())
                    .filter(|&i| asked(i) && !ticked(i))
                    .map(|i| (i, false, String::new())),
            );
            self.remember_exts(&choices);
        }
        done
    }

    pub fn ext_invoke(&self, index: usize, control: usize, value: Option<String>) -> R<()> {
        let mut exts = self.exts.lock().unwrap();
        let slot = exts.get_mut(index).ok_or("No such extension")?;
        let ext = slot.ext.as_mut().ok_or("Turn the extension on first")?;
        let r = ext.invoke(control, value);
        if let Err(e) = &r {
            self.host.log(&ext.name, "error", &format!("{e:#}"));
        }
        r.map_err(|e| format!("{e:#}"))
    }

    /// A picker's list is being opened: the rows to show (their texts and notes), asked from the
    /// script at this moment, and the number of this opening, which goes back with the choice.
    pub fn ext_picker_rows(&self, index: usize, control: usize) -> R<PickerRows> {
        let mut exts = self.exts.lock().unwrap();
        let slot = exts.get_mut(index).ok_or("No such extension")?;
        let ext = slot.ext.as_mut().ok_or("Turn the extension on first")?;
        let r = ext.picker_rows(control);
        if let Err(e) = &r {
            self.host.log(&ext.name, "error", &format!("{e:#}"));
        }
        r.map_err(|e| format!("{e:#}"))
    }

    /// A row of a picker's list was picked. `list` is the number that came with the rows and
    /// `row` the position of the row in them; the script is handed the key CaelBit kept for that
    /// row. A choice from a list that has been opened again since, or a position that isn't in
    /// the list, picks nothing, and the Log says so.
    pub fn ext_picker_pick(&self, index: usize, control: usize, list: u64, row: usize) -> R<()> {
        let mut exts = self.exts.lock().unwrap();
        let slot = exts.get_mut(index).ok_or("No such extension")?;
        let ext = slot.ext.as_mut().ok_or("Turn the extension on first")?;
        let r = ext.picker_pick(control, list, row);
        if let Err(e) = &r {
            self.host.log(&ext.name, "error", &format!("{e:#}"));
        }
        r.map_err(|e| format!("{e:#}"))
    }

    pub fn log_since(&self, seq: u64) -> Vec<LogLine> {
        self.host.log.lock().unwrap().since(seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_set_appearance_normalizes_and_updates_settings_get() {
        let state = AppState::new();
        let initial = state.settings_get();
        assert_eq!(initial.theme_mode, ThemeMode::System);
        assert_eq!(initial.color_theme, "default");
        assert_eq!(initial.accent_light, "default");
        assert_eq!(initial.accent_dark, "default");
        assert_eq!(initial.ui_font, "default");
        assert_eq!(initial.mono_font, "default");
        assert!(!initial.boost_contrast);
        assert!(!initial.backdrop_blur);

        let updated = state.settings_set_appearance(
            ThemeMode::Dark,
            "HIGH-CONTRAST",
            true,
            true,
            Some("Inter".to_string()),
            Some("Cascadia Mono".to_string()),
            Some("EMERALD".to_string()),
            Some("#abc".to_string()),
        );
        assert_eq!(updated.theme_mode, ThemeMode::Dark);
        assert_eq!(updated.color_theme, "high-contrast");
        assert_eq!(updated.accent_light, "emerald");
        assert_eq!(updated.accent_dark, "#aabbcc");
        assert_eq!(updated.ui_font, "Inter");
        assert_eq!(updated.mono_font, "Cascadia Mono");
        assert!(updated.boost_contrast);
        assert!(updated.backdrop_blur);

        // Passing None leaves existing font and accent prefs untouched.
        let keep_optional = state.settings_set_appearance(
            ThemeMode::Dark,
            "default",
            false,
            false,
            None,
            None,
            None,
            None,
        );
        assert_eq!(keep_optional.ui_font, "Inter");
        assert_eq!(keep_optional.mono_font, "Cascadia Mono");
        assert_eq!(keep_optional.accent_light, "emerald");
        assert_eq!(keep_optional.accent_dark, "#aabbcc");

        // Normalized #rrggbb hex values are accepted.
        let custom_hex = state.settings_set_appearance(
            ThemeMode::Light,
            "default",
            false,
            false,
            None,
            None,
            Some(" #1CC68C ".to_string()),
            Some("ROSE".to_string()),
        );
        assert_eq!(custom_hex.accent_light, "#1cc68c");
        assert_eq!(custom_hex.accent_dark, "rose");

        // Hostile CSS/HTML/BiDi font and accent injections fall back cleanly to "default".
        let fallback = state.settings_set_appearance(
            ThemeMode::Light,
            "../evil",
            false,
            false,
            Some("Arial; background:url(x)".to_string()),
            Some("Mono\u{202E}<script>".to_string()),
            Some("</style><script>alert(1)</script>".to_string()),
            Some("#123456;color:red".to_string()),
        );
        assert_eq!(fallback.theme_mode, ThemeMode::Light);
        assert_eq!(fallback.color_theme, "default");
        assert_eq!(fallback.accent_light, "default");
        assert_eq!(fallback.accent_dark, "default");
        assert_eq!(fallback.ui_font, "default");
        assert_eq!(fallback.mono_font, "default");
        assert!(!fallback.boost_contrast);
        assert!(!fallback.backdrop_blur);

        let system = state.settings_set_appearance(
            ThemeMode::System,
            "default",
            false,
            false,
            Some("system".to_string()),
            Some("system".to_string()),
            Some("theme".to_string()),
            Some("default".to_string()),
        );
        assert_eq!(system.ui_font, "system");
        assert_eq!(system.mono_font, "system");
        assert_eq!(system.accent_light, "default");
        assert_eq!(system.accent_dark, "default");
    }

    #[test]
    fn settings_set_zoom_clamps_and_updates_settings_get() {
        let state = AppState::new();
        assert_eq!(state.settings_get().zoom_percent, 100);
        assert_eq!(state.settings_set_zoom(0), 50);
        assert_eq!(state.settings_get().zoom_percent, 50);
        assert_eq!(state.settings_set_zoom(130), 130);
        assert_eq!(state.settings_get().zoom_percent, 130);
        assert_eq!(state.settings_set_zoom(9999), 250);
        assert_eq!(state.settings_get().zoom_percent, 250);
    }

    #[test]
    fn settings_set_language_normalizes_and_rejects_hostile_values() {
        let state = AppState::new();
        assert_eq!(state.settings_get().language, "system");

        let updated = state.settings_set_language(Some("en_gb".to_string()));
        assert_eq!(updated.language, "en-GB");

        let unchanged = state.settings_set_language(None);
        assert_eq!(unchanged.language, "en-GB");

        let alias = state.settings_set_language(Some("zh-hans".to_string()));
        assert_eq!(alias.language, "zh-CN");

        for bad in ["../evil", r"\\server\share\x.json", "ar:ads", ""] {
            let clamped = state.settings_set_language(Some(bad.to_string()));
            assert_eq!(clamped.language, "system", "hostile value: {bad}");
        }
    }

    fn hostile_paths() -> [&'static str; 9] {
        [
            r"\\server\share\file.toml",
            "//server/share/file.toml",
            r"\\?\UNC\server\share\file.toml",
            r"\\.\PhysicalDrive0",
            r"\\?\GLOBALROOT\Device\Mup\a",
            "CON",
            "nul.toml",
            "COM1 .txt",
            "table.toml:Zone.Identifier",
        ]
    }

    #[test]
    fn hostile_paths_blocked_across_table_ct_pointer_and_ext_entrypoints() {
        let state = AppState::new();
        for bad in hostile_paths() {
            let p = Path::new(bad);
            assert!(state.table_open_path(p).is_err(), "table_open_path: {bad}");
            assert!(
                state.table_open_from_outside(bad, true).is_err(),
                "table_open_from_outside: {bad}"
            );
            assert!(state.ct_import_path(p).is_err(), "ct_import_path: {bad}");
            assert!(
                state.pointer_open_path(p).is_err(),
                "pointer_open_path: {bad}"
            );
            assert!(state.ext_add_path(p).is_err(), "ext_add_path: {bad}");
        }
        assert!(state.ext_add_path(Path::new(r"script.rhai:$DATA")).is_err());
        assert!(state.ext_add_path(Path::new(r"LPT9:stream")).is_err());

        // Absolute hostile paths also fail inside `table_open_from_outside` (past `is_absolute`).
        let dir = tempfile::tempdir().unwrap();
        for rel in ["CON.toml", "nul.toml", "table.toml:Zone.Identifier"] {
            let abs = dir.path().join(rel);
            let abs_str = abs.to_string_lossy();
            assert!(
                state.table_open_from_outside(&abs_str, true).is_err(),
                "table_open_from_outside abs: {abs_str}"
            );
        }
    }

    #[test]
    fn symlinks_blocked_across_table_ct_pointer_ext_and_readme() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();

        let real_table = outside.path().join("real.toml");
        std::fs::write(&real_table, "format = 1\nname = \"Real\"\n").unwrap();
        let real_ct = outside.path().join("real.ct");
        std::fs::write(&real_ct, "<CheatTable><CheatEntries/></CheatTable>").unwrap();
        let real_ptr = outside.path().join("real.caelbit-ptr");
        std::fs::write(
            &real_ptr,
            r#"{"kind":"caelbit-pointers","format":1,"process":null,"target":null,"value_type":"u32","paths":[]}"#,
        )
        .unwrap();
        let real_ext = outside.path().join("real.rhai");
        std::fs::write(&real_ext, "fn ok() {}").unwrap();
        let real_md = outside.path().join("secret.md");
        std::fs::write(&real_md, "# Secret\n").unwrap();

        let link_table = dir.path().join("link.toml");
        let link_ct = dir.path().join("link.ct");
        let link_ptr = dir.path().join("link.caelbit-ptr");
        let link_ext = dir.path().join("link.rhai");
        let link_md = dir.path().join("readme.md");
        let link_subdir = dir.path().join("docs");

        #[cfg(unix)]
        let created = std::os::unix::fs::symlink(&real_table, &link_table).is_ok()
            && std::os::unix::fs::symlink(&real_ct, &link_ct).is_ok()
            && std::os::unix::fs::symlink(&real_ptr, &link_ptr).is_ok()
            && std::os::unix::fs::symlink(&real_ext, &link_ext).is_ok()
            && std::os::unix::fs::symlink(&real_md, &link_md).is_ok()
            && std::os::unix::fs::symlink(outside.path(), &link_subdir).is_ok();
        #[cfg(windows)]
        let created = std::os::windows::fs::symlink_file(&real_table, &link_table).is_ok()
            && std::os::windows::fs::symlink_file(&real_ct, &link_ct).is_ok()
            && std::os::windows::fs::symlink_file(&real_ptr, &link_ptr).is_ok()
            && std::os::windows::fs::symlink_file(&real_ext, &link_ext).is_ok()
            && std::os::windows::fs::symlink_file(&real_md, &link_md).is_ok()
            && std::os::windows::fs::symlink_dir(outside.path(), &link_subdir).is_ok();

        if created {
            let state = AppState::new();
            assert!(state.table_open_path(&link_table).is_err());
            assert!(state.ct_import_path(&link_ct).is_err());
            assert!(state.pointer_open_path(&link_ptr).is_err());
            assert!(state.ext_add_path(&link_ext).is_err());

            // Symlinked readme file in table folder must be refused.
            let t_file = dir.path().join("table1.toml");
            std::fs::write(
                &t_file,
                "format = 1\nname = \"T1\"\nreadme = \"readme.md\"\n",
            )
            .unwrap();
            state.table_open_path(&t_file).unwrap();
            let out1 = state.readme(None).unwrap();
            assert!(out1.problem.is_some(), "expected symlink readme rejection");

            // Symlinked subfolder inside table folder must be refused.
            let t_sub = dir.path().join("table2.toml");
            std::fs::write(
                &t_sub,
                "format = 1\nname = \"T2\"\nreadme = \"docs/secret.md\"\n",
            )
            .unwrap();
            state.table_open_path(&t_sub).unwrap();
            let out2 = state.readme(None).unwrap();
            assert!(
                out2.problem.is_some(),
                "expected symlinked subfolder readme rejection"
            );
        }
    }

    #[test]
    fn readme_preserves_missing_file_message_and_enforces_limit() {
        let dir = tempfile::tempdir().unwrap();
        let t_file = dir.path().join("table.toml");
        std::fs::write(
            &t_file,
            "format = 1\nname = \"Test\"\nreadme = \"missing.md\"\n",
        )
        .unwrap();

        let state = AppState::new();
        state.table_open_path(&t_file).unwrap();
        let missing = state.readme(None).unwrap();
        assert_eq!(
            missing.problem.as_deref(),
            Some(
                format!(
                    "The table lists the readme \"missing.md\", but there is no such file in the table's folder ({}).",
                    dir.path().display()
                )
                .as_str()
            )
        );

        let big_md = dir.path().join("big.md");
        let file = std::fs::File::create(&big_md).unwrap();
        file.set_len(readme::MAX_BYTES as u64 + 1024).unwrap();
        drop(file);
        std::fs::write(
            &t_file,
            "format = 1\nname = \"Test\"\nreadme = \"big.md\"\n",
        )
        .unwrap();
        state.table_open_path(&t_file).unwrap();
        let too_big = state.readme(None).unwrap();
        assert!(too_big.problem.as_deref().unwrap().contains("too big"));
    }

    #[test]
    fn pointer_save_path_writes_atomically_and_rejects_hostile_targets() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new();
        {
            let mut p = state.pointers.lock().unwrap();
            p.paths.push(pointer::PointerPath {
                module: "game.exe".into(),
                base_offset: 0x1000,
                offsets: vec![0x18],
            });
            p.dirty = true;
        }
        let target = dir.path().join("saved.caelbit-ptr");
        state.pointer_save_path(&target).unwrap();
        assert!(!state.pointers.lock().unwrap().dirty);

        let reopened = state.pointer_open_path(&target).unwrap();
        assert_eq!(reopened.total, 1);

        for bad in hostile_paths() {
            assert!(state.pointer_save_path(Path::new(bad)).is_err(), "{bad}");
        }
    }
}
