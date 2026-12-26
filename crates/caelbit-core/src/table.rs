//! Table files: one TOML file per game listing values to watch and change.
//!
//! ```toml
//! format = 1
//! name = "Crimson Desert"
//! process = "CrimsonDesert.exe"
//!
//! [[entry]]
//! name = "Money"
//! type = "i64"
//! address = "CrimsonDesert.exe+0x5A3F10"
//! offsets = ["0x18", "0x40"]
//! group = "Player"
//! hotkey = [{ keys = "Ctrl+F1", action = "toggle_freeze" }]
//!
//! [[extension]]
//! file = "crimson.rhai"
//! ```
//!
//! An entry can give names to its values. The table then shows the name where the number was.
//! The names are the entry's own, or a list of the table's that several entries name:
//!
//! ```toml
//! [[list]]
//! name = "Weather"
//! [list.values]
//! 0 = "Clear"
//! 1 = "Rain"
//!
//! [[entry]]
//! name = "Weather today"
//! type = "u8"
//! address = "game.exe+0x20"
//! list = "Weather"
//!
//! [[entry]]
//! name = "Map travel speed"
//! type = "f32"
//! address = "game.exe+0x30"
//! [entry.values]
//! 0 = "1×"
//! 1 = "2×"
//! ```

use crate::address::{HexNum, PatternSpec};
use crate::multiplier::{de_multiplier, Multiplier};
use crate::value::{self, ValueType};
use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::path::Path;

pub const FORMAT: u32 = 1;

fn format_v1() -> u32 {
    FORMAT
}
fn is_false(b: &bool) -> bool {
    !*b
}

/// Reads a table's version: a whole number from 1 up, and nothing else.
fn de_version<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<u32>, D::Error> {
    struct Version;
    impl serde::de::Visitor<'_> for Version {
        type Value = Option<u32>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a table's version, which has to be a whole number from 1 up")
        }
        fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Option<u32>, E> {
            match u32::try_from(v) {
                Ok(n) if n >= 1 => Ok(Some(n)),
                _ => Err(E::custom(format!(
                    "the table's version has to be a whole number from 1 up, and this one says {v}"
                ))),
            }
        }
        fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Option<u32>, E> {
            self.visit_i64(i64::try_from(v).unwrap_or(-1))
        }
    }
    d.deserialize_any(Version)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Table {
    #[serde(default = "format_v1")]
    pub format: u32,
    #[serde(default)]
    pub name: String,
    /// The author's count of how often the table has been handed out changed: a whole number
    /// from 1 up, where a higher number is a newer table. Nothing else is read into it. (`format`
    /// says what kind of file this is; this says which table.) CaelBit shows it and never changes it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_version"
    )]
    pub version: Option<u32>,
    /// Program file name this table is for, e.g. "CrimsonDesert.exe".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// The table's readme: a Markdown file (`.md`) in the table's folder, by its path from the
    /// table file, that says how the table is used. CaelBit shows it when asked ([`crate::readme`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readme: Option<String>,
    /// Names for values that several entries can share. An entry uses one by naming it (`list`).
    #[serde(default, rename = "list", skip_serializing_if = "Vec::is_empty")]
    pub lists: Vec<ValueList>,
    #[serde(default, rename = "entry", skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<Entry>,
    #[serde(default, rename = "extension", skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<ExtensionRef>,
}

impl Default for Table {
    fn default() -> Self {
        Table {
            format: FORMAT,
            name: "Untitled table".into(),
            version: None,
            process: None,
            notes: None,
            readme: None,
            lists: Vec::new(),
            entries: Vec::new(),
            extensions: Vec::new(),
        }
    }
}

/// The parts of a group name. A group name is a path: "Character 1 / Abilities" is the group
/// "Abilities" inside the group "Character 1". The parts are separated by "/"; spaces around a
/// part don't count and empty parts are left out.
pub fn group_parts(name: &str) -> Vec<&str> {
    name.split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect()
}

/// A group name written the usual way, "Character 1 / Abilities", however it was typed.
/// Empty when the name has no parts.
pub fn group_path(name: &str) -> String {
    group_parts(name).join(" / ")
}

impl Table {
    /// The readme the table names for itself, if it names one.
    pub fn readme_file(&self) -> Option<&str> {
        named(&self.readme)
    }

    /// Every group in the table, each once and written the usual way, in the order they first
    /// appear. A group that other groups are in counts too, even with no entry of its own.
    pub fn group_paths(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for e in &self.entries {
            let parts = group_parts(e.group.as_deref().unwrap_or(""));
            for depth in 1..=parts.len() {
                let path = parts[..depth].join(" / ");
                if seen.insert(path.clone()) {
                    out.push(path);
                }
            }
        }
        out
    }

    /// The names for an entry's values: its own, or else those of the list it names. `None` when
    /// it has neither, when the list it names isn't in the table, and for text and bytes (only
    /// numbers have names).
    pub fn values_of<'a>(&'a self, e: &'a Entry) -> Option<&'a ValueNames> {
        if !e.value_type.is_numeric() {
            return None;
        }
        if !e.values.is_empty() {
            return Some(&e.values);
        }
        let name = e.list.as_deref()?.trim();
        self.lists
            .iter()
            .find(|l| l.name.trim() == name)
            .map(|l| &l.values)
            .filter(|v| !v.is_empty())
    }

    /// The name the entry's list has for what is in memory (`bytes`, as read from the entry's
    /// place), if the number is on the list. A number on a list is read the way a number is
    /// written anywhere: "16", or "0x10" for hex. Whether the entry is shown in hex changes nothing.
    /// For an entry with a multiplier it is the game's number, like everything in the table.
    pub fn value_name<'a>(&'a self, e: &'a Entry, bytes: &[u8]) -> Option<&'a str> {
        let same = |text: &str| {
            e.number_bytes(text).is_ok_and(|b| {
                value::compare(e.value_type, &b, bytes) == Some(std::cmp::Ordering::Equal)
            })
        };
        self.values_of(e)?
            .pairs()
            .iter()
            .find(|(number, _)| same(number))
            .map(|(_, name)| name.as_str())
    }

    /// The number a name on the entry's list stands for, as it is written on the list. Spaces
    /// around `text` and capital letters don't count. `None` when no name on the list is `text`.
    pub fn value_for_name<'a>(&'a self, e: &'a Entry, text: &str) -> Option<&'a str> {
        let wanted = text.trim().to_lowercase();
        self.values_of(e)?
            .pairs()
            .iter()
            .find(|(_, name)| name.to_lowercase() == wanted)
            .map(|(number, _)| number.as_str())
    }

    /// Give the table a list called `name`, or replace what the list of that name holds. With
    /// nothing in `values` the list is taken away.
    pub fn set_list(&mut self, name: &str, values: ValueNames) {
        let name = name.trim();
        let at = self.lists.iter().position(|l| l.name.trim() == name);
        match (at, values.is_empty()) {
            (Some(i), true) => drop(self.lists.remove(i)),
            (Some(i), false) => self.lists[i].values = values,
            (None, true) => {}
            (None, false) => self.lists.push(ValueList {
                name: name.to_string(),
                values,
            }),
        }
    }

    /// Drop the lists that hold nothing and the ones no entry names any more.
    pub fn tidy_lists(&mut self) {
        let used: std::collections::HashSet<String> = self
            .entries
            .iter()
            .filter_map(|e| e.list.as_deref())
            .map(|l| l.trim().to_string())
            .collect();
        self.lists
            .retain(|l| !l.values.is_empty() && used.contains(l.name.trim()));
    }
}

/// Names for the values a number can have: `("4132", "Iron sword")`. The number is kept the way
/// it was written; the pairs are kept in the order of their numbers, which is the order the
/// window lists them in. In a table file, and for the window, this is a map from number to name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ValueNames(Vec<(String, String)>);

impl ValueNames {
    /// From pairs of number and name, in any order. Spaces around either don't count, a pair with
    /// an empty half is left out, and a number that is there twice keeps its first name.
    pub fn new(pairs: impl IntoIterator<Item = (String, String)>) -> ValueNames {
        use std::cmp::Ordering::{Equal, Greater, Less};
        let mut out: Vec<(String, String)> = Vec::new();
        for (number, name) in pairs {
            let (number, name) = (number.trim(), name.trim());
            if !number.is_empty() && !name.is_empty() && !out.iter().any(|(n, _)| n == number) {
                out.push((number.to_string(), name.to_string()));
            }
        }
        // by number; what isn't a number goes last, and equal numbers stay in the order given
        let key = |text: &str| {
            value::parse_int_text(text)
                .map(|v| v as f64)
                .or_else(|| value::parse_float_text(text))
        };
        out.sort_by(|a, b| match (key(&a.0), key(&b.0)) {
            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Equal),
            (Some(_), None) => Less,
            (None, Some(_)) => Greater,
            (None, None) => Equal,
        });
        ValueNames(out)
    }

    /// The same, from text that is at hand: `ValueNames::of(&[("0", "Off"), ("1", "On")])`.
    pub fn of(pairs: &[(&str, &str)]) -> ValueNames {
        ValueNames::new(
            pairs
                .iter()
                .map(|(number, name)| (number.to_string(), name.to_string())),
        )
    }

    /// Each number as it was written, with its name, in the order of the numbers.
    pub fn pairs(&self) -> &[(String, String)] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

impl Serialize for ValueNames {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_map(self.0.iter().map(|(number, name)| (number, name)))
    }
}

impl<'de> Deserialize<'de> for ValueNames {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<ValueNames, D::Error> {
        struct Pairs;
        impl<'de> serde::de::Visitor<'de> for Pairs {
            type Value = ValueNames;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("names for values, each written as: number = \"name\"")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<ValueNames, A::Error> {
                let mut pairs = Vec::new();
                while let Some(pair) = map.next_entry::<String, String>()? {
                    pairs.push(pair);
                }
                Ok(ValueNames::new(pairs))
            }
        }
        d.deserialize_map(Pairs)
    }
}

/// A list of names for values that belongs to the table, for the entries that name it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ValueList {
    pub name: String,
    #[serde(default)]
    pub values: ValueNames,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub name: String,
    #[serde(rename = "type")]
    pub value_type: ValueType,
    /// Length in bytes for text and byte-array entries (UTF-16: bytes, not characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<PatternSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offsets: Vec<HexNum>,
    /// Other places that hold the same value (games often keep several copies). They are written
    /// together with the main place whenever the value is changed, frozen or changed by a hotkey.
    /// The value shown is read from the main place. Each copy is an address expression.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Show the value in hex.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hex: bool,
    /// How many times larger the number in memory is than the one the game shows, for a game that
    /// keeps 500 gold as 50000000. The table then shows and takes 500, and so do `step`, the
    /// hotkeys and the names for values: only the memory holds the large number. Numbers only,
    /// and never together with `hex`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_multiplier"
    )]
    pub multiplier: Option<Multiplier>,
    /// Amount used by "increase"/"decrease" hotkeys (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// What freezing this entry does: hold it at one value, or only stop it falling or rising.
    #[serde(default, skip_serializing_if = "FreezeKind::is_hold")]
    pub freeze: FreezeKind,
    #[serde(default, rename = "hotkey", skip_serializing_if = "Vec::is_empty")]
    pub hotkeys: Vec<Hotkey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// The name of a list of the table's (`[[list]]`) that names this entry's values. Several
    /// entries can name the same list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    /// Names for this entry's values that are the entry's own. They come before `list`.
    /// Numbers only: text and bytes have no names. See [`Table::values_of`].
    #[serde(default, skip_serializing_if = "ValueNames::is_empty")]
    pub values: ValueNames,
}

/// What a frozen entry is kept from doing.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FreezeKind {
    /// Kept at one value.
    #[default]
    Hold,
    /// May rise; put back whenever it falls. The highest value seen is the one kept.
    NoDrop,
    /// May fall; put back whenever it rises. The lowest value seen is the one kept.
    NoRise,
}

impl FreezeKind {
    pub fn is_hold(&self) -> bool {
        *self == FreezeKind::Hold
    }

    /// What to do with a place that holds `current` while the value being kept is `kept`.
    /// Anything that can't be compared as a number (text, bytes, a decimal number that isn't a
    /// number) can't have moved the allowed way, so it is put back unless it is the same.
    pub fn check(self, vt: ValueType, kept: &[u8], current: &[u8]) -> FreezeCheck {
        use std::cmp::Ordering::{Equal, Greater, Less};
        match (self, crate::value::compare(vt, current, kept)) {
            (_, Some(Equal)) => FreezeCheck::Leave,
            (FreezeKind::NoDrop, Some(Greater)) | (FreezeKind::NoRise, Some(Less)) => {
                FreezeCheck::Follow
            }
            (_, Some(_)) => FreezeCheck::PutBack,
            (_, None) if current == kept => FreezeCheck::Leave,
            (_, None) => FreezeCheck::PutBack,
        }
    }
}

/// See [`FreezeKind::check`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreezeCheck {
    /// The place already holds the kept value.
    Leave,
    /// The place moved the way it may not: write the kept value back.
    PutBack,
    /// The place moved the way it may: its value is the one to keep from now on.
    Follow,
}

impl Entry {
    pub fn new(name: &str, value_type: ValueType, address: &str) -> Entry {
        Entry {
            name: name.to_string(),
            value_type,
            length: None,
            address: Some(address.to_string()),
            pattern: None,
            offsets: Vec::new(),
            copies: Vec::new(),
            group: None,
            hex: false,
            multiplier: None,
            step: None,
            freeze: FreezeKind::Hold,
            hotkeys: Vec::new(),
            notes: None,
            list: None,
            values: ValueNames::default(),
        }
    }

    /// Bytes to read/write for this entry.
    pub fn byte_len(&self) -> usize {
        match self.value_type.size() {
            0 => self.length.unwrap_or(16).clamp(1, 4096) as usize,
            n => n,
        }
    }

    /// What the table shows for what is in memory (`bytes`, as read from the entry's place).
    pub fn shown(&self, bytes: &[u8]) -> String {
        match &self.multiplier {
            Some(m) if self.value_type.is_numeric() => m.decode(self.value_type, bytes),
            _ => value::decode(self.value_type, bytes, self.hex),
        }
    }

    /// What is in memory as a plain number, when the table shows another one: for an entry with a
    /// multiplier.
    pub fn in_memory(&self, bytes: &[u8]) -> Option<String> {
        self.multiplier
            .is_some()
            .then(|| value::decode(self.value_type, bytes, false))
    }

    /// The bytes for a number written the way numbers are written in a table file: an ordinary
    /// number, or hex with "0x" in front, whether or not the entry is shown in hex. With a
    /// multiplier it is the game's number. Text and bytes are taken as they are typed.
    pub fn number_bytes(&self, text: &str) -> Result<Vec<u8>> {
        match &self.multiplier {
            Some(m) if self.value_type.is_numeric() => m.encode(self.value_type, text),
            _ => value::encode(self.value_type, text),
        }
    }

    /// Take away what this kind of entry can't have: a multiplier is for numbers only, and an
    /// entry with one is never shown in hex.
    pub fn tidy(&mut self) {
        if !self.value_type.is_numeric() {
            self.multiplier = None;
        }
        if self.multiplier.is_some() {
            self.hex = false;
        }
    }

    pub fn offsets_i64(&self) -> Vec<i64> {
        self.offsets.iter().map(|o| o.0).collect()
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyAction {
    ToggleFreeze,
    Freeze,
    Unfreeze,
    Set,
    Increase,
    Decrease,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Hotkey {
    /// e.g. "Ctrl+Shift+F1"
    pub keys: String,
    pub action: HotkeyAction,
    /// Value for `set`; amount for `increase`/`decrease` (defaults to the entry's step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExtensionRef {
    /// Path to a .rhai file, relative to the table file.
    pub file: String,
    /// What the extension is called wherever it is shown. Without one, that is the file's name
    /// without its ending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// One line that says what the extension does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// The extension's readme: a Markdown file (`.md`) in the table's folder, by its path from
    /// the table file, that says how the extension is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readme: Option<String>,
    /// The table's entries can't work without this extension.
    #[serde(default, skip_serializing_if = "is_false")]
    pub needed: bool,
}

impl ExtensionRef {
    /// A line that lists a script and says nothing more about it.
    pub fn new(file: impl Into<String>) -> ExtensionRef {
        ExtensionRef {
            file: file.into(),
            name: None,
            about: None,
            readme: None,
            needed: false,
        }
    }

    /// What the extension is called where it is shown: its name, or the file's name without its
    /// ending ("wrath-2.7.0x" for "scripts/wrath-2.7.0x.rhai").
    pub fn shown_name(&self) -> String {
        match self.name.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => file_stem(&self.file),
        }
    }

    /// The readme this line names, if it names one. A line with nothing in it names none.
    pub fn readme_file(&self) -> Option<&str> {
        named(&self.readme)
    }
}

/// What a line of the table file names, when it names something: the text without the spaces
/// around it, and `None` for a line that is missing or has nothing in it.
fn named(line: &Option<String>) -> Option<&str> {
    line.as_deref().map(str::trim).filter(|l| !l.is_empty())
}

/// A file's name without the folders in front and without its ending, whichever way the path's
/// slashes point (a table written on Windows is also read elsewhere).
pub fn file_stem(file: &str) -> String {
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[..dot].to_string(),
        _ => name.to_string(),
    }
}

pub fn from_toml(text: &str) -> Result<Table> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut t: Table = toml::from_str(text).context("This doesn't look like a CaelBit table")?;
    if t.format > FORMAT {
        anyhow::bail!(
            "This table was made by a newer version of CaelBit (format {})",
            t.format
        );
    }
    t.entries.iter_mut().for_each(Entry::tidy);
    Ok(t)
}

pub fn to_toml(t: &Table) -> Result<String> {
    Ok(toml::to_string_pretty(t)?)
}

fn detect_existing_table_format(clean_target: &Path) -> (crate::util::LineEnding, bool) {
    use std::io::Read;
    let Ok(file) = crate::util::open_verified_local_file(clean_target) else {
        return (crate::util::LineEnding::Lf, false);
    };
    let mut buf = Vec::new();
    if file.take(65_536).read_to_end(&mut buf).is_err() || buf.is_empty() {
        return (crate::util::LineEnding::Lf, false);
    }
    let has_bom = buf.starts_with(&[0xEF, 0xBB, 0xBF]);
    let line_ending = crate::util::detect_line_ending_bytes(&buf);
    (line_ending, has_bom)
}

pub fn load(path: &Path) -> Result<Table> {
    use std::io::Read;
    let mut file = crate::util::open_verified_local_file(path)
        .with_context(|| format!("Couldn't read {}", path.display()))?;
    let mut text = String::new();
    file.read_to_string(&mut text)
        .with_context(|| format!("Couldn't read {}", path.display()))?;
    from_toml(&text)
}

/// Saves `t` atomically to `path`.
///
/// When overwriting an existing file, preserves its UTF-8 BOM and CRLF/LF line ending by
/// inspecting up to the first 64 KB of raw bytes (falling back to `(Lf, false)` if the target
/// is missing, empty, or unreadable). Save-As to a new path defaults to `(Lf, false)` because
/// `TableState` does not store source formatting metadata.
pub fn save(path: &Path, t: &Table) -> Result<()> {
    let clean_target = crate::util::validate_local_write_target(path)
        .with_context(|| format!("Couldn't save {}", path.display()))?;
    let (line_ending, has_bom) = detect_existing_table_format(&clean_target);
    let text = to_toml(t)?;
    let bytes = crate::util::encode_text_bytes(&text, line_ending, has_bom);
    crate::util::atomic_write_bytes(&clean_target, &bytes)
        .with_context(|| format!("Couldn't save {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut t = Table {
            name: "Test game".into(),
            process: Some("game.exe".into()),
            ..Default::default()
        };
        let mut e = Entry::new("Money", ValueType::I64, "game.exe+0x5A3F10");
        e.offsets = vec![HexNum(0x18), HexNum(0x40)];
        e.group = Some("Player".into());
        e.hotkeys.push(Hotkey {
            keys: "Ctrl+F1".into(),
            action: HotkeyAction::ToggleFreeze,
            value: None,
        });
        t.entries.push(e);
        let mut e2 = Entry::new("Health", ValueType::F32, "");
        e2.address = None;
        e2.pattern = Some(PatternSpec {
            bytes: "48 8B 05 ?? ?? ?? ??".into(),
            module: Some("game.exe".into()),
            rip_disp: Some(3),
            rip_end: Some(7),
            add: HexNum(0),
        });
        e2.offsets = vec![HexNum(0x120)];
        t.entries.push(e2);
        t.extensions.push(ExtensionRef::new("game.rhai"));
        let text = to_toml(&t).unwrap();
        assert!(text.contains("[[entry]]"), "{text}");
        assert!(
            text.contains("offsets = [\"0x18\", \"0x40\"]") || text.contains("\"0x18\","),
            "{text}"
        );
        let back = from_toml(&text).unwrap();
        assert_eq!(back, t);
    }

    /// One entry from the lines of a table file.
    fn entry(lines: &str) -> Entry {
        let text = format!("[[entry]]\nname = \"Gold\"\naddress = \"1000\"\n{lines}");
        from_toml(&text).unwrap().entries.remove(0)
    }

    #[test]
    fn a_multiplier_in_a_table_file() {
        let e = entry("type = \"i64\"\nmultiplier = 100000");
        assert_eq!(e.multiplier.unwrap().to_string(), "100000");
        assert_eq!(e.shown(&50000000i64.to_le_bytes()), "500");
        assert_eq!(e.number_bytes("12.5").unwrap(), 1250000i64.to_le_bytes());
        // it is written the way it was, and a table without one says nothing about it
        let mut t = Table::default();
        t.entries.push(e);
        let text = to_toml(&t).unwrap();
        assert!(text.contains("\nmultiplier = 100000\n"), "{text}");
        assert_eq!(from_toml(&text).unwrap(), t);
        t.entries[0].multiplier = Multiplier::from_text("0.01").unwrap();
        let text = to_toml(&t).unwrap();
        assert!(text.contains("\nmultiplier = 0.01\n"), "{text}");
        assert_eq!(from_toml(&text).unwrap(), t);
        t.entries[0].multiplier = None;
        assert!(!to_toml(&t).unwrap().contains("multiplier"));
        // 1 changes nothing, so it is none
        assert_eq!(entry("type = \"i64\"\nmultiplier = 1").multiplier, None);
        let text = entry("type = \"i64\"\nmultiplier = \"1e5\"").multiplier;
        assert_eq!(text.unwrap().to_string(), "100000");
    }

    #[test]
    fn a_multiplier_that_is_none_refuses_the_table() {
        for wrong in ["0", "-100", "0.0", "\"many\"", "inf", "true"] {
            let e = from_toml(&format!(
                "[[entry]]\nname = \"Gold\"\ntype = \"i64\"\naddress = \"1000\"\nmultiplier = {wrong}"
            ));
            let said = format!("{:#}", e.unwrap_err());
            assert!(said.contains("number"), "{wrong}: {said}");
        }
    }

    #[test]
    fn a_multiplier_is_for_numbers_and_never_with_hex() {
        let e = entry("type = \"i64\"\nmultiplier = 10\nhex = true");
        assert!(!e.hex);
        assert_eq!(e.shown(&5000i64.to_le_bytes()), "500");
        let e = entry("type = \"string\"\nlength = 8\nmultiplier = 10");
        assert_eq!(e.multiplier, None);
        assert_eq!(e.shown(b"Seelah\0\0"), "Seelah");
        // without one, an entry is shown as before
        let e = entry("type = \"i32\"\nhex = true");
        assert_eq!(e.shown(&255i32.to_le_bytes()), "FF");
        assert_eq!(e.number_bytes("255").unwrap(), 255i32.to_le_bytes());
    }

    #[test]
    fn names_for_values_name_the_games_number() {
        let t = from_toml(
            r#"
[[entry]]
name = "Stability"
type = "i64"
address = "1000"
multiplier = 100000
[entry.values]
0 = "None"
50 = "Half"
100 = "Full"
"#,
        )
        .unwrap();
        let e = &t.entries[0];
        assert_eq!(t.value_name(e, &5000000i64.to_le_bytes()), Some("Half"));
        assert_eq!(t.value_name(e, &50i64.to_le_bytes()), None);
        assert_eq!(t.value_for_name(e, "full"), Some("100"));
    }

    #[test]
    fn hand_written() {
        let t = from_toml(
            r#"
name = "Hand made"
[[entry]]
name = "Gold"
type = "u32"
address = "game.exe+1234"
offsets = ["10", 32]
hotkey = [{ keys = "F5", action = "set", value = "9999" }]
"#,
        )
        .unwrap();
        assert_eq!(t.format, 1);
        assert_eq!(t.entries[0].offsets, vec![HexNum(0x10), HexNum(32)]);
        assert_eq!(t.entries[0].hotkeys[0].action, HotkeyAction::Set);
    }

    #[test]
    fn the_way_an_entry_freezes_is_saved() {
        let mut t = Table::default();
        t.entries
            .push(Entry::new("Gold", ValueType::U32, "game.exe+10"));
        let mut health = Entry::new("Health", ValueType::F32, "game.exe+20");
        health.freeze = FreezeKind::NoDrop;
        t.entries.push(health);
        let text = to_toml(&t).unwrap();
        assert!(text.contains("freeze = \"no_drop\""), "{text}");
        assert_eq!(
            text.matches("freeze").count(),
            1,
            "plain \"hold\" isn't written out: {text}"
        );
        assert_eq!(from_toml(&text).unwrap(), t);

        let hand = from_toml("[[entry]]\nname = \"Debt\"\ntype = \"i32\"\naddress = \"1000\"\nfreeze = \"no_rise\"\n").unwrap();
        assert_eq!(hand.entries[0].freeze, FreezeKind::NoRise);
        // a table from before this existed
        let old =
            from_toml("[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"1000\"\n").unwrap();
        assert_eq!(old.entries[0].freeze, FreezeKind::Hold);
        assert!(from_toml("[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"1000\"\nfreeze = \"sideways\"\n").is_err());
    }

    #[test]
    fn a_group_name_is_a_path() {
        assert_eq!(
            group_parts("Character 1 / Abilities"),
            ["Character 1", "Abilities"]
        );
        assert_eq!(group_parts("Player/Stats"), ["Player", "Stats"]);
        assert_eq!(
            group_parts("  A //  B / "),
            ["A", "B"],
            "spaces around a part and empty parts don't count"
        );
        assert_eq!(group_parts("Player"), ["Player"]);
        assert!(group_parts(" / ").is_empty());
        assert_eq!(group_path("Player/Stats"), "Player / Stats");
        assert_eq!(group_path(" Player "), "Player");
        assert_eq!(group_path("/"), "");
    }

    fn grouped(name: &str, group: Option<&str>) -> Entry {
        let mut e = Entry::new(name, ValueType::U32, "game.exe+10");
        e.group = group.map(str::to_string);
        e
    }

    #[test]
    fn a_list_of_folded_groups_from_an_older_caelbit_is_ignored_and_not_written() {
        // Until 0.12.0 a table file remembered which groups were folded. Every table opens with
        // every group folded now: such a line is still read without complaint, and never written.
        let old = "name = \"Party\"\nfolded = [\"Character 1 / Abilities\", \"Character 2\"]\n\n[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"1000\"\ngroup = \"Character 2\"\n";
        let t = from_toml(old).unwrap();
        assert_eq!(t.name, "Party");
        assert_eq!(t.entries.len(), 1);
        let text = to_toml(&t).unwrap();
        assert!(!text.contains("folded"), "{text}");
        assert_eq!(from_toml(&text).unwrap(), t);
    }

    #[test]
    fn the_groups_of_a_table_include_the_ones_other_groups_are_in() {
        let mut t = Table::default();
        t.entries.push(grouped("Gold", None));
        t.entries
            .push(grouped("Strength", Some("Character 1/Abilities")));
        t.entries.push(grouped("Name", Some("Character 1")));
        t.entries
            .push(grouped("Athletics", Some("Character 1 / Skills")));
        t.entries.push(grouped("Name", Some("Character 2")));
        t.entries
            .push(grouped("Dexterity", Some("Character 1 / Abilities")));
        assert_eq!(
            t.group_paths(),
            [
                "Character 1",
                "Character 1 / Abilities",
                "Character 1 / Skills",
                "Character 2"
            ]
        );
        assert!(Table::default().group_paths().is_empty());
    }

    // ---- names for values

    fn speeds() -> ValueNames {
        ValueNames::of(&[("0", "1×"), ("1", "2×"), ("2", "3×")])
    }

    #[test]
    fn an_entrys_own_names_for_values_are_saved() {
        let mut t = Table::default();
        t.entries
            .push(Entry::new("Gold", ValueType::U32, "game.exe+10"));
        let mut speed = Entry::new("Map travel speed", ValueType::F32, "game.exe+20");
        speed.values = speeds();
        t.entries.push(speed);
        let text = to_toml(&t).unwrap();
        assert!(
            text.contains("[entry.values]\n0 = \"1×\"\n1 = \"2×\"\n2 = \"3×\"\n"),
            "{text}"
        );
        assert_eq!(
            text.matches("values").count(),
            1,
            "an entry without names has no such key: {text}"
        );
        assert!(!text.contains("list"), "{text}");
        assert_eq!(from_toml(&text).unwrap(), t);
        // a table from before this existed
        let old =
            from_toml("[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"1000\"\n").unwrap();
        assert!(old.entries[0].values.is_empty());
        assert_eq!(old.entries[0].list, None);
        assert!(old.lists.is_empty());
    }

    #[test]
    fn a_list_shared_by_several_entries_is_saved_once() {
        let mut t = Table::default();
        t.lists.push(ValueList {
            name: "Speeds".into(),
            values: speeds(),
        });
        for name in ["On the map", "In a fight"] {
            let mut e = Entry::new(name, ValueType::U8, "game.exe+20");
            e.list = Some("Speeds".into());
            t.entries.push(e);
        }
        let text = to_toml(&t).unwrap();
        assert!(text.contains("[[list]]\nname = \"Speeds\"\n\n[list.values]\n0 = \"1×\"\n1 = \"2×\"\n2 = \"3×\"\n"), "{text}");
        assert_eq!(text.matches("list = \"Speeds\"").count(), 2, "{text}");
        assert_eq!(
            text.matches("1×").count(),
            1,
            "the names are written once, with the list: {text}"
        );
        assert_eq!(from_toml(&text).unwrap(), t);
    }

    #[test]
    fn names_for_values_are_kept_in_the_order_of_their_numbers() {
        // written by hand in any order; a number with a point in it has to be in quotes
        let t = from_toml(
            r#"
[[list]]
name = "Mixed"
[list.values]
10 = "ten"
2 = "two"
-1 = "nothing"
"0.5" = "half"
0x20 = "thirty-two"
0 = "zero"

[[entry]]
name = "Thing"
type = "i32"
address = "1000"
list = "Mixed"
"#,
        )
        .unwrap();
        let order: Vec<&str> = t.lists[0]
            .values
            .pairs()
            .iter()
            .map(|(v, _)| v.as_str())
            .collect();
        assert_eq!(
            order,
            ["-1", "0", "0.5", "2", "10", "0x20"],
            "by number, not by how the numbers are spelled"
        );
        let text = to_toml(&t).unwrap();
        assert!(text.contains("-1 = \"nothing\"\n0 = \"zero\"\n\"0.5\" = \"half\"\n2 = \"two\"\n10 = \"ten\"\n0x20 = \"thirty-two\"\n"), "{text}");
        // spaces around a number or a name don't count; a pair with nothing in one half is left out
        let tidy = ValueNames::of(&[
            (" 3 ", "  three "),
            ("", "nothing"),
            ("4", "  "),
            ("1", "one"),
        ]);
        assert_eq!(
            tidy.pairs(),
            [
                ("1".to_string(), "one".to_string()),
                ("3".to_string(), "three".to_string())
            ]
        );
        // a number that is there twice keeps the name it was given first
        let twice = ValueNames::of(&[("1", "one"), ("1", "uno")]);
        assert_eq!(twice.pairs(), [("1".to_string(), "one".to_string())]);
    }

    #[test]
    fn a_value_gets_the_name_its_number_has_on_the_list() {
        use crate::value::encode;
        let mut t = Table::default();
        t.lists.push(ValueList {
            name: "Speeds".into(),
            values: speeds(),
        });
        let name_of = |t: &Table, e: &Entry, now: &str| {
            t.value_name(e, &encode(e.value_type, now).unwrap())
                .map(str::to_string)
        };

        // the entry's own list, whatever the entry's type: 1 as a decimal number is the "1" on the list
        let mut own = Entry::new("Map travel speed", ValueType::F32, "game.exe+20");
        own.values = speeds();
        assert_eq!(name_of(&t, &own, "1").as_deref(), Some("2×"));
        assert_eq!(name_of(&t, &own, "0").as_deref(), Some("1×"));
        assert_eq!(
            name_of(&t, &own, "1.5"),
            None,
            "a number that isn't on the list has no name"
        );
        own.value_type = ValueType::I64;
        assert_eq!(name_of(&t, &own, "2").as_deref(), Some("3×"));
        assert_eq!(name_of(&t, &own, "7"), None);

        // a list of the table's, by its name
        let mut shared = Entry::new("In a fight", ValueType::U8, "game.exe+30");
        shared.list = Some("Speeds".into());
        assert_eq!(name_of(&t, &shared, "2").as_deref(), Some("3×"));
        // the entry's own names come before the list it names
        shared.values = ValueNames::of(&[("2", "fast")]);
        assert_eq!(name_of(&t, &shared, "2").as_deref(), Some("fast"));
        assert_eq!(name_of(&t, &shared, "1"), None);
        // a list that isn't in the table gives no names
        let mut lost = Entry::new("Lost", ValueType::U8, "game.exe+40");
        lost.list = Some("Gone".into());
        assert_eq!(name_of(&t, &lost, "1"), None);
        assert!(t.values_of(&lost).is_none());
        // an entry with neither
        assert_eq!(
            name_of(&t, &Entry::new("Gold", ValueType::U32, "game.exe+10"), "1"),
            None
        );

        // numbers on a list are ordinary numbers, or hex with 0x in front, also for an entry shown in hex
        let mut hexed = Entry::new("Flags", ValueType::U16, "game.exe+50");
        hexed.hex = true;
        hexed.values = ValueNames::of(&[
            ("16", "sixteen"),
            ("0x20", "thirty-two"),
            ("-1", "all"),
            ("70000", "too big for 2 bytes"),
        ]);
        assert_eq!(name_of(&t, &hexed, "16").as_deref(), Some("sixteen"));
        assert_eq!(name_of(&t, &hexed, "32").as_deref(), Some("thirty-two"));
        assert_eq!(
            name_of(&t, &hexed, "65535").as_deref(),
            Some("all"),
            "-1 is every bit set, as when it is typed"
        );
        assert_eq!(
            name_of(&t, &hexed, "4464"),
            None,
            "a number that doesn't fit the entry's type names nothing"
        );

        // text has no names
        let mut text = Entry::new("Name", ValueType::String, "game.exe+60");
        text.values = ValueNames::of(&[("1", "one")]);
        assert!(t.values_of(&text).is_none());
        assert_eq!(t.value_name(&text, b"1"), None);
    }

    #[test]
    fn a_name_on_the_list_stands_for_its_number() {
        let mut t = Table::default();
        t.lists.push(ValueList {
            name: "Speeds".into(),
            values: speeds(),
        });
        let mut e = Entry::new("Map travel speed", ValueType::F32, "game.exe+20");
        e.list = Some("Speeds".into());
        assert_eq!(t.value_for_name(&e, "2×"), Some("1"));
        assert_eq!(
            t.value_for_name(&e, "  3×  "),
            Some("2"),
            "spaces around it don't count"
        );
        assert_eq!(t.value_for_name(&e, "4×"), None);
        assert_eq!(t.value_for_name(&e, "1"), None, "a number is not a name");
        e.list = None;
        e.values = ValueNames::of(&[("0", "Off"), ("1", "On")]);
        assert_eq!(
            t.value_for_name(&e, "on"),
            Some("1"),
            "capital letters don't count"
        );
        assert_eq!(t.value_for_name(&e, "OFF"), Some("0"));
        assert_eq!(
            t.value_for_name(&Entry::new("Gold", ValueType::U32, "game.exe+10"), "On"),
            None
        );
    }

    #[test]
    fn lists_that_no_entry_uses_are_dropped() {
        let mut t = Table::default();
        t.lists.push(ValueList {
            name: "Speeds".into(),
            values: speeds(),
        });
        t.lists.push(ValueList {
            name: "Unused".into(),
            values: speeds(),
        });
        t.lists.push(ValueList {
            name: "Empty".into(),
            values: ValueNames::default(),
        });
        let mut e = Entry::new("Map travel speed", ValueType::F32, "game.exe+20");
        e.list = Some("Speeds".into());
        t.entries.push(e);
        let mut e = Entry::new("Other", ValueType::U8, "game.exe+30");
        e.list = Some("Empty".into());
        t.entries.push(e);
        t.tidy_lists();
        let names: Vec<&str> = t.lists.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            ["Speeds"],
            "one that no entry names goes, and so does one with nothing in it"
        );
        t.entries.clear();
        t.tidy_lists();
        assert!(t.lists.is_empty());
    }

    #[test]
    fn a_list_of_the_table_is_set_replaced_and_taken_away_by_its_name() {
        let mut t = Table::default();
        t.set_list("Speeds", speeds());
        t.set_list(
            " Weather ",
            ValueNames::of(&[("0", "Clear"), ("1", "Rain")]),
        );
        assert_eq!(
            t.lists.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            ["Speeds", "Weather"]
        );
        // the same name again replaces what the list holds, where the list is
        t.set_list("Speeds", ValueNames::of(&[("0", "slow")]));
        assert_eq!(t.lists.len(), 2);
        assert_eq!(
            t.lists[0].values.pairs(),
            [("0".to_string(), "slow".to_string())]
        );
        // nothing in it: the list is gone
        t.set_list("Speeds", ValueNames::default());
        assert_eq!(
            t.lists.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            ["Weather"]
        );
    }

    // ---- a table's version, and what an extension's line can carry

    #[test]
    fn a_tables_version_is_saved() {
        let mut t = Table {
            name: "Wrath".into(),
            process: Some("Wrath.exe".into()),
            ..Default::default()
        };
        // a table without a version has no such line
        let text = to_toml(&t).unwrap();
        assert!(!text.contains("version"), "{text}");
        assert_eq!(from_toml(&text).unwrap().version, None);

        t.version = Some(3);
        let text = to_toml(&t).unwrap();
        assert!(
            text.contains("name = \"Wrath\"\nversion = 3\n"),
            "next to the name: {text}"
        );
        assert_eq!(from_toml(&text).unwrap(), t);
        // written by hand, anywhere among the table's own lines
        let hand = from_toml("version = 12\nformat = 1\nname = \"By hand\"\n").unwrap();
        assert_eq!(hand.version, Some(12));
        assert_eq!(
            hand.format, 1,
            "the kind of file is another thing than the table's version"
        );
        // a whole number from 1 up, and nothing else
        for odd in ["0", "-1", "\"3\"", "1.5", "true", "[3]"] {
            let err = from_toml(&format!("name = \"Odd\"\nversion = {odd}\n")).unwrap_err();
            assert!(
                format!("{err:#}").contains("whole number from 1 up"),
                "{odd}: {err:#}"
            );
        }
    }

    #[test]
    fn a_table_and_its_extensions_can_each_name_a_readme() {
        let text = "name = \"Party\"\nversion = 2\nreadme = \"party.md\"\n\n[[extension]]\nfile = \"healing.rhai\"\nname = \"Healing\"\nreadme = \"docs/healing.md\"\nneeded = true\n\n[[extension]]\nfile = \"plain.rhai\"\n";
        let t = from_toml(text).unwrap();
        assert_eq!(t.readme_file(), Some("party.md"));
        assert_eq!(t.extensions[0].readme_file(), Some("docs/healing.md"));
        assert_eq!(t.extensions[1].readme_file(), None);
        // Save writes the lines back: the table's among its own lines, an extension's in its block
        let written = to_toml(&t).unwrap();
        assert!(
            written.contains("version = 2\nreadme = \"party.md\"\n"),
            "{written}"
        );
        assert!(written.contains("[[extension]]\nfile = \"healing.rhai\"\nname = \"Healing\"\nreadme = \"docs/healing.md\"\nneeded = true\n"), "{written}");
        assert_eq!(
            written.matches("readme").count(),
            2,
            "only where there is one: {written}"
        );
        assert_eq!(from_toml(&written).unwrap(), t);
        // a table without readmes has no such line, and a line with nothing in it names none
        assert!(!to_toml(&Table::default()).unwrap().contains("readme"));
        let blank =
            from_toml("readme = \"  \"\n\n[[extension]]\nfile = \"a.rhai\"\nreadme = \"\"\n")
                .unwrap();
        assert_eq!(blank.readme_file(), None);
        assert_eq!(blank.extensions[0].readme_file(), None);
        // spaces around a name don't count
        assert_eq!(
            from_toml("readme = \" party.md \"\n")
                .unwrap()
                .readme_file(),
            Some("party.md")
        );
    }

    #[test]
    fn an_extensions_line_can_carry_a_name_a_line_about_it_and_needed() {
        let mut t = Table::default();
        t.extensions.push(ExtensionRef {
            file: "wrath-2.7.0x.rhai".into(),
            name: Some("Wrath".into()),
            about: Some("Finds the game's values. The table's entries need it.".into()),
            readme: None,
            needed: true,
        });
        t.extensions.push(ExtensionRef {
            file: "wrath-2.7.0x-healing.rhai".into(),
            name: Some("Healing".into()),
            about: None,
            readme: None,
            needed: false,
        });
        t.extensions
            .push(ExtensionRef::new("scripts/plain-one.rhai"));
        let text = to_toml(&t).unwrap();
        assert!(text.contains("[[extension]]\nfile = \"wrath-2.7.0x.rhai\"\nname = \"Wrath\"\nabout = \"Finds the game's values. The table's entries need it.\"\nneeded = true\n"), "{text}");
        assert!(
            text.contains(
                "[[extension]]\nfile = \"wrath-2.7.0x-healing.rhai\"\nname = \"Healing\"\n"
            ),
            "{text}"
        );
        assert_eq!(
            text.matches("needed").count(),
            1,
            "only where it is true: {text}"
        );
        assert_eq!(text.matches("about").count(), 1, "{text}");
        assert!(
            text.ends_with("[[extension]]\nfile = \"scripts/plain-one.rhai\"\n"),
            "a plain line is the file and nothing else: {text}"
        );
        assert_eq!(from_toml(&text).unwrap(), t);

        // what is shown for each: its name, or the file's name without its ending
        let shown: Vec<String> = t.extensions.iter().map(ExtensionRef::shown_name).collect();
        assert_eq!(shown, ["Wrath", "Healing", "plain-one"]);
        let mut blank = ExtensionRef::new("C:\\Tables\\other.rhai");
        blank.name = Some("   ".into());
        assert_eq!(
            blank.shown_name(),
            "other",
            "a name with nothing in it is no name"
        );
        assert_eq!(
            ExtensionRef {
                name: Some("  Wrath ".into()),
                ..ExtensionRef::new("x.rhai")
            }
            .shown_name(),
            "Wrath"
        );
        // a table from before this existed
        let old = from_toml("[[extension]]\nfile = \"game.rhai\"\n").unwrap();
        assert_eq!(old.extensions, [ExtensionRef::new("game.rhai")]);
        assert!(
            !old.extensions[0].needed
                && old.extensions[0].name.is_none()
                && old.extensions[0].about.is_none()
        );
    }

    /// A table that uses none of the newer things is written exactly as 0.10.1 wrote it.
    #[test]
    fn a_table_without_the_new_things_is_written_as_before() {
        let mut t = Table {
            name: "Test game".into(),
            process: Some("game.exe".into()),
            ..Default::default()
        };
        t.entries
            .push(Entry::new("Gold", ValueType::U32, "game.exe+10"));
        t.extensions.push(ExtensionRef::new("game.rhai"));
        assert_eq!(
            to_toml(&t).unwrap(),
            "format = 1\nname = \"Test game\"\nprocess = \"game.exe\"\n\n[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"game.exe+10\"\n\n[[extension]]\nfile = \"game.rhai\"\n"
        );
    }

    /// What a CaelBit from before names for values does with a table that has them: the keys it
    /// doesn't know are skipped, so the table opens and its entries work, showing numbers. (That
    /// CaelBit can't write the keys back either: saving the table there loses the lists.)
    #[test]
    fn keys_this_version_doesnt_know_are_skipped() {
        let t = from_toml(
            "name = \"From later\"\nsomething_new = 3\n\n[[later]]\nname = \"x\"\n\n[[entry]]\nname = \"Gold\"\ntype = \"u32\"\naddress = \"1000\"\nnewer = \"yes\"\n\n[entry.more]\n0 = \"a\"\n",
        )
        .unwrap();
        assert_eq!(t.entries.len(), 1);
        assert_eq!(t.entries[0].name, "Gold");
    }

    #[test]
    fn a_one_way_freeze_follows_one_way_and_puts_back_the_other() {
        use crate::value::encode;
        use FreezeCheck::{Follow, Leave, PutBack};
        use FreezeKind::{Hold, NoDrop, NoRise};
        let check = |kind: FreezeKind, vt, kept: &str, now: &str| {
            kind.check(vt, &encode(vt, kept).unwrap(), &encode(vt, now).unwrap())
        };
        let (int, dec) = (ValueType::U32, ValueType::F32);
        assert_eq!(check(NoDrop, int, "100", "90"), PutBack);
        assert_eq!(check(NoDrop, int, "100", "300"), Follow);
        assert_eq!(check(NoDrop, int, "100", "100"), Leave);
        assert_eq!(check(NoRise, int, "100", "90"), Follow);
        assert_eq!(check(NoRise, int, "100", "300"), PutBack);
        assert_eq!(check(NoRise, int, "100", "100"), Leave);
        assert_eq!(check(NoDrop, dec, "50.5", "50.25"), PutBack);
        assert_eq!(check(NoRise, dec, "-1", "-2"), Follow);
        assert_eq!(check(NoDrop, ValueType::I32, "-5", "-3"), Follow);
        // plain hold puts back any other value
        assert_eq!(check(Hold, int, "100", "300"), PutBack);
        assert_eq!(check(Hold, int, "100", "90"), PutBack);
        assert_eq!(check(Hold, int, "100", "100"), Leave);
        // text is neither higher nor lower, so it is held whatever the setting
        assert_eq!(check(NoDrop, ValueType::String, "Kliff", "Zed"), PutBack);
        assert_eq!(check(NoRise, ValueType::String, "Kliff", "Kliff"), Leave);
        // a decimal number that has stopped being a number can't have risen: put it back
        assert_eq!(
            NoDrop.check(dec, &encode(dec, "1").unwrap(), &f32::NAN.to_le_bytes()),
            PutBack
        );
    }

    #[test]
    fn save_preserves_crlf_lf_and_utf8_bom_and_handles_corrupt_targets() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = Table {
            name: "Format test".into(),
            ..Default::default()
        };
        t.entries
            .push(Entry::new("Gold", ValueType::U32, "game.exe+10"));

        // New file defaults to LF without BOM.
        let lf_path = dir.path().join("lf.toml");
        save(&lf_path, &t).unwrap();
        let lf_bytes = std::fs::read(&lf_path).unwrap();
        assert!(!lf_bytes.starts_with(b"\xEF\xBB\xBF"));
        assert!(!lf_bytes.windows(2).any(|w| w == b"\r\n"));
        assert_eq!(load(&lf_path).unwrap(), t);

        // Existing CRLF without BOM preserves CRLF without BOM.
        let crlf_path = dir.path().join("crlf.toml");
        std::fs::write(&crlf_path, b"format = 1\r\nname = \"Old\"\r\n").unwrap();
        save(&crlf_path, &t).unwrap();
        let crlf_bytes = std::fs::read(&crlf_path).unwrap();
        assert!(!crlf_bytes.starts_with(b"\xEF\xBB\xBF"));
        assert!(crlf_bytes.windows(2).any(|w| w == b"\r\n"));
        let crlf_count = crlf_bytes.windows(2).filter(|w| *w == b"\r\n").count();
        let lf_count = crlf_bytes.iter().filter(|&&b| b == b'\n').count();
        assert_eq!(crlf_count, lf_count);
        assert_eq!(load(&crlf_path).unwrap(), t);

        // Existing CRLF + UTF-8 BOM preserves both without double BOM.
        let bom_path = dir.path().join("bom.toml");
        std::fs::write(&bom_path, b"\xEF\xBB\xBFformat = 1\r\nname = \"Old\"\r\n").unwrap();
        save(&bom_path, &t).unwrap();
        let bom_bytes = std::fs::read(&bom_path).unwrap();
        assert!(bom_bytes.starts_with(b"\xEF\xBB\xBF"));
        assert!(!bom_bytes.starts_with(b"\xEF\xBB\xBF\xEF\xBB\xBF"));
        assert!(bom_bytes.windows(2).any(|w| w == b"\r\n"));
        assert_eq!(load(&bom_path).unwrap(), t);

        // Corrupt non-UTF-8 existing target falls back cleanly to (Lf, false) and overwrites.
        let corrupt_path = dir.path().join("corrupt.toml");
        std::fs::write(&corrupt_path, [0xFF, 0xFE, 0x00, 0x80, 0x81]).unwrap();
        save(&corrupt_path, &t).unwrap();
        let corrupt_bytes = std::fs::read(&corrupt_path).unwrap();
        assert!(!corrupt_bytes.starts_with(b"\xEF\xBB\xBF"));
        assert_eq!(load(&corrupt_path).unwrap(), t);

        // Relative filename "out.toml" with empty parent() resolves cleanly.
        let rel = crate::util::validate_local_write_target(Path::new("out.toml")).unwrap();
        assert_eq!(rel.file_name().unwrap(), "out.toml");
    }

    #[test]
    fn load_and_save_reject_hostile_paths() {
        let t = Table::default();
        for bad in [
            r"\\server\share\table.toml",
            r"\\.\PhysicalDrive0",
            "table.toml:ads",
            "CON.toml",
        ] {
            assert!(load(Path::new(bad)).is_err(), "load should reject {bad}");
            assert!(
                save(Path::new(bad), &t).is_err(),
                "save should reject {bad}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn save_cleans_temp_file_when_target_is_readonly() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("readonly.toml");
        let t = Table::default();
        save(&target, &t).unwrap();
        let mut perms = std::fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&target, perms).unwrap();

        assert!(save(&target, &t).is_err());
        let left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["readonly.toml"], "temp files leaked: {left:?}");

        let mut perms = std::fs::metadata(&target).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = std::fs::set_permissions(&target, perms);
    }
}
