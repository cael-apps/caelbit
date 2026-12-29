//! What the app remembers, and the small operations shared by the window and the background threads.

use caelbit_core::address;
use caelbit_core::multiplier::Multiplier;
use caelbit_core::pack::Packed;
use caelbit_core::pointer::PointerPath;
use caelbit_core::process::{self, MemoryAccess, Proc};
use caelbit_core::scan::ScanSession;
use caelbit_core::script::{Extension, HostCtx};
use caelbit_core::table::{group_path, Entry, FreezeKind, Table};
use caelbit_core::util::Progress;
use caelbit_core::value::{self, ValueType};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Debug, Serialize)]
pub struct AttachInfo {
    pub pid: u32,
    pub name: String,
    pub bits: u32,
    pub modules: usize,
    /// The game engine it is built with, when CaelBit recognises it ("Unity (Mono)").
    pub engine: Option<String>,
}

pub struct Job {
    pub kind: String,
    pub progress: Arc<Progress>,
    pub running: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub started: Instant,
    pub elapsed_ms: u64,
    pub seq: u64,
}

#[derive(Debug, Serialize)]
pub struct JobOut {
    pub kind: String,
    pub running: bool,
    pub done: u64,
    pub total: u64,
    pub stage: String,
    pub error: Option<String>,
    pub message: Option<String>,
    pub elapsed_ms: u64,
    pub seq: u64,
}

/// Where an entry's value lives right now: its main place and its copies.
pub struct Places {
    pub main: Result<u64, String>,
    /// (copy expression, where it points)
    pub copies: Vec<(String, Result<u64, String>)>,
}

impl Places {
    /// Write the same bytes to every place, back to back. Returns (places written, problems).
    /// A place that can't be written is looked at again, to say what is in the way: the game
    /// doesn't have the value right now, or the memory is read-only.
    pub fn write_all(
        &self,
        proc: &dyn MemoryAccess,
        bytes: &[u8],
        name: &str,
    ) -> (usize, Vec<String>) {
        let write = |place: &Result<u64, String>| match place {
            Ok(a) if proc.write(*a, bytes) => Ok(()),
            Ok(a) if proc.read(*a, &mut vec![0; bytes.len()]) => Err(format!(
                "couldn't write to 0x{a:X} (the memory may be read-only)"
            )),
            Ok(a) => Err(not_there("changed", &unreadable(*a))),
            Err(e) => Err(not_there("changed", e)),
        };
        let mut ok = 0;
        let mut problems = Vec::new();
        match write(&self.main) {
            Ok(()) => ok += 1,
            Err(e) => problems.push(format!("{name}: {e}")),
        }
        for (expr, r) in &self.copies {
            match write(r) {
                Ok(()) => ok += 1,
                Err(e) => problems.push(format!("{name}, copy {expr}: {e}")),
            }
        }
        (ok, problems)
    }
}

/// Why there is no value at an address that could be worked out.
pub fn unreadable(addr: u64) -> String {
    format!("Couldn't read memory at 0x{addr:X}")
}

/// What is said when an entry should be changed or frozen (`what`) while it can't be read: the
/// table shows `??` for it then. It comes after the entry's name.
fn not_there(what: &str, why: &str) -> String {
    format!("it can't be read right now, so it wasn't {what}. {why}.")
}

/// The bytes to write for `text` in an entry: never more than the entry is long, and for text and
/// bytes never more than was typed. A text that is shorter than the entry gets the zero that ends
/// it. What lies behind that is left alone, because nothing says it belongs to the text.
/// `typed`: the text was typed by the user, so an entry shown in hex reads it as hex ("FF" = 255).
pub fn encode_for(e: &Entry, text: &str, typed: bool) -> Result<Vec<u8>, String> {
    let vt = e.value_type;
    let hex_text;
    let text = if typed && e.hex && vt.is_numeric() && !vt.is_float() {
        let t = text.trim();
        let (sign, body) = match t.chars().next() {
            Some(c @ ('-' | '+')) => (c.to_string(), &t[1..]),
            _ => (String::new(), t),
        };
        hex_text = if body.to_ascii_lowercase().starts_with("0x") {
            format!("{sign}{body}")
        } else {
            format!("{sign}0x{body}")
        };
        hex_text.as_str()
    } else {
        text
    };
    let mut bytes = e.number_bytes(text).map_err(|err| err.to_string())?;
    match vt {
        ValueType::String => bytes.push(0),
        ValueType::Utf16 => bytes.extend([0, 0]),
        _ => {}
    }
    bytes.truncate(e.byte_len());
    Ok(bytes)
}

/// What a frozen entry keeps from now on, after `bytes` were written to its start.
fn keep_written(frozen: &mut Option<Vec<u8>>, bytes: &[u8]) {
    if let Some(kept) = frozen {
        let n = kept.len().min(bytes.len());
        kept[..n].copy_from_slice(&bytes[..n]);
    }
}

/// Could `text` be meant as a number? (Then what is wrong with it is said as for any number.)
fn looks_like_a_number(text: &str) -> bool {
    value::parse_int_text(text).is_some()
        || value::parse_float_text(text).is_some()
        || value::without_thousands(text).is_some()
}

pub struct RowState {
    pub id: u64,
    /// bytes written every 100 ms while frozen
    pub frozen: Option<Vec<u8>>,
}

pub struct TableState {
    pub table: Table,
    /// The table's file: a table file (`.toml`), or the zip of a one-file table.
    pub path: Option<PathBuf>,
    /// For a one-file table: everything its zip holds, as it was read (and as Save will write
    /// it, with the table file inside replaced). `None` for a table that is a file of its own.
    pub packed: Option<Packed>,
    /// For a one-file table: the scripts that were removed from the table since its file was
    /// last read or saved, by their paths inside. Save leaves them out of the file.
    pub packed_removed: Vec<String>,
    /// The table's name and program as its file has them (as it was opened, or last saved).
    /// What is remembered about the table's extensions goes by these, not by what was typed in
    /// Table details and never saved. `None` for a table that has no file yet.
    pub known_as: Option<(String, Option<String>)>,
    pub dirty: bool,
    pub rows: Vec<RowState>,
    pub next_id: u64,
}

impl Default for TableState {
    fn default() -> Self {
        Self::new()
    }
}

impl TableState {
    pub fn new() -> Self {
        TableState {
            table: Table::default(),
            path: None,
            packed: None,
            packed_removed: Vec::new(),
            known_as: None,
            dirty: false,
            rows: Vec::new(),
            next_id: 1,
        }
    }
    /// Start working with another table. `packed`: what its zip holds, for a one-file table.
    pub fn set_table(&mut self, t: Table, path: Option<PathBuf>, packed: Option<Packed>) {
        self.rows = (0..t.entries.len())
            .map(|i| RowState {
                id: self.next_id + i as u64,
                frozen: None,
            })
            .collect();
        self.next_id += t.entries.len() as u64;
        self.known_as = path.as_ref().map(|_| (t.name.clone(), t.process.clone()));
        self.table = t;
        self.path = path;
        self.packed = packed;
        self.packed_removed.clear();
        self.dirty = false;
    }
    /// What the settings remember this table's extensions under: its name and the program it is
    /// for, as its file has them. `None` for a table that has no file yet: there is nothing to
    /// open again.
    pub fn remembered_as(&self) -> Option<(String, Option<String>)> {
        self.path.as_ref()?;
        self.known_as.clone()
    }
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.rows.iter().position(|r| r.id == id)
    }
    pub fn push(&mut self, e: Entry) -> u64 {
        let at = self.rows.len();
        self.insert(at, e)
    }
    /// Insert an entry at a position in the table; returns its id.
    pub fn insert(&mut self, at: usize, mut e: Entry) -> u64 {
        e.tidy();
        let id = self.next_id;
        self.next_id += 1;
        let at = at.min(self.rows.len());
        self.table.entries.insert(at, e);
        self.rows.insert(at, RowState { id, frozen: None });
        self.dirty = true;
        id
    }
    pub fn dir(&self) -> Option<PathBuf> {
        self.path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
    }
    /// Where an extension file listed in the table lives on disk.
    pub fn ext_path(&self, file: &str) -> PathBuf {
        let p = Path::new(file);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            match self.dir() {
                Some(d) => d.join(p),
                None => p.to_path_buf(),
            }
        }
    }
}

/// Where an extension's script is read from.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptSource {
    /// A script file on disk.
    File(PathBuf),
    /// A script inside a one-file table: the zip file, and the script's path inside it.
    Packed { zip: PathBuf, inner: String },
    /// The table lists a place on another computer, as it is written here. It is never read:
    /// Windows signs in to a computer it reads from, and a table can come from anyone.
    Elsewhere(String),
}

/// Does this path, as a table lists it, lead to another computer or a raw device namespace?
/// Those are never read: Windows signs in to a computer it reads from, and a table can come
/// from anyone.
pub fn leads_elsewhere(file: &str) -> bool {
    caelbit_core::util::is_unc_or_device_path_str(file)
}

static WEBKIT_COMPOSITING_ENV_SET: AtomicBool = AtomicBool::new(false);

/// Records that CaelBit itself set `WEBKIT_DISABLE_COMPOSITING_MODE` at startup so child
/// processes do not inherit our process-local WebKit GPU preference.
pub fn mark_webkit_compositing_env_set() {
    WEBKIT_COMPOSITING_ENV_SET.store(true, Ordering::Release);
}

/// Strips `WEBKIT_DISABLE_COMPOSITING_MODE` from a child `Command` if CaelBit set it.
pub fn scrub_child_env(cmd: &mut std::process::Command) {
    if WEBKIT_COMPOSITING_ENV_SET.load(Ordering::Acquire) {
        cmd.env_remove("WEBKIT_DISABLE_COMPOSITING_MODE");
    }
}

impl ScriptSource {
    /// How it is shown to the user, and what the window knows it by: a file's path, or for a
    /// script in a one-file table its name inside and the file it is in.
    pub fn shown(&self) -> String {
        match self {
            ScriptSource::File(path) => path.display().to_string(),
            ScriptSource::Packed { zip, inner } => format!("{inner} in {}", zip.display()),
            ScriptSource::Elsewhere(file) => file.clone(),
        }
    }
}

/// One of the table's extensions, in the table's order.
pub struct ExtSlot {
    /// The script as the table lists it.
    pub file: String,
    pub source: ScriptSource,
    /// What it is called where it is shown: the name the table gives it, or its file's name.
    pub name: String,
    /// The table's line about what it does.
    pub about: Option<String>,
    /// The table says its entries can't work without it.
    pub needed: bool,
    /// The readme the table names for it, as the table file lists it.
    pub readme: Option<String>,
    pub ext: Option<Extension>,
    pub error: Option<String>,
}

/// What was last chosen for one of a table's extensions.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
pub struct Chosen {
    /// Turned on, or turned off.
    pub on: bool,
    /// The fingerprint of the script's text when it was chosen ([`fingerprint`]). A remembered
    /// "on" holds only while the script is still that text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
}

/// What was chosen for the extensions of one table.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
struct ChosenFor {
    /// The table's name, as its file has it.
    table: String,
    /// The program the table is for, in lower case; empty for a table that names none.
    program: String,
    /// For each extension, by the file the table lists it under ("/" between folders).
    extensions: std::collections::BTreeMap<String, Chosen>,
}

/// How many tables CaelBit remembers extension choices for. They go by the table's name and
/// program, not by a file, so there is no telling which are still in use: the ones used longest
/// ago are dropped.
pub const REMEMBERED_TABLES: usize = 200;
/// How many extensions are remembered for one table.
pub const REMEMBERED_EXTENSIONS: usize = 100;

/// For each table, what was last chosen for each of its extensions: on or off. A table is known
/// by its name and the program it is for, both written in the table file, and not by where its
/// file is: the next version of a table, a copy in another folder, and the folder and one-file
/// forms of one table share what was chosen. The table used last is the last in the list.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
#[serde(transparent)]
pub struct RememberedTables(Vec<ChosenFor>);

impl RememberedTables {
    fn key(table: &str, program: Option<&str>) -> (String, String) {
        (
            table.trim().to_string(),
            program.unwrap_or("").trim().to_lowercase(),
        )
    }

    /// The file a table lists an extension under, the way it is kept here.
    pub fn file_key(file: &str) -> String {
        file.trim().replace('\\', "/")
    }

    fn position(&self, table: &str, program: Option<&str>) -> Option<usize> {
        let (table, program) = Self::key(table, program);
        self.0
            .iter()
            .position(|t| t.table == table && t.program == program)
    }

    /// What was chosen for the extensions of this table, by the file each is listed under.
    pub fn get(
        &self,
        table: &str,
        program: Option<&str>,
    ) -> Option<&std::collections::BTreeMap<String, Chosen>> {
        self.position(table, program).map(|i| &self.0[i].extensions)
    }

    /// Remember a choice for one extension of a table. `text`: the script's fingerprint.
    /// `listed`: the files the table lists now; when a table's list is full, what it no longer
    /// lists goes first.
    pub fn set(
        &mut self,
        table: &str,
        program: Option<&str>,
        file: &str,
        on: bool,
        text: &str,
        listed: &[String],
    ) {
        let mut kept = match self.position(table, program) {
            Some(i) => self.0.remove(i),
            None => {
                let (table, program) = Self::key(table, program);
                ChosenFor {
                    table,
                    program,
                    extensions: Default::default(),
                }
            }
        };
        kept.extensions.insert(
            Self::file_key(file),
            Chosen {
                on,
                text: text.to_string(),
            },
        );
        let listed: Vec<String> = listed.iter().map(|f| Self::file_key(f)).collect();
        while kept.extensions.len() > REMEMBERED_EXTENSIONS {
            let gone = kept
                .extensions
                .keys()
                .find(|k| !listed.contains(k))
                .or_else(|| kept.extensions.keys().next())
                .cloned();
            match gone {
                Some(k) => drop(kept.extensions.remove(&k)),
                None => break,
            }
        }
        // the table used last goes to the end; the ones used longest ago make room
        self.0.push(kept);
        let over = self.0.len().saturating_sub(REMEMBERED_TABLES);
        self.0.drain(..over);
    }

    /// A table's file now has another name or program: what was chosen for the table goes along.
    /// Anything that was remembered under the new name makes way. Says whether anything moved.
    pub fn rename(&mut self, from: (&str, Option<&str>), to: (&str, Option<&str>)) -> bool {
        let (table, program) = Self::key(to.0, to.1);
        if Self::key(from.0, from.1) == (table.clone(), program.clone()) {
            return false;
        }
        let Some(i) = self.position(from.0, from.1) else {
            return false;
        };
        let mut kept = self.0.remove(i);
        if let Some(j) = self.position(to.0, to.1) {
            self.0.remove(j);
        }
        kept.table = table;
        kept.program = program;
        self.0.push(kept);
        true
    }

    /// The table was used again: it is the newest in the list. Says whether anything moved.
    pub fn touch(&mut self, table: &str, program: Option<&str>) -> bool {
        match self.position(table, program) {
            Some(i) if i + 1 < self.0.len() => {
                let kept = self.0.remove(i);
                self.0.push(kept);
                true
            }
            _ => false,
        }
    }

    /// How many tables something is remembered for.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'de> serde::Deserialize<'de> for RememberedTables {
    /// Read whatever the settings file holds there. Nothing in it can make reading the file
    /// fail: what doesn't make sense is left out.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let any: serde_json::Value = serde::Deserialize::deserialize(d)?;
        let mut out = Vec::new();
        for t in any.as_array().into_iter().flatten() {
            let Some(table) = t.get("table").and_then(|v| v.as_str()) else {
                continue;
            };
            let program = t.get("program").and_then(|v| v.as_str()).unwrap_or("");
            let mut extensions = std::collections::BTreeMap::new();
            for (file, c) in t
                .get("extensions")
                .and_then(|v| v.as_object())
                .into_iter()
                .flatten()
            {
                let Some(on) = c.get("on").and_then(|v| v.as_bool()) else {
                    continue;
                };
                let text = c
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                extensions.insert(Self::file_key(file), Chosen { on, text });
            }
            let (table, program) = Self::key(table, Some(program));
            out.push(ChosenFor {
                table,
                program,
                extensions,
            });
        }
        let over = out.len().saturating_sub(REMEMBERED_TABLES);
        out.drain(..over);
        Ok(RememberedTables(out))
    }
}

/// The fingerprint of a script's text: the same for the same text, and as good as never the same
/// for another (SHA-256, written in hex). CaelBit keeps it with a choice to notice when a script
/// is no longer the one that was chosen for.
pub fn fingerprint(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub struct PointerState {
    pub paths: Vec<PointerPath>,
    pub target: Option<u64>,
    pub value_type: ValueType,
    /// results that haven't been saved to a file since they last changed
    pub dirty: bool,
    /// program the scan was made in
    pub process: Option<String>,
}

impl PointerState {
    /// There are chains that haven't been saved to a file.
    pub fn unsaved(&self) -> bool {
        self.dirty && !self.paths.is_empty()
    }
}

/// What was at one address before CaelBit wrote to it.
#[derive(Clone, Debug)]
pub struct ChangeItem {
    pub entry: Option<u64>,
    /// the entry's main place (its old bytes become the frozen value when restored)
    pub main: bool,
    pub addr: u64,
    /// how to show the bytes
    pub value_type: ValueType,
    pub multiplier: Option<Multiplier>,
    pub old: Vec<u8>,
    /// what was there right after the change (filled in by `record_change`)
    pub new: Vec<u8>,
}

impl ChangeItem {
    /// What was there before the change, the way the table showed it.
    fn was(&self) -> String {
        match &self.multiplier {
            Some(m) => m.decode(self.value_type, &self.old),
            None => value::decode(self.value_type, &self.old, false),
        }
    }
}

/// One change CaelBit made (one "Set value", one hotkey press, one write from the results...).
#[derive(Clone, Debug)]
pub struct Change {
    pub id: u64,
    pub items: Vec<ChangeItem>,
}

fn yes() -> bool {
    true
}

/// Read one setting that may hold anything, because the file can be changed by hand. A value that
/// doesn't fit gives the setting's usual value instead of an error, so one odd line can't cost
/// the user all their other settings.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let any: serde_json::Value = serde::Deserialize::deserialize(d)?;
    Ok(serde_json::from_value(any).unwrap_or_default())
}

/// The columns of the table of entries, by the names the settings file uses, in the order they
/// have unless the user moved them.
pub const TABLE_COLUMNS: [&str; 7] = [
    "freeze", "name", "type", "value", "address", "hotkeys", "notes",
];
/// The columns the table shows unless the user chose others.
pub const USUAL_COLUMNS: [&str; 5] = ["freeze", "name", "type", "value", "notes"];
/// The columns shown before 0.13.0 unless the user chose others. The settings file from then says
/// nothing about an order.
const USUAL_BEFORE_0_13: [&str; 4] = ["freeze", "name", "value", "notes"];
/// A column the user dragged is at least and at most this many pixels wide.
pub const COLUMN_WIDTH: (u32, u32) = (40, 2000);

/// Which columns the table of entries shows, in which order, and how wide the user made them.
/// They belong to the person, not to a table, so they live here and not in the table file.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ColumnSettings {
    /// The columns shown, in the order they have. Name is always among them: the group headings
    /// are in it.
    pub shown: Vec<String>,
    /// All the columns in the order the user gave them, so that one that isn't shown comes back
    /// where it was.
    pub order: Vec<String>,
    /// Widths in pixels of the columns the user dragged. A column that isn't here has its usual
    /// width, which the window works out.
    pub widths: std::collections::BTreeMap<String, u32>,
}

impl Default for ColumnSettings {
    fn default() -> Self {
        ColumnSettings {
            shown: USUAL_COLUMNS.iter().map(|c| c.to_string()).collect(),
            order: TABLE_COLUMNS.iter().map(|c| c.to_string()).collect(),
            widths: Default::default(),
        }
    }
}

impl ColumnSettings {
    /// A choice of columns brought into shape. Names that aren't columns are dropped, Name is
    /// always shown, and the order has every column once: one it doesn't name goes behind the
    /// column it usually follows. A width is kept for a column that exists
    /// and can be dragged (Freeze can't), as whole pixels within [`COLUMN_WIDTH`].
    pub fn tidy(
        shown: &[String],
        order: &[String],
        widths: impl IntoIterator<Item = (String, f64)>,
    ) -> Self {
        let mut all: Vec<String> = Vec::new();
        for c in order {
            if TABLE_COLUMNS.contains(&c.as_str()) && !all.contains(c) {
                all.push(c.clone());
            }
        }
        for (i, c) in TABLE_COLUMNS.iter().enumerate() {
            if !all.iter().any(|a| a == c) {
                // (the usual column before it is in the list by now)
                let before = i
                    .checked_sub(1)
                    .and_then(|i| all.iter().position(|a| a == TABLE_COLUMNS[i]));
                all.insert(before.map_or(0, |at| at + 1), c.to_string());
            }
        }
        let shown = all
            .iter()
            .filter(|c| *c == "name" || shown.contains(c))
            .cloned()
            .collect();
        let widths = widths
            .into_iter()
            .filter(|(name, w)| {
                name != "freeze" && TABLE_COLUMNS.contains(&name.as_str()) && w.is_finite()
            })
            .map(|(name, w)| {
                (
                    name,
                    w.round()
                        .clamp(COLUMN_WIDTH.0 as f64, COLUMN_WIDTH.1 as f64)
                        as u32,
                )
            })
            .collect();
        ColumnSettings {
            shown,
            order: all,
            widths,
        }
    }

    /// Read whatever the settings file holds under "columns". Nothing in there can make reading
    /// the file fail: what doesn't make sense is left out.
    fn from_json(any: &serde_json::Value) -> Self {
        let list = |key: &str| -> Option<Vec<String>> {
            let list = any.get(key)?.as_array()?;
            let names = list.iter().filter_map(|n| n.as_str().map(str::to_string));
            Some(names.collect())
        };
        let order = list("order");
        // no list of columns (or something that isn't a list): the usual ones. The
        // same for the usual ones of an older CaelBit: they were saved with the first width the user
        // dragged, and say nothing about a choice.
        let shown = list("shown")
            .filter(|shown| order.is_some() || *shown != USUAL_BEFORE_0_13)
            .unwrap_or_else(|| USUAL_COLUMNS.iter().map(|c| c.to_string()).collect());
        let widths = any
            .get("widths")
            .and_then(|w| w.as_object())
            .into_iter()
            .flatten()
            .filter_map(|(name, w)| Some((name.clone(), w.as_f64()?)));
        ColumnSettings::tidy(&shown, &order.unwrap_or_default(), widths)
    }
}

impl<'de> serde::Deserialize<'de> for ColumnSettings {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let any: serde_json::Value = serde::Deserialize::deserialize(d)?;
        Ok(ColumnSettings::from_json(&any))
    }
}

/// What CaelBit does with the extensions a table comes with, at the moment the table is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtOnOpen {
    /// Ask whether to turn them on. This is what CaelBit does unless Settings says otherwise.
    #[default]
    Ask,
    /// Turn them on without asking.
    On,
    /// Leave them off, to be turned on in the Extensions tab.
    Off,
}

/// Which brightness polarity the window uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    /// Follow the operating system's light or dark setting.
    #[default]
    System,
    Light,
    Dark,
}

/// Normalize a color theme identifier (built-in or user custom CSS slug), falling back to
/// `"default"` for anything empty, overly long, or containing unsafe characters.
pub fn sanitize_color_theme(raw: &str) -> String {
    let clean = raw.trim().to_ascii_lowercase();
    if !clean.is_empty()
        && clean.len() <= 64
        && clean
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        clean
    } else {
        "default".to_string()
    }
}

/// Persisted window placement (physical pixels) for monitor-clamped geometry restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowGeometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

fn default_color_theme() -> String {
    "default".to_string()
}

fn lenient_color_theme<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let any: serde_json::Value = serde::Deserialize::deserialize(d)?;
    match any {
        serde_json::Value::String(s) => Ok(sanitize_color_theme(&s)),
        _ => Ok(default_color_theme()),
    }
}

fn default_language() -> String {
    "system".to_string()
}

fn lenient_language<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let any: serde_json::Value = serde::Deserialize::deserialize(d)?;
    match any {
        serde_json::Value::String(s) => Ok(cael_core::i18n::sanitize_config_language(&s)),
        _ => Ok(default_language()),
    }
}

fn default_font_pref() -> String {
    cael_core::fonts::FONT_VALUE_DEFAULT.to_string()
}

fn lenient_font_pref<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let any: serde_json::Value = serde::Deserialize::deserialize(d)?;
    match any {
        serde_json::Value::String(s) => Ok(cael_core::fonts::sanitize_font_pref(&s)),
        _ => Ok(default_font_pref()),
    }
}

fn default_accent_pref() -> String {
    cael_core::themes::ACCENT_VALUE_DEFAULT.to_string()
}

fn lenient_accent_pref<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let any: serde_json::Value = serde::Deserialize::deserialize(d)?;
    match any {
        serde_json::Value::String(s) => Ok(cael_core::themes::sanitize_accent_pref(&s)),
        _ => Ok(default_accent_pref()),
    }
}

/// Allowed UI zoom range as whole percentages (50%–250%).
pub const ZOOM_PERCENT: (u16, u16) = (50, 250);

fn default_zoom_percent() -> u16 {
    100
}

fn lenient_zoom_percent<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let any: serde_json::Value = serde::Deserialize::deserialize(d)?;
    match any.as_u64() {
        Some(v) if (1..=u16::MAX as u64).contains(&v) => {
            Ok((v as u16).clamp(ZOOM_PERCENT.0, ZOOM_PERCENT.1))
        }
        _ => Ok(default_zoom_percent()),
    }
}

/// Synchronized window appearance state returned to the frontend.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AppearanceSyncOut {
    pub theme_mode: ThemeMode,
    pub color_theme: String,
    pub accent_light: String,
    pub accent_dark: String,
    pub ui_font: String,
    pub mono_font: String,
    pub boost_contrast: bool,
    pub backdrop_blur: bool,
    /// Resolved concrete polarity: strictly `"light"` or `"dark"`.
    pub resolved_theme: String,
    pub system_dark: bool,
}

/// CaelBit's own settings, kept in a small JSON file in the user's app-data folder.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    /// After opening a table, offer to attach to the program it's for (if it's running).
    #[serde(default = "yes")]
    pub ask_attach_on_open: bool,
    /// After attaching to a program, offer to open the table last used with it.
    #[serde(default = "yes")]
    pub ask_open_on_attach: bool,
    /// Last table used with each program (program file name in lower case -> table file).
    #[serde(default)]
    pub tables: std::collections::BTreeMap<String, PathBuf>,
    /// The Claude connection (off by default).
    #[serde(default)]
    pub claude: ClaudeSettings,
    /// How often frozen values are rewritten, in milliseconds (100 is 10 times a second).
    /// Read it with [`Settings::freeze_ms`], which keeps it within [`FREEZE_MS`].
    #[serde(default = "default_freeze_ms")]
    pub freeze_ms: u32,
    /// How often the window reads the table's values again, in milliseconds.
    /// Read it with [`Settings::refresh_ms`], which keeps it within [`REFRESH_MS`].
    #[serde(default = "default_refresh_ms")]
    pub refresh_ms: u32,
    /// What to do with a table's extensions when the table is opened: "ask", "on" or "off".
    #[serde(default, deserialize_with = "lenient")]
    pub extensions_on_open: ExtOnOpen,
    /// The columns the table of entries shows, their order, and the widths the user dragged them
    /// to.
    #[serde(default)]
    pub columns: ColumnSettings,
    /// Whether the window stays on top of the others.
    #[serde(default, deserialize_with = "lenient")]
    pub on_top: bool,
    /// For each table, which of its extensions were last turned on and which off.
    #[serde(default)]
    pub table_extensions: RememberedTables,
    /// Window polarity mode: "system", "light", or "dark".
    #[serde(default, deserialize_with = "lenient")]
    pub theme_mode: ThemeMode,
    /// Built-in color theme identifier ("default" or "high-contrast").
    #[serde(
        default = "default_color_theme",
        deserialize_with = "lenient_color_theme"
    )]
    pub color_theme: String,
    /// Per-mode Light accent preference ("default", preset ID, or normalized `#rrggbb`).
    #[serde(
        default = "default_accent_pref",
        deserialize_with = "lenient_accent_pref"
    )]
    pub accent_light: String,
    /// Per-mode Dark accent preference ("default", preset ID, or normalized `#rrggbb`).
    #[serde(
        default = "default_accent_pref",
        deserialize_with = "lenient_accent_pref"
    )]
    pub accent_dark: String,
    /// Extra UI contrast boost flag.
    #[serde(default, deserialize_with = "lenient")]
    pub boost_contrast: bool,
    /// Modal backdrop blur flag (off by default).
    #[serde(default, deserialize_with = "lenient")]
    pub backdrop_blur: bool,
    /// Opt-in WebView GPU hardware acceleration (off by default; takes effect on restart).
    #[serde(default, deserialize_with = "lenient")]
    pub gpu_acceleration: bool,
    /// Opt-in status-bar RAM metrics display (off by default; zero polling when off).
    #[serde(default, deserialize_with = "lenient")]
    pub show_ram_metrics: bool,
    /// Display language preference ("system" or canonical BCP 47 tag).
    #[serde(default = "default_language", deserialize_with = "lenient_language")]
    pub language: String,
    /// UI font preference ("default", "system", or sanitized font family name).
    #[serde(default = "default_font_pref", deserialize_with = "lenient_font_pref")]
    pub ui_font: String,
    /// Monospace font preference ("default", "system", or sanitized font family name).
    #[serde(default = "default_font_pref", deserialize_with = "lenient_font_pref")]
    pub mono_font: String,
    /// UI zoom percentage for `#main` (clamped to [`ZOOM_PERCENT`], default 100).
    #[serde(
        default = "default_zoom_percent",
        deserialize_with = "lenient_zoom_percent"
    )]
    pub zoom_percent: u16,
    /// Last restored window geometry in physical pixels (omitted from frontend state payload).
    #[serde(default, deserialize_with = "lenient")]
    pub window_geometry: Option<WindowGeometry>,
}

/// Frozen values are rewritten between 100 and 10 times a second (fastest, slowest in milliseconds).
pub const FREEZE_MS: (u32, u32) = (10, 100);
/// The table's shown values are refreshed between 10 times and once a second.
pub const REFRESH_MS: (u32, u32) = (100, 1000);

fn default_freeze_ms() -> u32 {
    100
}
fn default_refresh_ms() -> u32 {
    300
}

impl Settings {
    pub fn freeze_ms(&self) -> u32 {
        self.freeze_ms.clamp(FREEZE_MS.0, FREEZE_MS.1)
    }
    pub fn refresh_ms(&self) -> u32 {
        self.refresh_ms.clamp(REFRESH_MS.0, REFRESH_MS.1)
    }
    pub fn zoom_percent(&self) -> u16 {
        self.zoom_percent.clamp(ZOOM_PERCENT.0, ZOOM_PERCENT.1)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            ask_attach_on_open: true,
            ask_open_on_attach: true,
            tables: Default::default(),
            claude: Default::default(),
            freeze_ms: default_freeze_ms(),
            refresh_ms: default_refresh_ms(),
            extensions_on_open: ExtOnOpen::default(),
            columns: ColumnSettings::default(),
            on_top: false,
            table_extensions: RememberedTables::default(),
            theme_mode: ThemeMode::System,
            color_theme: default_color_theme(),
            accent_light: default_accent_pref(),
            accent_dark: default_accent_pref(),
            boost_contrast: false,
            backdrop_blur: false,
            gpu_acceleration: false,
            show_ram_metrics: false,
            language: default_language(),
            ui_font: default_font_pref(),
            mono_font: default_font_pref(),
            zoom_percent: default_zoom_percent(),
            window_geometry: None,
        }
    }
}

/// The port the Claude connection listens on unless the user picks another.
pub const DEFAULT_CLAUDE_PORT: u16 = 47821;

fn default_claude_port() -> u16 {
    DEFAULT_CLAUDE_PORT
}

/// How Claude may connect to CaelBit (the connection itself lives in the `caelbit-mcp` crate).
/// It is off unless the user switches it on.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClaudeSettings {
    #[serde(default)]
    pub enabled: bool,
    /// Port on 127.0.0.1.
    #[serde(default = "default_claude_port")]
    pub port: u16,
    /// The key a client has to send. Empty until the connection is first switched on.
    #[serde(default)]
    pub token: String,
}

impl Default for ClaudeSettings {
    fn default() -> Self {
        ClaudeSettings {
            enabled: false,
            port: DEFAULT_CLAUDE_PORT,
            token: String::new(),
        }
    }
}

/// How many changes are remembered for undo.
pub const JOURNAL_LEN: usize = 200;

/// Result of a write: an optional warning (some places failed) and the change id for undo.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct WriteOut {
    pub warning: Option<String>,
    pub change: Option<u64>,
}

pub struct AppState {
    pub host: Arc<HostCtx>,
    pub info: Mutex<Option<AttachInfo>>,
    pub scan: Mutex<Option<ScanSession>>,
    pub scan_busy: Mutex<bool>,
    pub job: Mutex<Option<Job>>,
    pub table: Mutex<TableState>,
    pub pointers: Mutex<PointerState>,
    pub exts: Mutex<Vec<ExtSlot>>,
    /// Held while an extension is being turned on, so that two calls for the same extension
    /// can't both read and start its script. (Taken before `table` and `exts`, never after.)
    pub(crate) ext_gate: Mutex<()>,
    job_seq: AtomicU64,
    detach_lock: Mutex<()>,
    pub close_requested_at: Mutex<Option<Instant>>,
    pub journal: Mutex<std::collections::VecDeque<Change>>,
    change_seq: AtomicU64,
    pub settings: Mutex<Settings>,
    settings_path: Mutex<Option<PathBuf>>,
    /// Counts changes made from outside the window (by Claude), so the window knows to reload.
    external_rev: AtomicU64,
    /// Counts tables opened from outside the window: then it is another table, not a changed one.
    tables_opened: AtomicU64,
    /// The person has a dialog open in the window, or is typing a value. Both belong to the table
    /// that is open, so it isn't replaced from outside meanwhile. The window says so with every
    /// status check.
    window_busy: AtomicBool,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new() -> Self {
        AppState {
            host: HostCtx::new(),
            info: Mutex::new(None),
            scan: Mutex::new(None),
            scan_busy: Mutex::new(false),
            job: Mutex::new(None),
            table: Mutex::new(TableState::new()),
            pointers: Mutex::new(PointerState {
                paths: Vec::new(),
                target: None,
                value_type: ValueType::U32,
                dirty: false,
                process: None,
            }),
            exts: Mutex::new(Vec::new()),
            ext_gate: Mutex::new(()),
            job_seq: AtomicU64::new(0),
            detach_lock: Mutex::new(()),
            close_requested_at: Mutex::new(None),
            journal: Mutex::new(std::collections::VecDeque::new()),
            change_seq: AtomicU64::new(0),
            settings: Mutex::new(Settings::default()),
            settings_path: Mutex::new(None),
            external_rev: AtomicU64::new(0),
            tables_opened: AtomicU64::new(0),
            window_busy: AtomicBool::new(false),
        }
    }

    pub fn proc(&self) -> Option<Proc> {
        self.host.proc.read().unwrap().clone()
    }

    pub fn require_proc(&self) -> Result<Proc, String> {
        self.proc()
            .ok_or_else(|| "Choose a program first (the button at the top left).".to_string())
    }

    /// Whether `proc` is still the program CaelBit works with. What was read from a program that
    /// has closed since must not be kept for the next one: the same address means something else
    /// there. `detach` lets go of the program before it clears what is kept, so whoever asks this
    /// with the lock on that held can't store something behind it.
    fn still_with(&self, proc: &Proc) -> bool {
        self.proc().is_some_and(|now| Arc::ptr_eq(&now, proc))
    }

    pub fn log(&self, level: &str, text: &str) {
        self.host.log("CaelBit", level, text);
    }

    pub fn resolve_entry(&self, proc: &dyn MemoryAccess, e: &Entry) -> anyhow::Result<u64> {
        let mut ctx = self.host.addr.lock().unwrap();
        address::resolve(
            proc,
            &mut ctx,
            e.address.as_deref(),
            e.pattern.as_ref(),
            &e.offsets_i64(),
        )
    }

    /// Resolve and read an entry: (address, bytes or error).
    pub fn read_entry(
        &self,
        proc: &dyn MemoryAccess,
        e: &Entry,
    ) -> (Option<u64>, Result<Vec<u8>, String>) {
        match self.resolve_entry(proc, e) {
            Err(err) => (None, Err(err.to_string())),
            Ok(a) => {
                let mut b = vec![0u8; e.byte_len()];
                if proc.read(a, &mut b) {
                    (Some(a), Ok(b))
                } else {
                    (Some(a), Err(unreadable(a)))
                }
            }
        }
    }

    /// Resolve an entry's main place and all its copies.
    pub fn resolve_places(&self, proc: &dyn MemoryAccess, e: &Entry) -> Places {
        let mut ctx = self.host.addr.lock().unwrap();
        let main = address::resolve(
            proc,
            &mut ctx,
            e.address.as_deref(),
            e.pattern.as_ref(),
            &e.offsets_i64(),
        )
        .map_err(|err| err.to_string());
        let copies = e
            .copies
            .iter()
            .map(|c| {
                (
                    c.clone(),
                    address::eval_expr(proc, &ctx, c).map_err(|err| err.to_string()),
                )
            })
            .collect();
        Places { main, copies }
    }

    pub fn start_job(&self, kind: &str) -> Result<Arc<Progress>, String> {
        let mut g = self.job.lock().unwrap();
        if let Some(j) = g.as_ref() {
            if j.running {
                return Err(format!(
                    "Wait for the current {} to finish (or cancel it).",
                    j.kind.replace('_', " ")
                ));
            }
        }
        let progress = Arc::new(Progress::new());
        let seq = self.job_seq.fetch_add(1, Ordering::Relaxed) + 1;
        *g = Some(Job {
            kind: kind.to_string(),
            progress: progress.clone(),
            running: true,
            error: None,
            message: None,
            started: Instant::now(),
            elapsed_ms: 0,
            seq,
        });
        Ok(progress)
    }

    pub fn finish_job(&self, result: Result<String, String>) {
        let mut g = self.job.lock().unwrap();
        if let Some(j) = g.as_mut() {
            j.running = false;
            j.elapsed_ms = j.started.elapsed().as_millis() as u64;
            match result {
                Ok(m) => j.message = Some(m),
                Err(e) => j.error = Some(e),
            }
        }
    }

    pub fn job_out(&self) -> Option<JobOut> {
        let g = self.job.lock().unwrap();
        g.as_ref().map(|j| JobOut {
            kind: j.kind.clone(),
            running: j.running,
            done: j.progress.done(),
            total: j.progress.total(),
            stage: j.progress.stage(),
            error: j.error.clone(),
            message: j.message.clone(),
            elapsed_ms: if j.running {
                j.started.elapsed().as_millis() as u64
            } else {
                j.elapsed_ms
            },
            seq: j.seq,
        })
    }

    /// Forget the attached program (it closed, or the user detached).
    pub fn detach(&self, reason: Option<&str>) {
        let _one_at_a_time = self.detach_lock.lock().unwrap();
        if self.proc().is_none() {
            return;
        }
        {
            // Let extensions clean up while they can still reach the program. They are held until
            // it is gone, so that no `on_tick` runs after an `on_detach`.
            let mut exts = self.exts.lock().unwrap();
            for ext in exts.iter_mut().filter_map(|slot| slot.ext.as_mut()) {
                if let Err(e) = ext.detached() {
                    self.host.log(&ext.name, "error", &format!("{e:#}"));
                }
            }
            *self.host.proc.write().unwrap() = None;
        }
        *self.info.lock().unwrap() = None;
        *self.scan.lock().unwrap() = None;
        self.journal.lock().unwrap().clear();
        // Frozen bytes belong to the program they were read from. Kept, they would be written into
        // the next one that is chosen.
        let unfrozen = {
            let mut ts = self.table.lock().unwrap();
            let rows = ts.rows.iter_mut();
            rows.filter_map(|r| r.frozen.take()).count()
        };
        let mut said: Vec<String> = reason.map(str::to_string).into_iter().collect();
        match unfrozen {
            0 => {}
            1 => said.push("1 entry is no longer frozen.".into()),
            n => said.push(format!("{n} entries are no longer frozen.")),
        }
        if !said.is_empty() {
            self.log("warn", &said.join(". "));
        }
    }

    fn entries_by_id(&self, ids: &[u64]) -> Vec<(u64, Entry)> {
        let ts = self.table.lock().unwrap();
        let mut found: Vec<(usize, u64)> = ids
            .iter()
            .filter_map(|id| ts.index_of(*id).map(|i| (i, *id)))
            .collect();
        found.sort();
        found.dedup();
        found
            .into_iter()
            .map(|(i, id)| (id, ts.table.entries[i].clone()))
            .collect()
    }

    pub fn set_freeze(&self, id: u64, on: bool) -> Result<(), String> {
        let entry = {
            let ts = self.table.lock().unwrap();
            let i = ts.index_of(id).ok_or("That entry no longer exists")?;
            ts.table.entries[i].clone()
        };
        let read = if on {
            let proc = self.require_proc()?;
            let bytes = self.read_entry(proc.as_ref(), &entry).1;
            let bytes = bytes.map_err(|why| not_there("frozen", &why))?;
            Some((proc, bytes))
        } else {
            None
        };
        let mut ts = self.table.lock().unwrap();
        let frozen = match read {
            Some((from, _)) if !self.still_with(&from) => {
                return Err("The program closed before this could be frozen.".into())
            }
            Some((_, bytes)) => Some(bytes),
            None => None,
        };
        if let Some(i) = ts.index_of(id) {
            ts.rows[i].frozen = frozen;
        }
        Ok(())
    }

    /// Freeze or unfreeze several entries. `Ok(Some(text))` means some of them didn't work.
    pub fn set_freeze_many(&self, ids: &[u64], on: bool) -> Result<Option<String>, String> {
        let entries = self.entries_by_id(ids);
        if entries.is_empty() {
            return Err("Those entries no longer exist".into());
        }
        let mut problems = Vec::new();
        let mut ok = 0;
        for (id, e) in &entries {
            match self.set_freeze(*id, on) {
                Ok(()) => ok += 1,
                Err(err) => problems.push(format!("{}: {err}", e.name)),
            }
        }
        summarize(ok, problems, "Some entries couldn't be frozen")
    }

    /// Write `text` to several entries (each with its own value type), including all their copies.
    /// Everything is resolved first and then written back to back, so the game has no time to copy
    /// values around in between. `Ok(Some(text))` means some places couldn't be written.
    pub fn set_values(&self, ids: &[u64], text: &str) -> Result<WriteOut, String> {
        self.set_values_from(ids, text, true)
    }

    /// Write a number to several entries, read the way a number is written on a list of names
    /// for values: an ordinary number, or hex with "0x" in front, also for an entry shown in hex,
    /// and never as a name.
    pub fn set_numbers(&self, ids: &[u64], number: &str) -> Result<WriteOut, String> {
        self.set_values_from(ids, number, false)
    }

    fn set_values_from(&self, ids: &[u64], text: &str, typed: bool) -> Result<WriteOut, String> {
        let proc = self.require_proc()?;
        let entries = self.entries_by_id(ids);
        if entries.is_empty() {
            return Err("Those entries no longer exist".into());
        }
        // Typed text can be a name: an entry whose list has that name takes the name's number.
        // Each entry reads the text with its own list: (does it have a list, the number the text
        // names on it). Text that wasn't typed is a number already, and is never read as a name.
        let named: Vec<(bool, Option<String>)> = {
            let ts = self.table.lock().unwrap();
            entries
                .iter()
                .map(|(_, e)| {
                    (
                        typed && ts.table.values_of(e).is_some(),
                        if typed {
                            ts.table.value_for_name(e, text).map(str::to_string)
                        } else {
                            None
                        },
                    )
                })
                .collect()
        };
        let mut problems = Vec::new();
        let mut batch = Vec::new();
        for ((id, e), (has_list, number)) in entries.into_iter().zip(named) {
            // (a number on a list is an ordinary number, also for an entry shown in hex)
            let bytes = match number {
                Some(number) => encode_for(&e, &number, false),
                None => encode_for(&e, text, typed),
            };
            match bytes {
                Ok(bytes) => {
                    let places = self.resolve_places(proc.as_ref(), &e);
                    batch.push((id, e, places, bytes));
                }
                Err(_) if has_list && !looks_like_a_number(text) => problems.push(format!(
                    "{}: \"{}\" isn't a number or one of the names on this entry's list",
                    e.name,
                    text.trim()
                )),
                Err(err) => problems.push(format!("{}: {err}", e.name)),
            }
        }
        // remember what was there, for undo
        let mut items = Vec::new();
        for (id, e, places, bytes) in &batch {
            let mut remember = |addr: u64, main: bool| {
                let mut old = vec![0u8; bytes.len()];
                if proc.read(addr, &mut old) {
                    items.push(ChangeItem {
                        entry: Some(*id),
                        main,
                        addr,
                        value_type: e.value_type,
                        multiplier: e.multiplier,
                        old,
                        new: Vec::new(),
                    });
                }
            };
            if let Ok(a) = places.main {
                remember(a, true);
            }
            for (_, r) in &places.copies {
                if let Ok(a) = r {
                    remember(*a, false);
                }
            }
        }
        let mut ok = 0;
        batch.retain(|(_, e, places, bytes)| {
            let (n, mut p) = places.write_all(proc.as_ref(), bytes, &e.name);
            ok += n;
            problems.append(&mut p);
            n > 0
        });
        // Frozen entries keep the new value. One whose value went nowhere keeps what it had: the
        // user was told that nothing was changed, so the freeze must not write it later, when
        // the game has the value again.
        let mut ts = self.table.lock().unwrap();
        for (id, _, _, bytes) in batch {
            if let Some(i) = ts.index_of(id) {
                keep_written(&mut ts.rows[i].frozen, &bytes);
            }
        }
        drop(ts);
        let warning = summarize(ok, problems, "Some places couldn't be changed")?;
        Ok(WriteOut {
            warning,
            change: self.record_change(&proc, items),
        })
    }

    /// Write `text` to one entry and its copies (used by hotkeys). Partial problems go to the log.
    pub fn set_value(&self, id: u64, text: &str) -> Result<(), String> {
        if let Some(warning) = self.set_values(&[id], text)?.warning {
            self.log("warn", &warning);
        }
        Ok(())
    }

    /// Remember a change that was just made, for undo. Returns its id (None if there was nothing
    /// to remember, or the program has closed since).
    fn record_change(&self, proc: &Proc, mut items: Vec<ChangeItem>) -> Option<u64> {
        if items.is_empty() {
            return None;
        }
        for it in &mut items {
            // (read back, not taken from what was written: two places of a change can overlap)
            it.new = process::read_vec(proc.as_ref(), it.addr, it.old.len()).unwrap_or_default();
        }
        let id = self.change_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let mut j = self.journal.lock().unwrap();
        if !self.still_with(proc) {
            return None;
        }
        j.push_back(Change { id, items });
        while j.len() > JOURNAL_LEN {
            j.pop_front();
        }
        Some(id)
    }

    /// Write remembered bytes back, and keep frozen entries at the restored value. A place that is
    /// used for something else by now is left alone: an address is only good for as long as the
    /// game keeps the value there, and loading a save moves most of them.
    fn write_back(&self, items: &[ChangeItem]) -> Result<Option<String>, String> {
        let proc = self.require_proc()?;
        // where each entry's value is now (an entry that was deleted has no place to compare with)
        let ids: Vec<u64> = items.iter().filter_map(|it| it.entry).collect();
        let entries: BTreeMap<u64, (Entry, Places)> = self
            .entries_by_id(&ids)
            .into_iter()
            .map(|(id, e)| {
                let places = self.resolve_places(proc.as_ref(), &e);
                (id, (e, places))
            })
            .collect();
        // what is wrong with writing to this item's place, if anything
        let wrong = |it: &ChangeItem| -> Option<String> {
            let was = it.was();
            let Some((e, places)) = it.entry.and_then(|id| entries.get(&id)) else {
                let now = process::read_vec(proc.as_ref(), it.addr, it.old.len());
                return (now.as_ref() != Some(&it.new)).then(|| {
                    format!("What is at 0x{:X} has changed since then, so it was left alone. It was {was} before.", it.addr)
                });
            };
            let mut now = places.copies.iter().map(|(_, r)| r).chain([&places.main]);
            if now.any(|r| r.as_ref() == Ok(&it.addr)) {
                return None;
            }
            Some(match &places.main {
                _ if !it.main => format!("{}: a linked copy has moved in memory since then, so its old place was left alone.", e.name),
                Err(err) => format!("{}: {err}", e.name),
                Ok(_) => format!("{} has moved in memory since then, so its old place was left alone. It was {was} before.", e.name),
            })
        };
        // (all of them are looked at before the first is written: two can overlap)
        let wrong: Vec<Option<String>> = items.iter().map(wrong).collect();
        let mut ok = 0;
        let mut problems: Vec<String> = Vec::new();
        for text in wrong.iter().flatten() {
            if !problems.contains(text) {
                problems.push(text.clone());
            }
        }
        // newest first, so writing the same place twice ends with its oldest value
        let mut written = Vec::new();
        for (it, _) in items.iter().zip(&wrong).rev().filter(|(_, w)| w.is_none()) {
            if proc.write(it.addr, &it.old) {
                ok += 1;
                written.push(it);
            } else {
                problems.push(format!("Couldn't write to 0x{:X}", it.addr));
            }
        }
        let mut ts = self.table.lock().unwrap();
        for it in written.into_iter().filter(|it| it.main) {
            if let Some(i) = it.entry.and_then(|id| ts.index_of(id)) {
                keep_written(&mut ts.rows[i].frozen, &it.old);
            }
        }
        drop(ts);
        summarize(ok, problems, "Some places couldn't be restored")
    }

    /// Undo one change (from its id). It can be tried again if nothing could be put back.
    pub fn undo_change(&self, change: u64) -> Result<Option<String>, String> {
        let items = {
            let j = self.journal.lock().unwrap();
            let c = j.iter().find(|c| c.id == change);
            c.ok_or("That change can't be undone any more")?
                .items
                .clone()
        };
        let warning = self.write_back(&items)?;
        self.journal.lock().unwrap().retain(|c| c.id != change);
        Ok(warning)
    }

    /// Put back what an entry held before its last change. It can be tried again if nothing could
    /// be put back.
    pub fn restore_entry(&self, id: u64) -> Result<Option<String>, String> {
        let its = |it: &ChangeItem| it.entry == Some(id);
        let (change, items) = {
            let j = self.journal.lock().unwrap();
            let c = j
                .iter()
                .rfind(|c| c.items.iter().any(its))
                .ok_or("There's no earlier value to restore for this entry")?;
            let items: Vec<ChangeItem> = c.items.iter().filter(|it| its(it)).cloned().collect();
            (c.id, items)
        };
        let warning = self.write_back(&items)?;
        let mut j = self.journal.lock().unwrap();
        if let Some(c) = j.iter_mut().find(|c| c.id == change) {
            c.items.retain(|it| !its(it));
        }
        j.retain(|c| !c.items.is_empty());
        Ok(warning)
    }

    /// Whether an entry has an earlier value to restore.
    pub fn restorable(&self, id: u64) -> bool {
        self.journal
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.items.iter().any(|it| it.entry == Some(id)))
    }

    /// Add or subtract `step` (text) from a numeric entry.
    pub fn nudge(&self, id: u64, step: &str, up: bool) -> Result<(), String> {
        let proc = self.require_proc()?;
        let entry = {
            let ts = self.table.lock().unwrap();
            let i = ts.index_of(id).ok_or("That entry no longer exists")?;
            ts.table.entries[i].clone()
        };
        let vt = entry.value_type;
        if !vt.is_numeric() {
            return Err("Only numbers can be increased or decreased".into());
        }
        let (_, cur) = self.read_entry(proc.as_ref(), &entry);
        let cur = cur.map_err(|why| not_there("changed", &why))?;
        if let Some(m) = &entry.multiplier {
            let new = m.nudged(vt, &cur, step, up).map_err(|e| e.to_string())?;
            return self.write_nudged(id, &new);
        }
        let cur = value::decode(vt, &cur, false);
        let new = if vt.is_float() {
            let c = value::parse_float_text(&cur).ok_or("Current value isn't a number")?;
            let s = value::parse_float_text(step).ok_or("Step isn't a number")?;
            format!("{}", if up { c + s } else { c - s })
        } else {
            let c = value::parse_int_text(&cur).ok_or("Current value isn't a whole number")?;
            let s = value::parse_int_text(step).ok_or("Step isn't a whole number")?;
            let (lo, hi) = value::own_range(vt);
            let n = if up { c + s } else { c - s };
            n.clamp(lo, hi).to_string()
        };
        self.write_nudged(id, &new)
    }

    /// Write the number a step came to. It was computed in decimal, so it isn't read as hex even
    /// when the entry is shown in hex.
    fn write_nudged(&self, id: u64, new: &str) -> Result<(), String> {
        if let Some(warning) = self.set_values_from(&[id], new, false)?.warning {
            self.log("warn", &warning);
        }
        Ok(())
    }

    /// Merge entries that hold the same value into one entry with copies. The first entry in table
    /// order stays (it's where the value is read from); the others become its copies and are removed.
    pub fn link_copies(&self, ids: &[u64]) -> Result<u64, String> {
        let mut ts = self.table.lock().unwrap();
        let mut idx: Vec<usize> = ids.iter().filter_map(|id| ts.index_of(*id)).collect();
        idx.sort_unstable();
        idx.dedup();
        if idx.len() < 2 {
            return Err("Select two or more entries to link as copies.".into());
        }
        let main = ts.table.entries[idx[0]].clone();
        let own = main
            .address
            .as_deref()
            .filter(|_| main.pattern.is_none())
            .map(|a| address::chain_expr(a, &main.offsets_i64()));
        let mut copies = main.copies.clone();
        let mut hotkeys = main.hotkeys.clone();
        for &i in &idx[1..] {
            let e = &ts.table.entries[i];
            if e.value_type != main.value_type || e.byte_len() != main.byte_len() {
                return Err(format!("\"{}\" has a different value type than \"{}\". Only entries of the same type can be linked.", e.name, main.name));
            }
            if e.multiplier != main.multiplier {
                return Err(format!("\"{}\" has a different multiplier than \"{}\". Linked copies are all written with the same number, so give both the same multiplier first.", e.name, main.name));
            }
            if e.pattern.is_some() {
                return Err(format!("\"{}\" is found with a byte pattern, so it can only be the first entry of a link. Move it to the top, then link again.", e.name));
            }
            let Some(addr) = e.address.as_deref() else {
                return Err(format!("\"{}\" has no address", e.name));
            };
            copies.push(address::chain_expr(addr, &e.offsets_i64()));
            copies.extend(e.copies.iter().cloned());
            for hk in &e.hotkeys {
                if !hotkeys
                    .iter()
                    .any(|h| h.keys.eq_ignore_ascii_case(&hk.keys))
                {
                    hotkeys.push(hk.clone());
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        copies.retain(|c| Some(c) != own.as_ref() && seen.insert(c.to_lowercase()));
        for &i in idx[1..].iter().rev() {
            ts.table.entries.remove(i);
            ts.rows.remove(i);
        }
        let m = idx[0];
        ts.table.entries[m].copies = copies;
        ts.table.entries[m].hotkeys = hotkeys;
        ts.dirty = true;
        Ok(ts.rows[m].id)
    }

    /// Split an entry's copies back into separate entries, placed right after it.
    pub fn unlink_copies(&self, id: u64) -> Result<Vec<u64>, String> {
        let mut ts = self.table.lock().unwrap();
        let i = ts.index_of(id).ok_or("That entry no longer exists")?;
        let copies = std::mem::take(&mut ts.table.entries[i].copies);
        if copies.is_empty() {
            return Err("This entry has no linked copies.".into());
        }
        let base = ts.table.entries[i].clone();
        let mut new_ids = Vec::new();
        for (k, c) in copies.iter().enumerate() {
            let mut e = Entry::new(
                &format!("{} (copy {})", base.name, k + 1),
                base.value_type,
                c,
            );
            e.length = base.length;
            e.group = base.group.clone();
            e.hex = base.hex;
            e.multiplier = base.multiplier;
            e.step = base.step.clone();
            new_ids.push(ts.insert(i + 1 + k, e));
        }
        ts.dirty = true;
        Ok(new_ids)
    }
}

/// Changes applied to several entries at once (from the right-click menu). Missing fields stay as they are.
#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(default)]
pub struct EntryPatch {
    /// New group name; an empty name removes the group. A name is a path ("Character 1 /
    /// Abilities" is the group "Abilities" inside "Character 1") and is kept written that way.
    pub group: Option<String>,
    pub value_type: Option<ValueType>,
    /// Size in bytes for text and byte entries.
    pub length: Option<u32>,
    pub hex: Option<bool>,
    /// What freezing does: hold, or only stop the value falling or rising.
    pub freeze: Option<FreezeKind>,
    /// How many times larger the number in memory is than the game's, as it was typed. Nothing
    /// typed takes the multiplier away. Entries that are text or bytes don't get one.
    pub multiplier: Option<String>,
}

impl AppState {
    pub fn entries_patch(&self, ids: &[u64], patch: &EntryPatch) -> Result<(), String> {
        // (read before anything is changed: one that can't be used changes nothing)
        let multiplier = match &patch.multiplier {
            Some(text) => Some(Multiplier::from_text(text).map_err(|e| e.to_string())?),
            None => None,
        };
        let mut ts = self.table.lock().unwrap();
        let mut any = false;
        for id in ids {
            let Some(i) = ts.index_of(*id) else { continue };
            any = true;
            let moved = {
                let e = &mut ts.table.entries[i];
                if let Some(g) = &patch.group {
                    e.group = Some(group_path(g)).filter(|g| !g.is_empty());
                }
                let before = (e.value_type, e.byte_len());
                if let Some(vt) = patch.value_type {
                    e.value_type = vt;
                }
                if let Some(l) = patch.length {
                    e.length = Some(l.clamp(1, 4096));
                }
                if let Some(h) = patch.hex {
                    e.hex = h;
                }
                if let Some(f) = patch.freeze {
                    e.freeze = f;
                }
                if let Some(m) = multiplier {
                    e.multiplier = m;
                }
                if !e.value_type.is_numeric() || e.value_type.is_float() {
                    e.hex = false; // hex display is for whole numbers
                }
                e.tidy();
                before != (e.value_type, e.byte_len())
            };
            if moved {
                // frozen bytes were for the old type
                ts.rows[i].frozen = None;
            }
        }
        if !any {
            return Err("Those entries no longer exist".into());
        }
        ts.dirty = true;
        Ok(())
    }

    /// Copy entries; each copy is placed right after its original. Returns the new ids.
    pub fn entries_duplicate(&self, ids: &[u64]) -> Result<Vec<u64>, String> {
        let mut ts = self.table.lock().unwrap();
        let mut idx: Vec<usize> = ids.iter().filter_map(|id| ts.index_of(*id)).collect();
        idx.sort_unstable();
        idx.dedup();
        if idx.is_empty() {
            return Err("Those entries no longer exist".into());
        }
        let mut new_ids = Vec::new();
        for &i in idx.iter().rev() {
            let mut e = ts.table.entries[i].clone();
            e.name = format!("{} (2)", e.name);
            new_ids.push(ts.insert(i + 1, e));
        }
        new_ids.reverse();
        Ok(new_ids)
    }

    /// Work on one linked copy of an entry: "remove" it, "split" it off as its own entry (placed right
    /// after), or "make_main" (swap it with the main place, so values are read from it).
    pub fn entry_copy_action(
        &self,
        id: u64,
        k: usize,
        action: &str,
    ) -> Result<Option<u64>, String> {
        let mut ts = self.table.lock().unwrap();
        let i = ts.index_of(id).ok_or("That entry no longer exists")?;
        if k >= ts.table.entries[i].copies.len() {
            return Err("That copy no longer exists".into());
        }
        let result = match action {
            "remove" => {
                ts.table.entries[i].copies.remove(k);
                None
            }
            "split" => {
                let expr = ts.table.entries[i].copies.remove(k);
                let base = ts.table.entries[i].clone();
                let mut e = Entry::new(
                    &format!("{} (copy {})", base.name, k + 1),
                    base.value_type,
                    &expr,
                );
                e.length = base.length;
                e.group = base.group.clone();
                e.hex = base.hex;
                e.multiplier = base.multiplier;
                e.step = base.step.clone();
                Some(ts.insert(i + 1, e))
            }
            "make_main" => {
                let e = &mut ts.table.entries[i];
                if e.pattern.is_some() {
                    return Err("The main place is found with a byte pattern, so it can't be swapped with a copy.".into());
                }
                let addr = e.address.clone().ok_or("This entry has no address")?;
                let old_main = address::chain_expr(&addr, &e.offsets_i64());
                let new_main = std::mem::replace(&mut e.copies[k], old_main);
                e.address = Some(new_main);
                e.offsets.clear();
                None
            }
            other => return Err(format!("Unknown copy action \"{other}\"")),
        };
        ts.dirty = true;
        Ok(result)
    }

    /// Write one value straight to several addresses (from the scan results or the memory viewer),
    /// back to back. The change can be undone.
    pub fn write_addresses(
        &self,
        addrs: &[u64],
        value_type: ValueType,
        text: &str,
    ) -> Result<WriteOut, String> {
        let proc = self.require_proc()?;
        let bytes = value::encode(value_type, text).map_err(|e| e.to_string())?;
        let mut items = Vec::new();
        for &a in addrs {
            let mut old = vec![0u8; bytes.len()];
            if proc.read(a, &mut old) {
                items.push(ChangeItem {
                    entry: None,
                    main: false,
                    addr: a,
                    value_type,
                    multiplier: None,
                    old,
                    new: Vec::new(),
                });
            }
        }
        let mut ok = 0;
        let mut problems = Vec::new();
        for &a in addrs {
            if proc.write(a, &bytes) {
                ok += 1;
            } else {
                problems.push(format!("Couldn't write to 0x{a:X}"));
            }
        }
        let warning = summarize(ok, problems, "Some addresses couldn't be changed")?;
        Ok(WriteOut {
            warning,
            change: self.record_change(&proc, items),
        })
    }
}

/// `path` with `ending` after its whole name: `settings.json` and `.tmp` give `settings.json.tmp`.
fn with_ending(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(ending);
    name.into()
}

/// Put `data` in the place of the file at `path`: written next to it under another name and on the
/// disk before it takes the name, so a PC that goes off halfway leaves the old file.
fn replace_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = with_ending(path, ".tmp");
    let written = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(data).and_then(|_| f.sync_all()))
        .and_then(|_| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

impl AppState {
    /// Load settings from `path` and save there from now on. Without a file there, CaelBit starts
    /// with the usual settings. A file that can't be understood is put aside under another name
    /// first, and one that can't even be read is never written over: what is in it (the key for
    /// Claude, which table goes with which game) is nowhere else.
    pub fn load_settings(&self, path: PathBuf) {
        let (loaded, problem) = match std::fs::read(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, None),
            Err(e) => (None, Some((e.to_string(), false))),
            Ok(bytes) => match serde_json::from_slice::<Settings>(&bytes) {
                Ok(s) => (Some(s), None),
                Err(e) => (None, Some((e.to_string(), true))),
            },
        };
        *self.settings.lock().unwrap() = loaded.unwrap_or_default();
        let mut save_to = Some(path.clone());
        if let Some((why, damaged)) = problem {
            let aside = with_ending(&path, ".damaged");
            let file = path.display();
            if damaged && std::fs::rename(&path, &aside).is_ok() {
                self.log("warn", &format!("The settings file is damaged ({why}), so CaelBit starts with the usual settings. The damaged file was kept as {}.", aside.display()));
            } else {
                save_to = None;
                self.log("warn", &format!("CaelBit couldn't read its settings file {file} ({why}), so it starts with the usual settings. So that the file isn't lost, settings you change now won't be saved. Close CaelBit, move or repair the file, and start CaelBit again."));
            }
        }
        *self.settings_path.lock().unwrap() = save_to;
    }

    /// How long the ticker waits between rewriting frozen values.
    pub fn freeze_period(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.settings.lock().unwrap().freeze_ms() as u64)
    }

    /// The Claude connection settings.
    pub fn claude_settings(&self) -> ClaudeSettings {
        self.settings.lock().unwrap().claude.clone()
    }

    /// Change the Claude connection settings and save them.
    pub fn set_claude_settings(&self, claude: ClaudeSettings) {
        self.settings.lock().unwrap().claude = claude;
        self.save_settings();
    }

    /// Note that something was changed from outside the window (by Claude). The window sees the
    /// new number in its next status check and reloads what it shows.
    pub fn bump_external(&self) {
        self.external_rev.fetch_add(1, Ordering::SeqCst);
    }

    /// The window says whether a dialog is open in it, or a value is being typed.
    pub fn set_window_busy(&self, busy: bool) {
        self.window_busy.store(busy, Ordering::SeqCst);
    }

    pub(crate) fn window_busy(&self) -> bool {
        self.window_busy.load(Ordering::SeqCst)
    }

    /// Note that a table was opened from outside the window.
    pub(crate) fn opened_from_outside(&self) {
        self.tables_opened.fetch_add(1, Ordering::SeqCst);
    }

    /// How many tables were opened from outside the window so far.
    pub fn tables_opened(&self) -> u64 {
        self.tables_opened.load(Ordering::SeqCst)
    }

    /// How many changes were made from outside the window so far.
    pub fn external_rev(&self) -> u64 {
        self.external_rev.load(Ordering::SeqCst)
    }

    /// Write the settings file (if a path was given). Failures are logged, not fatal. The file is
    /// replaced in one step, so at any moment it is either the old one or the new one, whole.
    pub fn save_settings(&self) {
        // (held to the end: one save at a time, and the last one has the settings as they are then)
        let path = self.settings_path.lock().unwrap();
        let Some(path) = path.as_ref() else {
            return;
        };
        let text = match serde_json::to_string_pretty(&*self.settings.lock().unwrap()) {
            Ok(t) => t,
            Err(_) => return,
        };
        let result = path
            .parent()
            .map(std::fs::create_dir_all)
            .unwrap_or(Ok(()))
            .and_then(|_| replace_file(path, text.as_bytes()));
        if let Err(e) = result {
            self.log(
                "warn",
                &format!("Couldn't save settings to {}: {e}", path.display()),
            );
        }
    }

    /// Remember `table` as the latest table for these programs.
    pub fn remember_table(&self, programs: &[Option<String>], table: &Path) {
        let mut changed = false;
        {
            let mut st = self.settings.lock().unwrap();
            for name in programs.iter().flatten() {
                let key = name.trim().to_lowercase();
                if key.is_empty() {
                    continue;
                }
                if st.tables.get(&key).map(|p| p.as_path()) != Some(table) {
                    st.tables.insert(key, table.to_path_buf());
                    changed = true;
                }
            }
        }
        if changed {
            self.save_settings();
        }
    }

    /// The latest table used with a program, if its file still exists.
    pub fn table_for_program(&self, program: &str) -> Option<PathBuf> {
        let p = self
            .settings
            .lock()
            .unwrap()
            .tables
            .get(&program.trim().to_lowercase())
            .cloned()?;
        p.is_file().then_some(p)
    }
}

/// `Ok(None)` if nothing went wrong, `Ok(Some(..))` if some things worked, `Err` if nothing did.
fn summarize(ok: usize, problems: Vec<String>, heading: &str) -> Result<Option<String>, String> {
    if problems.is_empty() {
        Ok(None)
    } else if ok == 0 {
        Err(problems.join("\n"))
    } else {
        Ok(Some(format!("{heading}:\n{}", problems.join("\n"))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_color_theme_allowlists_known_ids() {
        for slug in [
            "default",
            "catppuccin",
            "dracula",
            "github",
            "gruvbox",
            "high-contrast",
            "nord",
            "one-dark",
            "paper",
            "sepia",
            "solarized",
            "tokyo-night",
            "my_theme-2",
        ] {
            assert_eq!(sanitize_color_theme(slug), slug);
        }
        assert_eq!(sanitize_color_theme("  HIGH-CONTRAST \n"), "high-contrast");
        assert_eq!(sanitize_color_theme("  Tokyo-Night "), "tokyo-night");
        assert_eq!(sanitize_color_theme("../high-contrast"), "default");
        assert_eq!(sanitize_color_theme("high-contrast.css"), "default");
        assert_eq!(sanitize_color_theme("a/b"), "default");
        assert_eq!(sanitize_color_theme("bad name"), "default");
        assert_eq!(sanitize_color_theme("café"), "default");
        assert_eq!(sanitize_color_theme(&"a".repeat(65)), "default");
        assert_eq!(sanitize_color_theme(""), "default");
    }

    #[test]
    fn settings_deserialize_backward_compatible_and_lenient() {
        let legacy = r#"{
            "ask_attach_on_open": false,
            "claude": { "enabled": true, "port": 48000, "token": "keep-me" }
        }"#;
        let parsed: Settings = serde_json::from_str(legacy).unwrap();
        assert!(!parsed.ask_attach_on_open);
        assert!(parsed.claude.enabled);
        assert_eq!(parsed.claude.token, "keep-me");
        assert_eq!(parsed.theme_mode, ThemeMode::System);
        assert_eq!(parsed.color_theme, "default");
        assert_eq!(parsed.accent_light, "default");
        assert_eq!(parsed.accent_dark, "default");
        assert!(!parsed.boost_contrast);
        assert!(!parsed.backdrop_blur);
        assert!(!parsed.gpu_acceleration);
        assert!(!parsed.show_ram_metrics);
        assert_eq!(parsed.language, "system");
        assert_eq!(parsed.window_geometry, None);

        let malformed = r#"{
            "claude": { "enabled": true, "port": 48000, "token": "still-here" },
            "theme_mode": "midnight",
            "color_theme": "../etc/passwd",
            "boost_contrast": "yes",
            "backdrop_blur": 42,
            "gpu_acceleration": "fast",
            "show_ram_metrics": 1,
            "language": "../etc/passwd",
            "window_geometry": { "x": "oops" }
        }"#;
        let recovered: Settings = serde_json::from_str(malformed).unwrap();
        assert_eq!(recovered.claude.token, "still-here");
        assert_eq!(recovered.theme_mode, ThemeMode::System);
        assert_eq!(recovered.color_theme, "default");
        assert!(!recovered.boost_contrast);
        assert!(!recovered.backdrop_blur);
        assert!(!recovered.gpu_acceleration);
        assert!(!recovered.show_ram_metrics);
        assert_eq!(recovered.language, "system");
        assert_eq!(recovered.window_geometry, None);

        let non_string_color = r#"{
            "color_theme": 123,
            "language": 456,
            "theme_mode": "dark",
            "boost_contrast": true,
            "backdrop_blur": true,
            "gpu_acceleration": true,
            "show_ram_metrics": true,
            "window_geometry": { "x": -100, "y": 40, "width": 1280, "height": 800, "maximized": true }
        }"#;
        let valid: Settings = serde_json::from_str(non_string_color).unwrap();
        assert_eq!(valid.theme_mode, ThemeMode::Dark);
        assert_eq!(valid.color_theme, "default");
        assert_eq!(valid.language, "system");
        assert!(valid.boost_contrast);
        assert!(valid.backdrop_blur);
        assert!(valid.gpu_acceleration);
        assert!(valid.show_ram_metrics);
        assert_eq!(
            valid.window_geometry,
            Some(WindowGeometry {
                x: -100,
                y: 40,
                width: 1280,
                height: 800,
                maximized: true,
            })
        );
    }

    #[test]
    fn settings_language_normalizes_bcp47_and_rejects_hostile_values() {
        let cases = [
            (r#"{}"#, "system"),
            (r#"{"language": "system"}"#, "system"),
            (r#"{"language": "SYSTEM"}"#, "system"),
            (r#"{"language": "en_gb"}"#, "en-GB"),
            (r#"{"language": "zh-hans"}"#, "zh-CN"),
            (r#"{"language": "zh-HK"}"#, "zh-TW"),
            (r#"{"language": "NO"}"#, "nb"),
            (r#"{"language": "ar"}"#, "ar"),
            (r#"{"language": "uk"}"#, "uk"),
            (r#"{"language": "ja"}"#, "ja"),
            (r#"{"language": "../ar"}"#, "system"),
            (r#"{"language": "ar/../../etc/passwd"}"#, "system"),
            (r#"{"language": "\\\\server\\share\\ar.json"}"#, "system"),
            (r#"{"language": "ar.json:stream"}"#, "system"),
            (r#"{"language": "ar\u0000"}"#, "system"),
            (r#"{"language": ""}"#, "system"),
            (r#"{"language": null}"#, "system"),
            (r#"{"language": ["en-GB"]}"#, "system"),
            (r#"{"language": {"code": "en-GB"}}"#, "system"),
            (r#"{"language": 42}"#, "system"),
        ];
        for (json, expected) in cases {
            let parsed: Settings = serde_json::from_str(json).unwrap();
            assert_eq!(parsed.language, expected, "input: {json}");
        }
        assert_eq!(Settings::default().language, "system");
    }

    #[test]
    fn settings_accent_prefs_normalize_and_reject_hostile_values() {
        let cases = [
            (r#"{}"#, "default", "default"),
            (
                r#"{"accent_light": "EMERALD", "accent_dark": "  Violet "}"#,
                "emerald",
                "violet",
            ),
            (
                r##"{"accent_light": "#abc", "accent_dark": " #F5B83D "}"##,
                "#aabbcc",
                "#f5b83d",
            ),
            (
                r#"{"accent_light": "theme", "accent_dark": "DEFAULT"}"#,
                "default",
                "default",
            ),
            (
                r#"{"accent_light": "</style><script>alert(1)</script>", "accent_dark": "red; background:url(x)"}"#,
                "default",
                "default",
            ),
            (
                r##"{"accent_light": "#12345", "accent_dark": "rgb(0,0,0)"}"##,
                "default",
                "default",
            ),
            (
                r#"{"accent_light": 42, "accent_dark": ["rose"]}"#,
                "default",
                "default",
            ),
            (
                r#"{"accent_light": null, "accent_dark": {"id": "teal"}}"#,
                "default",
                "default",
            ),
        ];
        for (json, exp_light, exp_dark) in cases {
            let parsed: Settings = serde_json::from_str(json).unwrap();
            assert_eq!(parsed.accent_light, exp_light, "light input: {json}");
            assert_eq!(parsed.accent_dark, exp_dark, "dark input: {json}");
        }
        let def = Settings::default();
        assert_eq!(def.accent_light, "default");
        assert_eq!(def.accent_dark, "default");
    }

    #[test]
    fn settings_zoom_percent_clamps_and_rejects_hostile_values() {
        let cases = [
            (r#"{}"#, 100),
            (r#"{"zoom_percent": 0}"#, 100),
            (r#"{"zoom_percent": 10}"#, 50),
            (r#"{"zoom_percent": 50}"#, 50),
            (r#"{"zoom_percent": 125}"#, 125),
            (r#"{"zoom_percent": 250}"#, 250),
            (r#"{"zoom_percent": 9999}"#, 250),
            (r#"{"zoom_percent": 99999}"#, 100),
            (r#"{"zoom_percent": -5}"#, 100),
            (r#"{"zoom_percent": 125.5}"#, 100),
            (r#"{"zoom_percent": "150"}"#, 100),
            (r#"{"zoom_percent": null}"#, 100),
            (r#"{"zoom_percent": [150]}"#, 100),
        ];
        for (json, expected) in cases {
            let parsed: Settings = serde_json::from_str(json).unwrap();
            assert_eq!(parsed.zoom_percent, expected, "input: {json}");
            assert_eq!(parsed.zoom_percent(), expected, "clamped input: {json}");
        }
        assert_eq!(Settings::default().zoom_percent(), 100);
        let mut s = Settings {
            zoom_percent: 0,
            ..Default::default()
        };
        assert_eq!(s.zoom_percent(), 50);
        s.zoom_percent = 999;
        assert_eq!(s.zoom_percent(), 250);
    }

    #[test]
    fn scrub_child_env_removes_webkit_compositing_flag_after_marked() {
        mark_webkit_compositing_env_set();
        let mut cmd = std::process::Command::new("caelbit-test-noop");
        cmd.env("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
        cmd.env("CAELBIT_KEEP_ENV", "yes");
        scrub_child_env(&mut cmd);
        let envs: Vec<_> = cmd.get_envs().collect();
        assert!(envs
            .iter()
            .any(|(k, v)| *k == "WEBKIT_DISABLE_COMPOSITING_MODE" && v.is_none()));
        assert!(envs
            .iter()
            .any(|(k, v)| *k == "CAELBIT_KEEP_ENV" && *v == Some(std::ffi::OsStr::new("yes"))));
    }
}
