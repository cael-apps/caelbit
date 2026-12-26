//! The actions Claude can take. Each tool is a thin wrapper around `caelbit_app::api`, the same
//! functions the window calls, so the window and Claude can't drift apart.
//!
//! A tool returns `Ok(Done)` with a JSON value, or `Err(sentence)` when it can't do what was
//! asked. The sentence goes back to the model, so it says what to do next. Tools that change
//! something write a line to the Log tab (source "Claude") and tell the window to reload.

use caelbit_app::api;
use caelbit_app::AppState;
use caelbit_core::multiplier::Multiplier;
use caelbit_core::pointer::PointerScanOptions;
use caelbit_core::scan::{ScanKind, ScanOptions};
use caelbit_core::script::Control;
use caelbit_core::table::{Entry, FreezeKind, ValueNames};
use caelbit_core::value::{self, ValueType};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// How long a tool waits for a scan before it answers "still running", in seconds. The programs
/// Claude runs in give up on a tool after about a minute, so no tool waits longer than that.
const DEFAULT_WAIT: u64 = 45;
const MAX_WAIT: u64 = 50;

const VALUE_TYPES: &str = "u8, i8, u16, i16, u32, i32, u64, i64 (whole numbers of 1, 2, 4 or 8 bytes; i = can be negative), f32 (float), f64 (double), string (text), utf16 (wide text), bytes (hex bytes)";
const SCAN_TYPES: &str = "exact, bigger, smaller, between, unknown, changed, unchanged, increased, decreased, increased_by, decreased_by";
const ADDRESS_HELP: &str = "Hexadecimal text in CaelBit's address syntax, such as \"1F2A3B4C5D0\", \"Game.exe+1A2B3C\" or \"[[Game.exe+5A1F20]+40]+18\".";

type St = Arc<AppState>;

/// What a tool did.
struct Done {
    value: Value,
    /// A line for the Log tab; tools that only read leave it out.
    log: Option<String>,
}

fn read(value: Value) -> Result<Done, String> {
    Ok(Done { value, log: None })
}

fn changed(value: Value, log: String) -> Result<Done, String> {
    Ok(Done {
        value,
        log: Some(log),
    })
}

struct Tool {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    /// The `properties` and `required` of the input schema.
    props: fn() -> (Value, &'static [&'static str]),
    read_only: bool,
    /// Can it change the game's memory or throw something away?
    destructive: bool,
    idempotent: bool,
}

/// What a tool does, given what Claude sent with it.
type Run = fn(&St, &Value) -> Result<Done, String>;

fn no_props() -> (Value, &'static [&'static str]) {
    (json!({}), &[])
}

// ------------------------------------------------------------ reading arguments

fn str_arg<'a>(a: &'a Value, key: &str) -> Result<&'a str, String> {
    a.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing \"{key}\" (text)."))
}

fn opt_str<'a>(a: &'a Value, key: &str) -> Option<&'a str> {
    a.get(key).and_then(Value::as_str)
}

/// Text, or a number written as a number (models often send 5 where "5" is meant).
fn text_arg(a: &Value, key: &str) -> Option<String> {
    match a.get(key) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn opt_u64(a: &Value, key: &str) -> Result<Option<u64>, String> {
    match a.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("\"{key}\" has to be a whole number, zero or more.")),
    }
}

fn u64_arg(a: &Value, key: &str) -> Result<u64, String> {
    opt_u64(a, key)?.ok_or_else(|| format!("Missing \"{key}\" (a whole number)."))
}

/// The `wait_seconds` argument: how long to wait for a scan.
fn wait_arg(a: &Value) -> Result<Option<Duration>, String> {
    Ok(opt_u64(a, "wait_seconds")?.map(|n| Duration::from_secs(n.min(MAX_WAIT))))
}

fn wait_prop(what: &str) -> Value {
    json!({ "type": "integer", "minimum": 0, "maximum": MAX_WAIT, "description": format!("How many seconds to wait for {what} before answering \"still running\" (default {DEFAULT_WAIT}, at most {MAX_WAIT}).") })
}

const STILL_RUNNING: &str = "It is still running. Call caelbit_status with wait_seconds to wait for it; when running_job is gone, the status has the result.";

fn opt_bool(a: &Value, key: &str) -> Option<bool> {
    a.get(key).and_then(Value::as_bool)
}

fn ids_arg(a: &Value) -> Result<Vec<u64>, String> {
    let list = a
        .get("ids")
        .and_then(Value::as_array)
        .ok_or("Missing \"ids\" (a list of entry ids from caelbit_table_list).")?;
    let ids: Option<Vec<u64>> = list.iter().map(Value::as_u64).collect();
    match ids {
        Some(v) if !v.is_empty() => Ok(v),
        _ => Err(
            "\"ids\" has to be a list of entry ids (whole numbers) from caelbit_table_list.".into(),
        ),
    }
}

fn parse_type(key: &str) -> Result<ValueType, String> {
    ValueType::from_key(key)
        .ok_or_else(|| format!("Unknown value type \"{key}\". Use one of: {VALUE_TYPES}."))
}

fn type_arg(a: &Value, key: &str) -> Result<ValueType, String> {
    parse_type(str_arg(a, key)?)
}

const MULTIPLIER_HELP: &str = "For a game that keeps its numbers a fixed number of times larger than it shows them: how many times. With 100000, an entry whose memory holds 50000000 is shown and set as 500. Only for numbers";

/// The `multiplier` argument for an entry of this type: not there, taken away, or a new one.
fn multiplier_arg(a: &Value, vt: ValueType) -> Result<Option<Option<Multiplier>>, String> {
    let Some(text) = text_arg(a, "multiplier") else {
        return Ok(None);
    };
    let m = Multiplier::from_text(&text).map_err(|e| e.to_string())?;
    if m.is_some() && !vt.is_numeric() {
        return Err("A multiplier is only for numbers, not for text or bytes.".into());
    }
    Ok(Some(m))
}

/// A value type in the words the window uses (for Log lines, which the user reads).
fn in_words(vt: ValueType) -> &'static str {
    match vt {
        ValueType::U8 => "1-byte whole number",
        ValueType::I8 => "1-byte whole number, can be negative",
        ValueType::U16 => "2-byte whole number",
        ValueType::I16 => "2-byte whole number, can be negative",
        ValueType::U32 => "4-byte whole number",
        ValueType::I32 => "4-byte whole number, can be negative",
        ValueType::U64 => "8-byte whole number",
        ValueType::I64 => "8-byte whole number, can be negative",
        ValueType::F32 => "decimal number (float)",
        ValueType::F64 => "decimal number, precise (double)",
        ValueType::String => "text",
        ValueType::Utf16 => "wide text (UTF-16)",
        ValueType::Bytes => "bytes",
    }
}

fn hex(addr: u64) -> String {
    format!("0x{addr:X}")
}

/// A plain hexadecimal number (with or without 0x)?
fn plain_hex(text: &str) -> Option<u64> {
    let t = text.trim();
    let t = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(t, 16).ok()
}

fn address_arg(st: &St, a: &Value, key: &str) -> Result<u64, String> {
    let expr = a
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing \"{key}\". {ADDRESS_HELP}"))?;
    st.resolve_address(expr)
}

fn names_of(st: &St, ids: &[u64]) -> String {
    let table = st.table_get();
    let names: Vec<String> = table
        .entries
        .iter()
        .filter(|e| ids.contains(&e.id))
        .map(|e| e.entry.name.clone())
        .collect();
    match names.len() {
        0 => "nothing".into(),
        1..=3 => names.join(", "),
        n => format!("{} and {} more", names[..2].join(", "), n - 2),
    }
}

// ------------------------------------------------------------ program

fn status_props() -> (Value, &'static [&'static str]) {
    (
        json!({ "wait_seconds": { "type": "integer", "minimum": 0, "maximum": MAX_WAIT, "description": format!("If a scan is running, wait up to this many seconds for it to finish before answering (default 0, at most {MAX_WAIT}).") } }),
        &[],
    )
}

fn status(st: &St, a: &Value) -> Result<Done, String> {
    if let Some(wait) = wait_arg(a)? {
        st.wait_job(wait);
    }
    let s = st.status();
    let table = st.table_get();
    let scan = s.scan_count.map(|found| {
        json!({ "found": found, "scans_done": s.scan_passes, "value_type": st.scan_results(0, 0).value_type.map(|t| t.key()), "can_undo": s.scan_can_undo, "busy": s.scan_busy })
    });
    let job = s.job.as_ref().filter(|j| j.running).map(|j| json!({ "kind": j.kind, "stage": j.stage, "done": j.done, "total": j.total, "elapsed_ms": j.elapsed_ms }));
    read(json!({
        "caelbit_version": env!("CARGO_PKG_VERSION"),
        "attached": s.attached.as_ref().map(|a| json!({ "pid": a.pid, "name": a.name, "bits": a.bits, "engine": a.engine })),
        "scan": scan,
        "table": { "name": table.name, "version": table.version, "entries": table.entries.len(), "unsaved_changes": table.dirty, "file": table.path },
        "pointer_scan": { "found": s.pointer_count },
        "running_job": job,
    }))
}

fn list_programs_props() -> (Value, &'static [&'static str]) {
    (
        json!({ "filter": { "type": "string", "description": "Only programs whose name contains this text (upper and lower case don't matter). Example: \"wrath\"." } }),
        &[],
    )
}

fn list_programs(_st: &St, a: &Value) -> Result<Done, String> {
    const LIMIT: usize = 100;
    let filter = opt_str(a, "filter").unwrap_or("").to_lowercase();
    let all: Vec<_> = api::list_processes()
        .into_iter()
        .filter(|p| filter.is_empty() || p.name.to_lowercase().contains(&filter))
        .collect();
    let total = all.len();
    let programs: Vec<Value> = all
        .iter()
        .take(LIMIT)
        .map(|p| json!({ "pid": p.pid, "name": p.name }))
        .collect();
    let mut out = json!({ "total": total, "programs": programs });
    if total > LIMIT {
        out["note"] = json!(format!(
            "Only the first {LIMIT} are listed. Pass \"filter\" with part of the program's name."
        ));
    }
    read(out)
}

fn attach_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "pid": { "type": "integer", "description": "The program's process id, from caelbit_list_programs." },
            "name": { "type": "string", "description": "The program's file name, such as \"Wrath.exe\" (\".exe\" may be left off). Use pid when several programs have the same name." }
        }),
        &[],
    )
}

fn attach(st: &St, a: &Value) -> Result<Done, String> {
    let pid = match opt_u64(a, "pid")? {
        Some(pid) => pid as u32,
        None => {
            let name =
                opt_str(a, "name").ok_or("Pass \"pid\" or \"name\" to say which program.")?;
            let wanted = name.to_lowercase();
            let wanted = wanted.strip_suffix(".exe").unwrap_or(&wanted);
            let found: Vec<_> = api::list_processes()
                .into_iter()
                .filter(|p| {
                    let n = p.name.to_lowercase();
                    n.strip_suffix(".exe").unwrap_or(&n) == wanted
                })
                .collect();
            match found.len() {
                0 => return Err(format!("No running program is called \"{name}\". Use caelbit_list_programs to see what is running.")),
                1 => found[0].pid,
                n => {
                    let pids: Vec<String> = found.iter().map(|p| p.pid.to_string()).collect();
                    return Err(format!("{n} running programs are called \"{name}\" (pids {}). Pass \"pid\" to choose one.", pids.join(", ")));
                }
            }
        }
    };
    let info = st.attach(pid)?;
    changed(
        json!({ "pid": info.pid, "name": info.name, "bits": info.bits, "modules": info.modules }),
        format!("Chose the program {} (pid {})", info.name, info.pid),
    )
}

fn detach(st: &St, _a: &Value) -> Result<Done, String> {
    st.detach(Some("Detached"));
    changed(json!({ "attached": null }), "Let go of the program".into())
}

// ------------------------------------------------------------ scanning

fn scan_kind(a: &Value) -> Result<(ScanKind, String), String> {
    let scan_type =
        str_arg(a, "scan_type").map_err(|e| format!("{e} Use one of: {SCAN_TYPES}."))?;
    let value = text_arg(a, "value");
    let value2 = text_arg(a, "value2");
    let need = |v: &Option<String>, what: &str| {
        v.clone()
            .ok_or_else(|| format!("Scan type \"{scan_type}\" needs \"{what}\"."))
    };
    let (kind, words) = match scan_type {
        "exact" | "bigger" | "smaller" | "increased_by" | "decreased_by" => {
            let v = need(&value, "value")?;
            (
                json!({ "kind": scan_type, "value": v }),
                format!("{} {v}", scan_type.replace('_', " ")),
            )
        }
        "between" => {
            let (low, high) = (need(&value, "value")?, need(&value2, "value2")?);
            (
                json!({ "kind": "between", "low": low, "high": high }),
                format!("between {low} and {high}"),
            )
        }
        "unknown" | "changed" | "unchanged" | "increased" | "decreased" => {
            (json!({ "kind": scan_type }), scan_type.to_string())
        }
        other => {
            return Err(format!(
                "Unknown scan type \"{other}\". Use one of: {SCAN_TYPES}."
            ))
        }
    };
    let kind: ScanKind = serde_json::from_value(kind).map_err(|e| e.to_string())?;
    Ok((kind, words))
}

/// Wait for the scan that was just started and report how it ended.
fn finish_scan(st: &St, wait: Duration, what: &str) -> Result<Option<u64>, String> {
    match st.wait_job(wait) {
        Some(job) if job.running => Ok(None),
        Some(job) => match job.error {
            Some(e) => Err(format!("The {what} stopped: {e}")),
            None => Ok(Some(job.elapsed_ms)),
        },
        None => Ok(Some(0)),
    }
}

fn scan_out(st: &St, took: Option<u64>) -> Value {
    match took {
        None => json!({ "still_running": true, "note": STILL_RUNNING }),
        Some(ms) => {
            let found = st.status().scan_count.unwrap_or(0);
            let mut out = json!({ "found": found, "took_ms": ms });
            if found == 0 {
                out["note"] = json!("Nothing matched. The game may store the number differently: try another value type (f32 is common for health), or scan for a number it could be worked out from. caelbit_scan_undo brings back the results from before this scan.");
            }
            out
        }
    }
}

fn scan_first_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "value_type": { "type": "string", "description": format!("How the number is stored. One of: {VALUE_TYPES}. Most game numbers are i32 or f32.") },
            "scan_type": { "type": "string", "description": "For a first scan: exact, bigger, smaller, between, or unknown (unknown starting value: keeps everything, to narrow down with increased/decreased next scans)." },
            "value": { "type": "string", "description": "The number to look for, as shown in the game. Not needed for unknown. For between: the low end." },
            "value2": { "type": "string", "description": "For between: the high end." },
            "aligned": { "type": "boolean", "description": "Only look at positions lined up to the value's size (default true: much faster, almost always right)." },
            "writable_only": { "type": "boolean", "description": "Only scan memory the program can change (default true: where game values live)." },
            "include_mapped": { "type": "boolean", "description": "Also scan mapped files and shared memory (default false)." },
            "wait_seconds": wait_prop("the scan")
        }),
        &["value_type", "scan_type"],
    )
}

fn scan_first(st: &St, a: &Value) -> Result<Done, String> {
    let vt = type_arg(a, "value_type")?;
    let (kind, words) = scan_kind(a)?;
    let options: ScanOptions = serde_json::from_value(json!({
        "value_type": vt.key(),
        "aligned": opt_bool(a, "aligned").unwrap_or(true),
        "writable_only": opt_bool(a, "writable_only").unwrap_or(true),
        "include_mapped": opt_bool(a, "include_mapped").unwrap_or(false),
    }))
    .map_err(|e| e.to_string())?;
    let wait = wait_arg(a)?.unwrap_or(Duration::from_secs(DEFAULT_WAIT));
    st.scan_start(true, options, kind)?;
    let took = finish_scan(st, wait, "scan")?;
    let out = scan_out(st, took);
    changed(
        out.clone(),
        format!(
            "First scan for {words} ({}): {}",
            in_words(vt),
            summary(&out)
        ),
    )
}

fn summary(out: &Value) -> String {
    match out["found"].as_u64() {
        Some(1) => "1 result".into(),
        Some(n) => format!("{n} results"),
        None => "still running".into(),
    }
}

fn scan_next_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "scan_type": { "type": "string", "description": format!("How to narrow the earlier results. One of: {SCAN_TYPES} (unknown is for first scans only).") },
            "value": { "type": "string", "description": "The number, for exact, bigger, smaller, increased_by and decreased_by. For between: the low end." },
            "value2": { "type": "string", "description": "For between: the high end." },
            "wait_seconds": wait_prop("the scan")
        }),
        &["scan_type"],
    )
}

fn scan_next(st: &St, a: &Value) -> Result<Done, String> {
    let (kind, words) = scan_kind(a)?;
    let vt = st
        .scan_results(0, 0)
        .value_type
        .ok_or("Do a first scan before a next scan (caelbit_scan_first).")?;
    let options: ScanOptions =
        serde_json::from_value(json!({ "value_type": vt.key() })).map_err(|e| e.to_string())?;
    let wait = wait_arg(a)?.unwrap_or(Duration::from_secs(DEFAULT_WAIT));
    st.scan_start(false, options, kind)?;
    let took = finish_scan(st, wait, "scan")?;
    let out = scan_out(st, took);
    changed(
        out.clone(),
        format!("Next scan for {words}: {}", summary(&out)),
    )
}

fn scan_undo(st: &St, _a: &Value) -> Result<Done, String> {
    st.scan_undo()?;
    let found = st.status().scan_count.unwrap_or(0);
    changed(
        json!({ "found": found }),
        format!("Undid the last scan: back to {found} results"),
    )
}

fn scan_reset(st: &St, _a: &Value) -> Result<Done, String> {
    st.scan_reset()?;
    changed(json!({ "scan": null }), "Cleared the scan".into())
}

fn page_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "offset": { "type": "integer", "description": "How many results to skip (default 0)." },
            "limit": { "type": "integer", "description": "How many results to return (default 50, at most 200)." }
        }),
        &[],
    )
}

fn page(a: &Value) -> Result<(u64, usize), String> {
    Ok((
        opt_u64(a, "offset")?.unwrap_or(0),
        opt_u64(a, "limit")?.unwrap_or(50).clamp(1, 200) as usize,
    ))
}

fn scan_results(st: &St, a: &Value) -> Result<Done, String> {
    let (offset, limit) = page(a)?;
    let r = st.scan_results(offset, limit);
    let Some(vt) = r.value_type else {
        return Err("There is no scan yet. Start with caelbit_scan_first.".into());
    };
    let rows: Vec<Value> = r.rows.iter().map(|x| json!({ "address": hex(x.addr), "place": x.place, "value": x.value, "at_last_scan": x.prev })).collect();
    read(json!({ "total": r.total, "value_type": vt.key(), "offset": offset, "rows": rows }))
}

// ------------------------------------------------------------ table

/// How many names of one list a table listing carries. A list can hold thousands (every item
/// in a game), and the listing is asked for often.
const MAX_NAMES_LISTED: usize = 200;

/// A list of names for values as number → name, its first [`MAX_NAMES_LISTED`] names at most,
/// and whether some were left out.
fn names_json(names: &ValueNames) -> (Value, bool) {
    let map: serde_json::Map<String, Value> = names
        .pairs()
        .iter()
        .take(MAX_NAMES_LISTED)
        .map(|(number, name)| (number.clone(), json!(name)))
        .collect();
    (Value::Object(map), names.len() > MAX_NAMES_LISTED)
}

fn table_list(st: &St, _a: &Value) -> Result<Done, String> {
    let table = st.table_get();
    let values = st.table_values();
    let mut cut = false;
    let mut names_of_list = |names: &ValueNames| {
        let (map, left_out) = names_json(names);
        cut |= left_out;
        map
    };
    let entries: Vec<Value> = table
        .entries
        .iter()
        .map(|e| {
            let v = values.iter().find(|v| v.id == e.id);
            let entry = serde_json::to_value(&e.entry).unwrap_or(Value::Null);
            // names for the entry's values: its own (names_for_values), or a list of the table's (value_list)
            let numeric = e.entry.value_type.is_numeric();
            let own = numeric && !e.entry.values.is_empty();
            json!({
                "id": e.id,
                "name": e.entry.name,
                "value_type": e.entry.value_type.key(),
                "address": entry.get("address").cloned().unwrap_or(Value::Null),
                "offsets": entry.get("offsets").cloned().unwrap_or_else(|| json!([])),
                "group": e.entry.group,
                "frozen": e.frozen,
                "freeze_way": serde_json::to_value(e.entry.freeze).unwrap_or(Value::Null),
                "value": v.and_then(|v| v.value.clone()),
                "value_name": v.and_then(|v| v.value_name.clone()),
                "multiplier": entry.get("multiplier").cloned().unwrap_or(Value::Null),
                "in_memory": v.and_then(|v| v.in_memory.clone()),
                "names_for_values": if own { names_of_list(&e.entry.values) } else { Value::Null },
                "value_list": if numeric && !own { json!(e.entry.list) } else { Value::Null },
                "now_at": v.and_then(|v| v.addr).map(hex),
                "problem": v.and_then(|v| v.error.clone()),
                "linked_copies": e.entry.copies.len(),
            })
        })
        .collect();
    let mut out = json!({ "name": table.name, "version": table.version, "file": table.path, "unsaved_changes": table.dirty, "entries": entries });
    if !table.lists.is_empty() {
        let lists: serde_json::Map<String, Value> = table
            .lists
            .iter()
            .map(|l| (l.name.clone(), names_of_list(&l.values)))
            .collect();
        out["value_lists"] = Value::Object(lists);
    }
    if cut {
        out["note"] = json!(format!("A list with more than {MAX_NAMES_LISTED} names shows its first {MAX_NAMES_LISTED} here. CaelBit itself knows all of them: value_name is right for every value, and any name on a list can be used with caelbit_table_set_value."));
    }
    read(out)
}

fn table_open_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "path": { "type": "string", "description": "The full path of the table on this PC: a table file (.toml) or a one-file table (.zip)." },
            "discard_unsaved": { "type": "boolean", "description": "Only when the table that is open now has unsaved changes and the user said they can go (default false)." }
        }),
        &["path"],
    )
}

fn table_open(st: &St, a: &Value) -> Result<Done, String> {
    let path = str_arg(a, "path")?;
    let discard = opt_bool(a, "discard_unsaved").unwrap_or(false);
    let t = st.table_open_from_outside(path, discard)?;
    let ext = t.extensions_on_open.as_ref();
    let waiting: Vec<&str> = ext
        .filter(|e| e.ask)
        .map(|e| e.extensions.iter().map(|x| x.name.as_str()).collect())
        .unwrap_or_default();
    let mut out = json!({
        "name": t.name,
        "version": t.version,
        "file": t.path,
        "entries": t.entries.len(),
        "for_program": t.process,
        "turned_on": ext.map(|e| e.turned_on.clone()).unwrap_or_default(),
        "could_not_turn_on": ext.map(|e| e.failed.iter().map(|f| json!({ "name": f.name, "error": f.error })).collect::<Vec<_>>()).unwrap_or_default(),
        "waiting_for_a_choice": waiting,
    });
    if !waiting.is_empty() {
        out["note"] = json!("The user hasn't chosen yet whether these extensions may run, or a script has changed since, so none was turned on. Ask them, then turn on the ones they want with caelbit_extension_set, in this order.");
    }
    let version = t
        .version
        .map(|v| format!(", version {v}"))
        .unwrap_or_default();
    changed(out, format!("Opened the table \"{}\"{version}", t.name))
}

// ------------------------------------------------------------ extensions

/// What an extension shows in the Extensions tab, in its order. Only to look at.
fn shown_control(c: &Control) -> Value {
    match c {
        Control::Section { label, .. } => json!({ "section": label }),
        Control::Label { label, text, .. } => json!({ "text": label, "says": text }),
        Control::Button { label, .. } => json!({ "button": label }),
        Control::Toggle { label, on, .. } => json!({ "switch": label, "on": on }),
        Control::Number { label, value, .. } => json!({ "box": label, "holds": value }),
        Control::Picker { label, text, .. } => json!({ "list": label, "chosen": text }),
    }
}

fn extension(e: &api::ExtOut) -> Value {
    let mut out = json!({
        "index": e.index,
        "name": e.name,
        "about": e.about,
        "needed": e.needed,
        "file": e.path,
        "on": e.enabled,
    });
    if let Some(error) = &e.error {
        out["error"] = json!(error);
    }
    if e.enabled {
        out["shows"] = e.controls.iter().map(shown_control).collect();
    }
    out
}

fn extension_list(st: &St, _a: &Value) -> Result<Done, String> {
    let list: Vec<Value> = st.ext_state().iter().map(extension).collect();
    read(json!({ "extensions": list }))
}

fn extension_set_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "index": { "type": "integer", "minimum": 0, "description": "Which extension: its index from caelbit_extension_list." },
            "action": { "type": "string", "enum": ["on", "off", "reload"], "description": "\"on\" or \"off\", or \"reload\" to read the script of one that is on again, after its file was changed." }
        }),
        &["index", "action"],
    )
}

fn extension_set(st: &St, a: &Value) -> Result<Done, String> {
    let index = u64_arg(a, "index")? as usize;
    let name = st.ext_state().get(index).map(|e| e.name.clone()).ok_or(
        "The table has no extension with that index. caelbit_extension_list shows which it has.",
    )?;
    let did = match str_arg(a, "action")? {
        "on" => {
            st.ext_switch_from_outside(index, true)?;
            "Turned on the extension"
        }
        "off" => {
            st.ext_switch_from_outside(index, false)?;
            "Turned off the extension"
        }
        "reload" => {
            st.ext_reload(index)?;
            "Read the script again of the extension"
        }
        _ => return Err("\"action\" has to be \"on\", \"off\" or \"reload\".".into()),
    };
    let now = st.ext_state().get(index).map(extension);
    changed(json!(now), format!("{did} \"{name}\""))
}

// ------------------------------------------------------------ the Log

const LOG_LINES: u64 = 100;
const LOG_MOST: u64 = 1000;

fn log_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "after": { "type": "integer", "minimum": 0, "description": "Only lines after this one: pass the \"newest\" of an earlier answer to see what is new since then." },
            "limit": { "type": "integer", "minimum": 1, "maximum": LOG_MOST, "description": format!("The most lines to give (default {LOG_LINES}). When there are more, the newest ones are given.") }
        }),
        &[],
    )
}

fn log_lines(st: &St, a: &Value) -> Result<Done, String> {
    let after = opt_u64(a, "after")?.unwrap_or(0);
    let limit = opt_u64(a, "limit")?.unwrap_or(LOG_LINES).clamp(1, LOG_MOST) as usize;
    let all = st.log_since(after);
    let left_out = all.len().saturating_sub(limit);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let lines: Vec<Value> = all[left_out..]
        .iter()
        .map(|l| json!({ "line": l.seq, "seconds_ago": now.saturating_sub(l.time_ms) / 1000, "source": l.source, "level": l.level, "text": l.text }))
        .collect();
    let mut out = json!({
        "lines": lines,
        "newest": all.last().map_or(after, |l| l.seq),
    });
    if left_out > 0 {
        out["older_lines_left_out"] = json!(left_out);
    }
    read(out)
}

fn table_add_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "address": { "type": "string", "description": format!("Where the value is. {ADDRESS_HELP} An address from caelbit_scan_results can be passed as it is.") },
            "value_type": { "type": "string", "description": format!("One of: {VALUE_TYPES}.") },
            "name": { "type": "string", "description": "What to call the entry, such as \"Gold\"." },
            "offsets": { "type": "array", "items": { "type": "string" }, "description": "For a pointer chain: hex offsets applied in this order, such as [\"40\", \"18\"]." },
            "length": { "type": "integer", "description": "Size in bytes. Only for string, utf16 and bytes." },
            "group": { "type": "string", "description": "A group name, to show entries together." },
            "multiplier": { "type": "number", "description": format!("{MULTIPLIER_HELP}.") }
        }),
        &["address", "value_type"],
    )
}

fn table_add(st: &St, a: &Value) -> Result<Done, String> {
    let address = str_arg(a, "address").map_err(|e| format!("{e} {ADDRESS_HELP}"))?;
    let vt = type_arg(a, "value_type")?;
    let multiplier = multiplier_arg(a, vt)?.flatten().map(|m| m.to_string());
    let name = opt_str(a, "name");
    let length = opt_u64(a, "length")?.map(|n| n as u32);
    let has_offsets = a
        .get("offsets")
        .and_then(Value::as_array)
        .map(|o| !o.is_empty())
        .unwrap_or(false);
    let group = opt_str(a, "group").filter(|g| !g.is_empty());
    let attached = st.proc().is_some();
    let id = match plain_hex(address) {
        // a plain address: store it the way the window does (as program-file + offset when it
        // is inside one, which survives restarts)
        Some(addr) if !has_offsets && attached => {
            let id = st.entry_add_address(addr, vt, name, length);
            if group.is_some() || multiplier.is_some() {
                let patch = caelbit_app::state::EntryPatch {
                    group: group.map(String::from),
                    multiplier,
                    ..Default::default()
                };
                st.entries_patch(&[id], &patch)?;
            }
            id
        }
        _ => {
            if attached && !has_offsets {
                st.resolve_address(address)
                    .map_err(|e| format!("That address doesn't work: {e}"))?;
            }
            let mut spec = json!({ "name": name.unwrap_or("New entry"), "type": vt.key(), "address": address });
            if let Some(o) = a.get("offsets") {
                spec["offsets"] = o.clone();
            }
            if let Some(n) = length {
                spec["length"] = json!(n);
            }
            if let Some(g) = group {
                spec["group"] = json!(g);
            }
            if let Some(m) = multiplier {
                spec["multiplier"] = json!(m);
            }
            let entry: Entry =
                serde_json::from_value(spec).map_err(|e| format!("That entry isn't valid: {e}"))?;
            st.entry_add(entry)
        }
    };
    changed(
        json!({ "id": id }),
        format!("Added \"{}\" to the table", names_of(st, &[id])),
    )
}

fn ids_props() -> Value {
    json!({ "type": "array", "items": { "type": "integer" }, "description": "Entry ids from caelbit_table_list." })
}

fn table_set_value_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "ids": ids_props(),
            "value": { "type": "string", "description": "The new value, as the game shows it: for an entry with a multiplier, CaelBit works out the number for the memory itself. For an entry that has names for its values (caelbit_table_list shows them), one of those names works too. All listed entries (and their linked copies) are written together." }
        }),
        &["ids", "value"],
    )
}

fn table_set_value(st: &St, a: &Value) -> Result<Done, String> {
    let ids = ids_arg(a)?;
    let value = text_arg(a, "value").ok_or("Missing \"value\".")?;
    let names = names_of(st, &ids);
    let w = st.entries_set_value(&ids, &value)?;
    changed(
        json!({ "written": true, "warning": w.warning, "change_id": w.change, "note": "If the game changes the value straight back, this address is only a copy for the screen: find the number it is worked out from. caelbit_undo_change with change_id puts the old value back." }),
        format!("Set {names} to {value}"),
    )
}

fn table_freeze_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "ids": ids_props(),
            "on": { "type": "boolean", "description": "true to freeze (CaelBit keeps putting the value back, many times a second), false to unfreeze." },
            "way": { "type": "string", "description": "How to freeze. \"hold\": keep the value fixed. \"no_drop\": the value may rise, and is put back whenever it falls (for health: healing works, damage is undone). \"no_rise\": the reverse. The choice is kept with the entry. Leave it out to use the entry's own way (caelbit_table_list shows it as freeze_way; \"hold\" unless it was changed)." }
        }),
        &["ids", "on"],
    )
}

fn table_freeze(st: &St, a: &Value) -> Result<Done, String> {
    let ids = ids_arg(a)?;
    let on = opt_bool(a, "on").ok_or("Missing \"on\" (true or false).")?;
    let way = match opt_str(a, "way") {
        None => None,
        Some(w) => Some(serde_json::from_value::<FreezeKind>(json!(w)).map_err(|_| {
            format!("\"{w}\" isn't a way to freeze. Use \"hold\", \"no_drop\" or \"no_rise\".")
        })?),
    };
    let names = names_of(st, &ids);
    if let Some(way) = way {
        st.entries_patch(
            &ids,
            &caelbit_app::state::EntryPatch {
                freeze: Some(way),
                ..Default::default()
            },
        )?;
    }
    let warning = st.entries_freeze(&ids, on)?;
    let how = match way {
        Some(FreezeKind::NoDrop) => " (it may rise, but not fall)",
        Some(FreezeKind::NoRise) => " (it may fall, but not rise)",
        _ => "",
    };
    changed(
        json!({ "frozen": on, "warning": warning }),
        format!(
            "{} {names}{}",
            if on { "Froze" } else { "Unfroze" },
            if on { how } else { "" }
        ),
    )
}

fn table_update_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "id": { "type": "integer", "description": "The entry's id from caelbit_table_list." },
            "name": { "type": "string", "description": "A new name." },
            "group": { "type": "string", "description": "A new group name; empty text takes it out of its group." },
            "value_type": { "type": "string", "description": format!("A new value type. One of: {VALUE_TYPES}.") },
            "hex": { "type": "boolean", "description": "Show the value in hexadecimal. Not together with a multiplier." },
            "multiplier": { "type": "number", "description": format!("{MULTIPLIER_HELP}; 1 takes it away. The game's memory stays as it is, and so do the entry's step, hotkeys and names for values: they are read as the game's numbers.") },
            "notes": { "type": "string", "description": "Notes kept with the entry." }
        }),
        &["id"],
    )
}

fn table_update(st: &St, a: &Value) -> Result<Done, String> {
    let id = u64_arg(a, "id")?;
    let mut entry = st
        .table_get()
        .entries
        .into_iter()
        .find(|e| e.id == id)
        .map(|e| e.entry)
        .ok_or("That entry no longer exists. Use caelbit_table_list to see the current ids.")?;
    if let Some(n) = opt_str(a, "name") {
        entry.name = n.to_string();
    }
    if let Some(g) = opt_str(a, "group") {
        entry.group = if g.is_empty() {
            None
        } else {
            Some(g.to_string())
        };
    }
    if let Some(t) = opt_str(a, "value_type") {
        entry.value_type = parse_type(t)?;
    }
    if let Some(m) = multiplier_arg(a, entry.value_type)? {
        entry.multiplier = m;
    }
    if let Some(h) = opt_bool(a, "hex") {
        if h && entry.multiplier.is_some() {
            return Err("An entry with a multiplier can't be shown as hex. A multiplier of 1 takes the multiplier away.".into());
        }
        entry.hex = h;
    }
    if let Some(n) = opt_str(a, "notes") {
        entry.notes = if n.is_empty() {
            None
        } else {
            Some(n.to_string())
        };
    }
    let name = entry.name.clone();
    st.entry_update(id, entry)?;
    changed(
        json!({ "id": id, "name": name }),
        format!("Changed the entry \"{name}\""),
    )
}

fn table_delete_props() -> (Value, &'static [&'static str]) {
    (json!({ "ids": ids_props() }), &["ids"])
}

fn table_delete(st: &St, a: &Value) -> Result<Done, String> {
    let ids = ids_arg(a)?;
    let names = names_of(st, &ids);
    let before = st.table_get().entries.len();
    st.entry_delete(&ids);
    let removed = before - st.table_get().entries.len();
    if removed == 0 {
        return Err(
            "Those entries no longer exist. Use caelbit_table_list to see the current ids.".into(),
        );
    }
    changed(
        json!({ "removed": removed }),
        format!("Removed {names} from the table"),
    )
}

// ------------------------------------------------------------ memory

fn read_memory_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "address": { "type": "string", "description": ADDRESS_HELP },
            "length": { "type": "integer", "description": "How many bytes to return as hex (default 64, at most 1024). Used when value_type is left out." },
            "value_type": { "type": "string", "description": "Read numbers of this type instead of raw bytes: u8, i8, u16, i16, u32, i32, u64, i64, f32 or f64." },
            "count": { "type": "integer", "description": "With value_type: how many numbers in a row to read (default 1, at most 256)." }
        }),
        &["address"],
    )
}

fn read_memory(st: &St, a: &Value) -> Result<Done, String> {
    let addr = address_arg(st, a, "address")?;
    let readable = |ok: &[(usize, usize)], from: usize, to: usize| {
        ok.iter().any(|(s, e)| *s <= from && to <= *e)
    };
    const UNREADABLE: &str = "That memory can't be read: nothing is there. Check the address.";
    match opt_str(a, "value_type") {
        Some(t) => {
            let vt = parse_type(t)?;
            if !vt.is_numeric() {
                return Err("value_type here has to be a number type. Leave it out and pass \"length\" to read text or bytes as hex.".into());
            }
            let count = opt_u64(a, "count")?.unwrap_or(1).clamp(1, 256) as usize;
            let size = vt.size();
            let mem = st.read_memory(addr, size * count)?;
            if mem.ok.is_empty() {
                return Err(UNREADABLE.into());
            }
            let values: Vec<Value> = (0..count)
                .map(|i| {
                    let (from, to) = (i * size, (i + 1) * size);
                    let value = if readable(&mem.ok, from, to) {
                        Value::String(value::decode(vt, &mem.bytes[from..to], false))
                    } else {
                        Value::Null
                    };
                    json!({ "address": hex(addr + from as u64), "value": value })
                })
                .collect();
            read(json!({ "value_type": vt.key(), "values": values }))
        }
        None => {
            let len = opt_u64(a, "length")?.unwrap_or(64).clamp(1, 1024) as usize;
            let mem = st.read_memory(addr, len)?;
            if mem.ok.is_empty() {
                return Err(UNREADABLE.into());
            }
            let text: Vec<String> = mem
                .bytes
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    if readable(&mem.ok, i, i + 1) {
                        format!("{b:02X}")
                    } else {
                        "??".into()
                    }
                })
                .collect();
            read(
                json!({ "address": hex(addr), "hex": text.join(" "), "module": mem.module.map(|m| m.name) }),
            )
        }
    }
}

fn write_memory_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "address": { "type": "string", "description": ADDRESS_HELP },
            "value_type": { "type": "string", "description": format!("One of: {VALUE_TYPES}.") },
            "value": { "type": "string", "description": "The value to write. For bytes: hex such as \"64 00 00 00\"." }
        }),
        &["address", "value_type", "value"],
    )
}

fn write_memory(st: &St, a: &Value) -> Result<Done, String> {
    let addr = address_arg(st, a, "address")?;
    let vt = type_arg(a, "value_type")?;
    let value = text_arg(a, "value").ok_or("Missing \"value\".")?;
    let w = st.write_addresses(&[addr], vt, &value)?;
    changed(
        json!({ "address": hex(addr), "written": true, "warning": w.warning, "change_id": w.change }),
        format!("Wrote {value} ({}) at {}", in_words(vt), hex(addr)),
    )
}

fn undo_change_props() -> (Value, &'static [&'static str]) {
    (
        json!({ "change_id": { "type": "integer", "description": "The change_id returned by caelbit_table_set_value or caelbit_write_memory." } }),
        &["change_id"],
    )
}

fn undo_change(st: &St, a: &Value) -> Result<Done, String> {
    let id = u64_arg(a, "change_id")?;
    let warning = st.undo_change(id)?;
    changed(
        json!({ "undone": true, "warning": warning }),
        format!("Undid change {id}"),
    )
}

// ------------------------------------------------------------ pointer scan

fn pointer_scan_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "address": { "type": "string", "description": format!("Where the value is right now. {ADDRESS_HELP}") },
            "value_type": { "type": "string", "description": "The value's type, used to show what each chain leads to (default u32)." },
            "max_steps": { "type": "integer", "description": "Longest chain, 1 to 7 pointer steps (default 4). Try 5 or 6 if nothing is found." },
            "max_offset": { "type": "integer", "description": "Largest offset added at each step, as a plain number of bytes (default 4096)." },
            "only_modules": { "type": "array", "items": { "type": "string" }, "description": "Only start chains in these program files, such as [\"Game.exe\"]. Faster." },
            "wait_seconds": wait_prop("the pointer scan")
        }),
        &["address"],
    )
}

fn pointer_scan(st: &St, a: &Value) -> Result<Done, String> {
    let target = address_arg(st, a, "address")?;
    let vt = match opt_str(a, "value_type") {
        Some(t) => parse_type(t)?,
        None => ValueType::U32,
    };
    let mut options = PointerScanOptions::default();
    if let Some(n) = opt_u64(a, "max_steps")? {
        options.max_depth = n.clamp(1, 7) as usize;
    }
    if let Some(n) = opt_u64(a, "max_offset")? {
        options.max_offset = n;
    }
    if let Some(list) = a.get("only_modules").and_then(Value::as_array) {
        options.modules = list
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
    }
    let wait = wait_arg(a)?.unwrap_or(Duration::from_secs(DEFAULT_WAIT));
    st.pointer_scan_start(target, options, vt)?;
    let out = match finish_scan(st, wait, "pointer scan")? {
        None => json!({ "still_running": true, "note": STILL_RUNNING }),
        Some(ms) => {
            let found = st.status().pointer_count;
            let mut out = json!({ "found": found, "took_ms": ms });
            out["note"] = json!(if found == 0 {
                "No chains found. Try max_steps 5 or 6, or a max_offset of 8192 to 16384."
            } else {
                "The results are not saved to a file yet: the user can click \"Save results…\" on the Pointer scan tab. After the game restarts, find the value again and call caelbit_pointer_filter with its new address."
            });
            out
        }
    };
    changed(
        out.clone(),
        format!(
            "Pointer scan for {}: {}",
            hex(target),
            summary(&out).replace("result", "chain")
        ),
    )
}

fn chain(base: &str, offsets: &[String]) -> String {
    offsets
        .iter()
        .fold(base.to_string(), |acc, o| format!("[{acc}]+{o}"))
}

fn pointer_results(st: &St, a: &Value) -> Result<Done, String> {
    let (offset, limit) = page(a)?;
    let r = st.pointer_results(offset as usize, limit);
    let rows: Vec<Value> = r
        .rows
        .iter()
        .map(|x| json!({ "index": x.index, "chain": chain(&x.base, &x.offsets), "steps": x.offsets.len(), "leads_to": x.points_to.map(hex), "value": x.value }))
        .collect();
    read(
        json!({ "total": r.total, "value_type": r.value_type.key(), "target": r.target.map(hex), "offset": offset, "rows": rows }),
    )
}

fn pointer_filter_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "mode": { "type": "string", "enum": ["address", "value"], "description": "address: keep chains that now lead to this address (use after the game restarted and the value was found again). value: keep chains that now lead to this value." },
            "text": { "type": "string", "description": "The new address in hex, or the current value." }
        }),
        &["mode", "text"],
    )
}

fn pointer_filter(st: &St, a: &Value) -> Result<Done, String> {
    let mode = str_arg(a, "mode")?;
    if mode != "address" && mode != "value" {
        return Err("\"mode\" has to be \"address\" or \"value\".".into());
    }
    let text = text_arg(a, "text").ok_or("Missing \"text\".")?;
    let remaining = st.pointer_filter(mode, &text)?;
    changed(
        json!({ "remaining": remaining }),
        format!("Filtered pointer chains by {mode} {text}: {remaining} left"),
    )
}

fn pointer_add_props() -> (Value, &'static [&'static str]) {
    (
        json!({
            "index": { "type": "integer", "description": "The chain's index from caelbit_pointer_results." },
            "name": { "type": "string", "description": "What to call the entry." }
        }),
        &["index"],
    )
}

fn pointer_add(st: &St, a: &Value) -> Result<Done, String> {
    let index = u64_arg(a, "index")? as usize;
    let name = opt_str(a, "name").unwrap_or("Pointer entry");
    let id = st.pointer_add(index, name)?;
    changed(
        json!({ "id": id }),
        format!("Added the pointer chain \"{name}\" to the table"),
    )
}

// ------------------------------------------------------------ the list

const TOOLS: &[Tool] = &[
    Tool {
        name: "caelbit_status",
        title: "CaelBit status",
        description: "What CaelBit is doing right now: the chosen program, the current scan, the table, and any running scan. Start here. With wait_seconds it waits for a running scan to finish first.",
        props: status_props,
        read_only: true,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_list_programs",
        title: "List running programs",
        description: "List the programs running on the user's PC (pid and file name), to find the game to attach to.",
        props: list_programs_props,
        read_only: true,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_attach",
        title: "Choose a program",
        description: "Attach CaelBit to a running program by pid or name, so its memory can be scanned and changed. Clears the earlier scan. Single-player games only.",
        props: attach_props,
        read_only: false,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_detach",
        title: "Let go of the program",
        description: "Detach from the current program. Frozen values are released and the scan is cleared; the table stays.",
        props: no_props,
        read_only: false,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_scan_first",
        title: "First scan",
        description: "Start a new scan of the program's memory for a value. Replaces any earlier scan. Waits for the scan (up to wait_seconds) and returns how many addresses matched. Follow with caelbit_scan_next after the value changed in the game.",
        props: scan_first_props,
        read_only: false,
        destructive: false,
        idempotent: false,
    },
    Tool {
        name: "caelbit_scan_next",
        title: "Next scan",
        description: "Narrow the earlier scan results: keep only the addresses that now match. Ask the user to change the value in the game first. Returns how many addresses are left.",
        props: scan_next_props,
        read_only: false,
        destructive: false,
        idempotent: false,
    },
    Tool {
        name: "caelbit_scan_undo",
        title: "Undo the last scan",
        description: "Bring back the results from before the last next scan (one step only).",
        props: no_props,
        read_only: false,
        destructive: false,
        idempotent: false,
    },
    Tool {
        name: "caelbit_scan_reset",
        title: "Clear the scan",
        description: "Throw away the current scan and its results, ready for a new first scan.",
        props: no_props,
        read_only: false,
        destructive: true,
        idempotent: true,
    },
    Tool {
        name: "caelbit_scan_results",
        title: "Scan results",
        description: "The addresses the scan has left. For each: \"value\" is what it holds right now, \"at_last_scan\" is what it held when the last scan ran. Paged with offset and limit.",
        props: page_props,
        read_only: true,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_table_open",
        title: "Open a table",
        description: "Open a table file in CaelBit, in place of the one that is open now. Tell the user first: it is what they see on the screen, and everything that was frozen in the old table is let go. Opening the same file again reads it afresh. The table's extensions (scripts that find the game's values) are turned on the way the user's Settings say; the answer names the ones that still wait for their choice.",
        props: table_open_props,
        read_only: false,
        destructive: true,
        idempotent: false,
    },
    Tool {
        name: "caelbit_extension_list",
        title: "List the table's extensions",
        description: "The extensions (scripts) that come with the table: which are on, the error of one that couldn't start, and what each one that is on shows in the Extensions tab, such as its lines of text. Buttons and switches are only listed: the user works them.",
        props: no_props,
        read_only: true,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_extension_set",
        title: "Turn an extension on or off",
        description: "Turn one of the table's extensions on or off, or read its script again after its file was changed. An extension can change the running game, so ask the user before turning on one they haven't chosen. CaelBit doesn't remember this as the user's own choice.",
        props: extension_set_props,
        read_only: false,
        destructive: true,
        idempotent: false,
    },
    Tool {
        name: "caelbit_log",
        title: "Read the Log",
        description: "The lines of CaelBit's Log tab, oldest first: what was opened and changed, what extensions say, and errors. With \"after\", only what is new since an earlier answer.",
        props: log_props,
        read_only: true,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_table_list",
        title: "List table entries",
        description: "The entries in CaelBit's table: id, name, type, address, current value and whether each is frozen. An entry with a multiplier shows the game's number: value is then the number in_memory divided by it. An entry can have names for its values: value_name is then the name of the current value, when it has one. The names are in names_for_values (the entry's own) or, for an entry with value_list, under that name in value_lists.",
        props: no_props,
        read_only: true,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_table_add",
        title: "Add a table entry",
        description: "Add an address to the table so it can be named, changed and frozen. Returns the new entry's id.",
        props: table_add_props,
        read_only: false,
        destructive: false,
        idempotent: false,
    },
    Tool {
        name: "caelbit_table_set_value",
        title: "Set a value",
        description: "Write a new value into the game for one or more table entries. Changes the game's memory: tell the user first. Can be undone with caelbit_undo_change.",
        props: table_set_value_props,
        read_only: false,
        destructive: true,
        idempotent: true,
    },
    Tool {
        name: "caelbit_table_freeze",
        title: "Freeze or unfreeze",
        description: "Freeze table entries at their current value (CaelBit keeps writing it back so the game can't change it), or unfreeze them.",
        props: table_freeze_props,
        read_only: false,
        destructive: true,
        idempotent: true,
    },
    Tool {
        name: "caelbit_table_update",
        title: "Change a table entry",
        description: "Rename a table entry, or change its group, value type, multiplier, hex display or notes. Does not touch the game's memory.",
        props: table_update_props,
        read_only: false,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_table_delete",
        title: "Remove table entries",
        description: "Remove entries from the table. The game's memory is left as it is.",
        props: table_delete_props,
        read_only: false,
        destructive: true,
        idempotent: true,
    },
    Tool {
        name: "caelbit_read_memory",
        title: "Read memory",
        description: "Read the program's memory at an address: raw bytes as hex, or a run of numbers of one type. Useful for looking at the values next to one you found. Always what is in memory: an entry's multiplier doesn't count here.",
        props: read_memory_props,
        read_only: true,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_write_memory",
        title: "Write memory",
        description: "Write a value straight to an address, without adding it to the table. Changes the game's memory: tell the user first, and only write to addresses you understand. The number goes into memory as it is: an entry's multiplier doesn't count here. Can be undone with caelbit_undo_change.",
        props: write_memory_props,
        read_only: false,
        destructive: true,
        idempotent: true,
    },
    Tool {
        name: "caelbit_undo_change",
        title: "Undo a change",
        description: "Put back what was in memory before a change made by caelbit_table_set_value or caelbit_write_memory.",
        props: undo_change_props,
        read_only: false,
        destructive: true,
        idempotent: false,
    },
    Tool {
        name: "caelbit_pointer_scan",
        title: "Pointer scan",
        description: "Find pointer chains that lead to an address, so a table entry keeps working after the game restarts. Replaces earlier pointer results. Can take minutes: it waits up to wait_seconds, then answers \"still running\" and caelbit_status can wait for the rest.",
        props: pointer_scan_props,
        read_only: false,
        destructive: false,
        idempotent: false,
    },
    Tool {
        name: "caelbit_pointer_results",
        title: "Pointer scan results",
        description: "The pointer chains found, each written as one address such as [[Game.exe+5A1F20]+40]+18, with where it leads now. Paged with offset and limit. Shorter chains with small offsets are the most reliable.",
        props: page_props,
        read_only: true,
        destructive: false,
        idempotent: true,
    },
    Tool {
        name: "caelbit_pointer_filter",
        title: "Filter pointer chains",
        description: "Keep only the pointer chains that still lead to the value. Use after the game was restarted (or a save was loaded) and the value was found again at its new address.",
        props: pointer_filter_props,
        read_only: false,
        destructive: true,
        idempotent: true,
    },
    Tool {
        name: "caelbit_pointer_add_to_table",
        title: "Add a pointer chain to the table",
        description: "Add one pointer chain from the results to the table as an entry that survives restarts. Returns the new entry's id.",
        props: pointer_add_props,
        read_only: false,
        destructive: false,
        idempotent: false,
    },
];

/// The code behind each tool, in the order of the list. It is kept apart from the list on purpose:
/// caelbit-claude, the small helper program, needs only the list, and whatever the list names is
/// built into it. While each tool named its code there, the helper carried all of CaelBit's own
/// code, the script engine included, and was nearly nine times as large.
const RUNS: &[(&str, Run)] = &[
    ("caelbit_status", status),
    ("caelbit_list_programs", list_programs),
    ("caelbit_attach", attach),
    ("caelbit_detach", detach),
    ("caelbit_scan_first", scan_first),
    ("caelbit_scan_next", scan_next),
    ("caelbit_scan_undo", scan_undo),
    ("caelbit_scan_reset", scan_reset),
    ("caelbit_scan_results", scan_results),
    ("caelbit_table_open", table_open),
    ("caelbit_extension_list", extension_list),
    ("caelbit_extension_set", extension_set),
    ("caelbit_log", log_lines),
    ("caelbit_table_list", table_list),
    ("caelbit_table_add", table_add),
    ("caelbit_table_set_value", table_set_value),
    ("caelbit_table_freeze", table_freeze),
    ("caelbit_table_update", table_update),
    ("caelbit_table_delete", table_delete),
    ("caelbit_read_memory", read_memory),
    ("caelbit_write_memory", write_memory),
    ("caelbit_undo_change", undo_change),
    ("caelbit_pointer_scan", pointer_scan),
    ("caelbit_pointer_results", pointer_results),
    ("caelbit_pointer_filter", pointer_filter),
    ("caelbit_pointer_add_to_table", pointer_add),
];

/// The tool list as MCP describes tools.
pub(crate) fn list() -> Vec<Value> {
    TOOLS
        .iter()
        .map(|t| {
            let (properties, required) = (t.props)();
            json!({
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "inputSchema": { "type": "object", "properties": properties, "required": required, "additionalProperties": false },
                "annotations": { "title": t.title, "readOnlyHint": t.read_only, "destructiveHint": t.destructive, "idempotentHint": t.idempotent, "openWorldHint": false },
            })
        })
        .collect()
}

/// Is there a tool with this name?
pub(crate) fn exists(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

/// Run a tool by name. `None`: there is no such tool.
pub(crate) fn call(st: &St, name: &str, args: &Value) -> Option<Result<Value, String>> {
    let tool = TOOLS.iter().find(|t| t.name == name)?;
    let (_, run) = RUNS.iter().find(|(n, _)| *n == name)?;
    Some(match run(st, args) {
        Ok(done) => {
            if let Some(line) = done.log {
                st.host.log("Claude", "info", &line);
            }
            if !tool.read_only {
                st.bump_external();
            }
            Ok(done.value)
        }
        Err(message) => Err(message),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_in_the_list_has_its_code_and_the_other_way_round() {
        let listed: Vec<&str> = TOOLS.iter().map(|t| t.name).collect();
        let run: Vec<&str> = RUNS.iter().map(|(name, _)| *name).collect();
        assert_eq!(listed, run);
    }
}
