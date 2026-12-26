//! The commands the window can call. Each one forwards to `caelbit_app` (where the real work and
//! its tests live); only the file pickers are handled here.

use crate::metrics::MemoryMetrics;
use crate::themes::ThemesOut;
use crate::updater::UpdateCheckResult;
use crate::{DropKind, DropStore};
use caelbit_app::api::{
    self, AttachSuggestion, ExtOut, ImportOut, MemOut, PlaceOut, PreviewOut, PtrOut, ReadmeOut,
    ResultsOut, SaveKind, SettingsOut, StatusOut, TableOut, TableSuggestion, TurnedOn, ValueOut,
};
use caelbit_app::state::{
    AppearanceSyncOut, AttachInfo, EntryPatch, ExtOnOpen, ThemeMode, WriteOut,
};
use caelbit_app::AppState;
use caelbit_core::pointer::PointerScanOptions;
use caelbit_core::process::ProcessInfo;
use caelbit_core::scan::{ScanKind, ScanOptions};
use caelbit_core::script::{LogLine, PickerRows};
use caelbit_core::table::{Entry, ValueNames};
use caelbit_core::value::ValueType;
use caelbit_mcp::{ConnectionInfo, Manager as ClaudeConnection};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

type St<'a> = State<'a, Arc<AppState>>;
type R<T> = Result<T, String>;

fn pick_file(app: &AppHandle, title: &str, filter: &str, exts: &[&str]) -> R<Option<PathBuf>> {
    match app
        .dialog()
        .file()
        .set_title(title)
        .add_filter(filter, exts)
        .blocking_pick_file()
    {
        None => Ok(None),
        Some(fp) => fp.into_path().map(Some).map_err(|e| e.to_string()),
    }
}

// ---------------------------------------------------------------- program

#[tauri::command(rename_all = "snake_case")]
pub async fn list_processes() -> R<Vec<ProcessInfo>> {
    Ok(api::list_processes())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn attach(state: St<'_>, pid: u32) -> R<AttachInfo> {
    state.attach(pid)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn detach(state: St<'_>) -> R<()> {
    state.detach(Some("Detached"));
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn status(state: St<'_>, busy: Option<bool>) -> R<StatusOut> {
    if let Some(busy) = busy {
        state.set_window_busy(busy);
    }
    Ok(state.status())
}

// ---------------------------------------------------------------- scanning

#[tauri::command(rename_all = "snake_case")]
pub async fn scan_start(state: St<'_>, first: bool, options: ScanOptions, kind: ScanKind) -> R<()> {
    state.inner().scan_start(first, options, kind)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn scan_undo(state: St<'_>) -> R<String> {
    state.scan_undo()
}

#[tauri::command(rename_all = "snake_case")]
pub async fn scan_reset(state: St<'_>) -> R<()> {
    state.scan_reset()
}

#[tauri::command(rename_all = "snake_case")]
pub async fn job_cancel(state: St<'_>) -> R<()> {
    state.job_cancel();
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn scan_results(state: St<'_>, start: u64, count: usize) -> R<ResultsOut> {
    Ok(state.scan_results(start, count))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn write_address(state: St<'_>, addr: u64, value_type: ValueType, text: String) -> R<()> {
    state.write_address(addr, value_type, &text)
}

// ---------------------------------------------------------------- table

#[tauri::command(rename_all = "snake_case")]
pub async fn table_get(state: St<'_>) -> R<TableOut> {
    Ok(state.table_get())
}

/// Give the table a list of names for values that entries can share (or, with nothing in
/// `values`, take the list of that name away).
#[tauri::command(rename_all = "snake_case")]
pub async fn table_set_list(state: St<'_>, name: String, values: ValueNames) -> R<()> {
    state.table_set_list(&name, values)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn table_values(state: St<'_>) -> R<Vec<ValueOut>> {
    Ok(state.table_values())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entry_add(state: St<'_>, entry: Entry) -> R<u64> {
    Ok(state.entry_add(entry))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entry_add_address(
    state: St<'_>,
    addr: u64,
    value_type: ValueType,
    name: Option<String>,
    length: Option<u32>,
) -> R<u64> {
    Ok(state.entry_add_address(addr, value_type, name.as_deref(), length))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entry_update(state: St<'_>, id: u64, entry: Entry) -> R<()> {
    state.entry_update(id, entry)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entry_delete(state: St<'_>, ids: Vec<u64>) -> R<()> {
    state.entry_delete(&ids);
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entry_move(state: St<'_>, id: u64, delta: i64) -> R<()> {
    state.entry_move(id, delta)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entry_set_value(state: St<'_>, id: u64, text: String) -> R<()> {
    state.set_value(id, &text)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entry_freeze(state: St<'_>, id: u64, on: bool) -> R<()> {
    state.set_freeze(id, on)
}

/// Change several entries (and their linked copies) at once. Returns a warning if some places
/// failed, and the change id for undo.
#[tauri::command(rename_all = "snake_case")]
pub async fn entries_set_value(state: St<'_>, ids: Vec<u64>, text: String) -> R<WriteOut> {
    state.entries_set_value(&ids, &text)
}

/// A row picked from an entry's list of names for its values: write that row's number.
#[tauri::command(rename_all = "snake_case")]
pub async fn entries_set_number(state: St<'_>, ids: Vec<u64>, number: String) -> R<WriteOut> {
    state.entries_set_number(&ids, &number)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn undo_change(state: St<'_>, change: u64) -> R<Option<String>> {
    state.undo_change(change)
}

/// Put back what an entry held before its last change.
#[tauri::command(rename_all = "snake_case")]
pub async fn entry_restore(state: St<'_>, id: u64) -> R<Option<String>> {
    state.restore_entry(id)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entries_freeze(state: St<'_>, ids: Vec<u64>, on: bool) -> R<Option<String>> {
    state.entries_freeze(&ids, on)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entries_link(state: St<'_>, ids: Vec<u64>) -> R<u64> {
    state.link_copies(&ids)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entry_unlink(state: St<'_>, id: u64) -> R<Vec<u64>> {
    state.unlink_copies(id)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entry_add_linked(
    state: St<'_>,
    addrs: Vec<u64>,
    value_type: ValueType,
    name: Option<String>,
) -> R<u64> {
    state.entry_add_linked(&addrs, value_type, name.as_deref())
}

/// Change group, value type, length or hex display for several entries (right-click menu).
#[tauri::command(rename_all = "snake_case")]
pub async fn entries_patch(state: St<'_>, ids: Vec<u64>, patch: EntryPatch) -> R<()> {
    state.entries_patch(&ids, &patch)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entries_duplicate(state: St<'_>, ids: Vec<u64>) -> R<Vec<u64>> {
    state.entries_duplicate(&ids)
}

/// `action`: "remove", "split" or "make_main".
#[tauri::command(rename_all = "snake_case")]
pub async fn entry_copy_action(state: St<'_>, id: u64, k: usize, action: String) -> R<Option<u64>> {
    state.entry_copy_action(id, k, &action)
}

/// Write straight to addresses (scan results, memory viewer).
#[tauri::command(rename_all = "snake_case")]
pub async fn write_addresses(
    state: St<'_>,
    addrs: Vec<u64>,
    value_type: ValueType,
    text: String,
) -> R<WriteOut> {
    state.write_addresses(&addrs, value_type, &text)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn read_memory(state: St<'_>, addr: u64, len: usize) -> R<MemOut> {
    state.read_memory(addr, len)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn resolve_address(state: St<'_>, expr: String) -> R<u64> {
    state.resolve_address(&expr)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn describe_address(state: St<'_>, addr: u64) -> R<PlaceOut> {
    Ok(state.describe(addr))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn entry_preview(state: St<'_>, entry: Entry) -> R<PreviewOut> {
    Ok(state.entry_preview(&entry))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn table_new(state: St<'_>) -> R<TableOut> {
    Ok(state.table_new())
}

/// Open a table: a table file (`.toml`), or a one-file table (a `.zip` with the table, its
/// extensions and its readmes), which is read where it is.
#[tauri::command(rename_all = "snake_case")]
pub async fn table_open(app: AppHandle, state: St<'_>) -> R<Option<TableOut>> {
    let Some(path) = pick_file(
        &app,
        "Open a CaelBit table",
        "CaelBit tables",
        &["toml", "zip"],
    )?
    else {
        return Ok(None);
    };
    state.table_open_path(&path).map(Some)
}

/// Save the table. With `save_as` (or for a table that has no file yet) the user is asked where.
/// `kind` is the kind of file the window asked for: the dialog offers it first and suggests a
/// name that fits it; the other kind is in the dialog's list of file types. What the file is
/// saved as goes by the ending of the name that comes back.
#[tauri::command(rename_all = "snake_case")]
pub async fn table_save(
    app: AppHandle,
    state: St<'_>,
    save_as: bool,
    kind: Option<SaveKind>,
) -> R<Option<String>> {
    let (existing, _) = state.table_file();
    let path = match existing {
        Some(p) if !save_as => p,
        _ => {
            let kind = kind.unwrap_or_else(|| state.table_save_form());
            let suggested = state.table_save_name(kind);
            // (Windows adds the ending to each name itself: "CaelBit table (*.toml)")
            let table = ("CaelBit table", ["toml"]);
            let one_file = ("Table with its extensions, in one file", ["zip"]);
            let (first, second) = if kind == SaveKind::OneFile {
                (one_file, table)
            } else {
                (table, one_file)
            };
            let dialog = app
                .dialog()
                .file()
                .set_title("Save the table")
                .set_file_name(&suggested)
                .add_filter(first.0, &first.1)
                .add_filter(second.0, &second.1);
            let Some(fp) = dialog.blocking_save_file() else {
                return Ok(None);
            };
            let mut p = fp.into_path().map_err(|e| e.to_string())?;
            if p.extension().is_none() {
                p.set_extension(if kind == SaveKind::OneFile {
                    "zip"
                } else {
                    "toml"
                });
            }
            p
        }
    };
    state.table_save_path(&path).map(Some)
}

/// After opening a table: the program it's for, and whether that program is running.
#[tauri::command(rename_all = "snake_case")]
pub async fn attach_suggestion(state: St<'_>) -> R<Option<AttachSuggestion>> {
    Ok(state.attach_suggestion())
}

/// After attaching: the latest table used with this program, if there is one to offer.
#[tauri::command(rename_all = "snake_case")]
pub async fn table_suggestion(state: St<'_>) -> R<Option<TableSuggestion>> {
    Ok(state.table_suggestion())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn table_open_latest(state: St<'_>) -> R<TableOut> {
    state.table_open_latest()
}

#[tauri::command(rename_all = "snake_case")]
pub async fn settings_get(state: St<'_>) -> R<SettingsOut> {
    Ok(state.settings_get())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn settings_set(
    state: St<'_>,
    ask_attach_on_open: bool,
    ask_open_on_attach: bool,
    forget_tables: bool,
) -> R<()> {
    state.settings_set(ask_attach_on_open, ask_open_on_attach, forget_tables);
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn settings_set_speeds(state: St<'_>, freeze_ms: u32, refresh_ms: u32) -> R<()> {
    state.settings_set_speeds(freeze_ms, refresh_ms);
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn settings_set_performance(
    state: St<'_>,
    gpu_acceleration: bool,
    show_ram_metrics: bool,
) -> R<()> {
    state.settings_set_performance(gpu_acceleration, show_ram_metrics);
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn themes_list() -> R<ThemesOut> {
    tauri::async_runtime::spawn_blocking(crate::themes::list_themes)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn app_memory_usage() -> R<MemoryMetrics> {
    tauri::async_runtime::spawn_blocking(crate::metrics::sample_memory_metrics)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn check_for_updates() -> R<UpdateCheckResult> {
    tauri::async_runtime::spawn_blocking(crate::updater::check_for_updates)
        .await
        .map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
pub struct DropAcceptOut {
    pub kind: DropKind,
    pub table: Option<TableOut>,
    pub import: Option<ImportOut>,
    pub pointers: Option<PtrOut>,
}

#[tauri::command(rename_all = "snake_case")]
pub async fn drop_accept(
    state: St<'_>,
    drops: State<'_, Arc<DropStore>>,
    token: u64,
) -> R<DropAcceptOut> {
    let pending = drops
        .take_matching(token)
        .ok_or_else(|| "That dropped file is no longer available.".to_string())?;
    match pending.kind {
        DropKind::Table => {
            let table = state.table_open_path(&pending.path)?;
            Ok(DropAcceptOut {
                kind: DropKind::Table,
                table: Some(table),
                import: None,
                pointers: None,
            })
        }
        DropKind::Ct => {
            let import = state.ct_import_path(&pending.path)?;
            Ok(DropAcceptOut {
                kind: DropKind::Ct,
                table: None,
                import: Some(import),
                pointers: None,
            })
        }
        DropKind::Pointers => {
            let pointers = state.pointer_open_path(&pending.path)?;
            Ok(DropAcceptOut {
                kind: DropKind::Pointers,
                table: None,
                import: None,
                pointers: Some(pointers),
            })
        }
    }
}

#[tauri::command(rename_all = "snake_case")]
pub async fn drop_discard(drops: State<'_, Arc<DropStore>>, token: u64) -> R<()> {
    drops.discard_matching(token);
    Ok(())
}

/// Which columns the table of entries shows (by name), the order of all of them, and the widths in
/// pixels of the ones the user dragged. Kept in the settings file, so they are there the next time CaelBit starts.
#[tauri::command(rename_all = "snake_case")]
pub async fn settings_set_columns(
    state: St<'_>,
    shown: Vec<String>,
    order: Vec<String>,
    widths: BTreeMap<String, f64>,
) -> R<()> {
    state.settings_set_columns(shown, order, widths);
    Ok(())
}

pub(crate) fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{061C}'
    )
}

pub(crate) fn sanitize_window_title(raw: &str) -> String {
    const MAX_CHARS: usize = 256;
    let mut out = String::with_capacity(raw.len().min(MAX_CHARS * 4));
    let mut last_space = false;
    let mut count = 0usize;
    for ch in raw.chars() {
        if is_bidi_control(ch) {
            continue;
        }
        let ch = if ch == '\n' || ch == '\r' || ch == '\t' {
            ' '
        } else if ch.is_control() {
            continue;
        } else {
            ch
        };
        if ch == ' ' {
            if last_space || out.is_empty() {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        if count >= MAX_CHARS {
            break;
        }
        out.push(ch);
        count += 1;
    }
    let trimmed = out.trim_end();
    if trimmed.is_empty() {
        "CaelBit".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Keep the window on top of the others, or let go of that. Kept in the settings file: a window
/// that was on top is again the next time CaelBit starts (`main.rs`).
#[tauri::command(rename_all = "snake_case")]
pub async fn window_on_top(window: tauri::WebviewWindow, state: St<'_>, on: bool) -> R<()> {
    window.set_always_on_top(on).map_err(|e| e.to_string())?;
    state.settings_set_on_top(on);
    Ok(())
}

/// Update the native OS window title (stripping control and Unicode BiDi characters).
#[tauri::command(rename_all = "snake_case")]
pub async fn window_set_title(window: tauri::WebviewWindow, title: String) -> R<()> {
    let safe = sanitize_window_title(&title);
    window.set_title(&safe).map_err(|e| e.to_string())
}

/// Toggle fullscreen mode and return the new fullscreen state.
#[tauri::command(rename_all = "snake_case")]
pub async fn window_toggle_fullscreen(window: tauri::WebviewWindow) -> R<bool> {
    let cur = window.is_fullscreen().map_err(|e| e.to_string())?;
    let next = !cur;
    window.set_fullscreen(next).map_err(|e| e.to_string())?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::sanitize_window_title;

    #[test]
    fn sanitize_window_title_strips_bidi_and_control_chars() {
        let hostile = "● CaelBit \u{202E}txt.exe\u{2066}\n\t—\x07\u{200F} Table\u{061C}";
        assert_eq!(sanitize_window_title(hostile), "● CaelBit txt.exe — Table");
    }

    #[test]
    fn sanitize_window_title_handles_empty_and_multibyte_truncation() {
        assert_eq!(sanitize_window_title("   \u{202E}\n\t  "), "CaelBit");
        let long = "é".repeat(300);
        let safe = sanitize_window_title(&long);
        assert_eq!(safe.chars().count(), 256);
        assert!(safe.chars().all(|c| c == 'é'));
    }
}

#[tauri::command(rename_all = "snake_case")]
pub async fn settings_set_appearance(
    window: tauri::WebviewWindow,
    state: St<'_>,
    theme_mode: ThemeMode,
    color_theme: String,
    boost_contrast: bool,
    backdrop_blur: bool,
) -> R<AppearanceSyncOut> {
    let settings =
        state.settings_set_appearance(theme_mode, &color_theme, boost_contrast, backdrop_blur);
    let system_dark = crate::platform::is_system_dark_mode();
    let sync = crate::platform::apply_native_appearance(&window, &settings, system_dark, true);
    crate::platform::record_synced_appearance(&sync);
    Ok(sync)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn window_sync_theme(
    window: tauri::WebviewWindow,
    state: St<'_>,
) -> R<AppearanceSyncOut> {
    let settings = state.settings_get();
    let system_dark = crate::platform::is_system_dark_mode();
    Ok(crate::platform::sync_if_needed(
        &window,
        &settings,
        system_dark,
    ))
}

/// What to do with a table's extensions when the table is opened: "ask", "on" or "off".
#[tauri::command(rename_all = "snake_case")]
pub async fn settings_set_extensions_on_open(state: St<'_>, choice: ExtOnOpen) -> R<()> {
    state.settings_set_extensions_on_open(choice);
    Ok(())
}

// ---------------------------------------------------------------- the connection for Claude

type Claude<'a> = State<'a, Arc<ClaudeConnection>>;

#[tauri::command(rename_all = "snake_case")]
pub async fn claude_get(state: St<'_>, claude: Claude<'_>) -> R<ConnectionInfo> {
    Ok(claude.info(&state))
}

/// Switch the connection on or off, and optionally move it to another port.
#[tauri::command(rename_all = "snake_case")]
pub async fn claude_set(
    state: St<'_>,
    claude: Claude<'_>,
    enabled: bool,
    port: Option<u16>,
) -> R<ConnectionInfo> {
    if port.map(|p| p < 1024).unwrap_or(false) {
        return Err("A port is a whole number between 1024 and 65535.".into());
    }
    Ok(claude.set_enabled(&state, enabled, port))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn claude_new_key(state: St<'_>, claude: Claude<'_>) -> R<ConnectionInfo> {
    Ok(claude.new_key(&state))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn table_set_info(
    state: St<'_>,
    name: String,
    process: Option<String>,
    notes: Option<String>,
    version: Option<u32>,
) -> R<()> {
    state.table_set_info(name, process, notes, version);
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn ct_import(app: AppHandle, state: St<'_>) -> R<Option<ImportOut>> {
    let Some(path) = pick_file(
        &app,
        "Import a Cheat Engine table",
        "Cheat Engine table",
        &["ct", "CT"],
    )?
    else {
        return Ok(None);
    };
    state.ct_import_path(&path).map(Some)
}

// ---------------------------------------------------------------- pointer scanner

#[tauri::command(rename_all = "snake_case")]
pub async fn pointer_scan_start(
    state: St<'_>,
    target: u64,
    options: PointerScanOptions,
    value_type: ValueType,
) -> R<()> {
    state
        .inner()
        .pointer_scan_start(target, options, value_type)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pointer_results(state: St<'_>, start: usize, count: usize) -> R<PtrOut> {
    Ok(state.pointer_results(start, count))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pointer_filter(state: St<'_>, mode: String, text: String) -> R<usize> {
    state.pointer_filter(&mode, &text)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pointer_add(state: St<'_>, index: usize, name: String) -> R<u64> {
    state.pointer_add(index, &name)
}

/// Save the pointer results to a file (asks where).
#[tauri::command(rename_all = "snake_case")]
pub async fn pointer_save(app: AppHandle, state: St<'_>) -> R<Option<String>> {
    let suggested = state.pointer_file_name();
    let Some(fp) = app
        .dialog()
        .file()
        .set_title("Save the pointer scan results")
        .set_file_name(&suggested)
        .add_filter("CaelBit pointer results", &["caelbit-ptr"])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let mut path = fp.into_path().map_err(|e| e.to_string())?;
    if path.extension().is_none() {
        path.set_extension("caelbit-ptr");
    }
    state.pointer_save_path(&path).map(Some)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pointer_open(app: AppHandle, state: St<'_>) -> R<Option<PtrOut>> {
    let Some(path) = pick_file(
        &app,
        "Open saved pointer scan results",
        "CaelBit pointer results",
        &["caelbit-ptr"],
    )?
    else {
        return Ok(None);
    };
    state.pointer_open_path(&path).map(Some)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pointer_clear(state: St<'_>) -> R<()> {
    state.pointer_clear();
    Ok(())
}

// ---------------------------------------------------------------- readmes

/// The readme of the table (no `index`) or of one of its extensions (its place among them), read
/// into the pieces the window draws, or with a sentence that says why it can't be shown.
#[tauri::command(rename_all = "snake_case")]
pub async fn readme(state: St<'_>, index: Option<usize>) -> R<ReadmeOut> {
    state.readme(index)
}

// ---------------------------------------------------------------- extensions

#[tauri::command(rename_all = "snake_case")]
pub async fn ext_state(state: St<'_>) -> R<Vec<ExtOut>> {
    Ok(state.ext_state())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn ext_add(app: AppHandle, state: St<'_>) -> R<bool> {
    let Some(path) = pick_file(&app, "Add an extension script", "Rhai script", &["rhai"])? else {
        return Ok(false);
    };
    state.ext_add_path(&path).map(|_| true)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn ext_remove(state: St<'_>, index: usize) -> R<()> {
    state.ext_remove(index)
}

/// The switch on an extension's card. CaelBit remembers it for the table.
#[tauri::command(rename_all = "snake_case")]
pub async fn ext_enable(state: St<'_>, index: usize, on: bool) -> R<()> {
    state.ext_enable(index, on)
}

/// Reload on an extension's card: read its script again and start it afresh. Not a choice, so
/// nothing that is remembered changes.
#[tauri::command(rename_all = "snake_case")]
pub async fn ext_reload(state: St<'_>, index: usize) -> R<()> {
    state.ext_reload(index)
}

/// The answer to the question asked when a table is opened that comes with extensions nothing
/// was chosen for yet. `on`: the places of the ticked ones for "Turn on", nothing for "Not now".
/// `always`: don't ask from now on.
#[tauri::command(rename_all = "snake_case")]
pub async fn ext_answer(state: St<'_>, on: Option<Vec<usize>>, always: bool) -> R<TurnedOn> {
    Ok(state.ext_answer(on, always))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn ext_invoke(
    state: St<'_>,
    index: usize,
    control: usize,
    value: Option<String>,
) -> R<()> {
    state.ext_invoke(index, control, value)
}

/// A picker's list is being opened: the rows to show, asked from the script at this moment.
#[tauri::command(rename_all = "snake_case")]
pub async fn ext_picker_rows(state: St<'_>, index: usize, control: usize) -> R<PickerRows> {
    state.ext_picker_rows(index, control)
}

/// A row of a picker's list was picked: `list` is the number that came with the rows, `row` the
/// row's position in them.
#[tauri::command(rename_all = "snake_case")]
pub async fn ext_picker_pick(
    state: St<'_>,
    index: usize,
    control: usize,
    list: u64,
    row: usize,
) -> R<()> {
    state.ext_picker_pick(index, control, list, row)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn log_since(state: St<'_>, seq: u64) -> R<Vec<LogLine>> {
    Ok(state.log_since(seq))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn app_quit(app: AppHandle) -> R<()> {
    app.exit(0);
    Ok(())
}
