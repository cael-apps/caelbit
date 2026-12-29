#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! CaelBit – a memory editor for single-player games. This file sets up the window; the work is
//! done in the `caelbit-app` and `caelbit-core` libraries.

mod commands;
mod i18n;
mod metrics;
mod themes;
mod updater;

use caelbit_app::state::WindowGeometry;
use caelbit_app::{background, AppState};
use caelbit_mcp::Manager as ClaudeConnection;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tauri::{DragDropEvent, Emitter, Manager};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DropKind {
    Table,
    Ct,
    Pointers,
}

pub struct PendingDrop {
    pub token: u64,
    pub path: PathBuf,
    pub kind: DropKind,
}

pub struct DropStore {
    seq: AtomicU64,
    pending: Mutex<Option<PendingDrop>>,
}

impl DropStore {
    pub fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            pending: Mutex::new(None),
        }
    }

    pub fn store(&self, path: PathBuf, kind: DropKind) -> u64 {
        let token = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        *self.pending.lock().unwrap() = Some(PendingDrop { token, path, kind });
        token
    }

    pub fn take_matching(&self, token: u64) -> Option<PendingDrop> {
        let mut guard = self.pending.lock().unwrap();
        if guard.as_ref().is_some_and(|p| p.token == token) {
            guard.take()
        } else {
            None
        }
    }

    pub fn discard_matching(&self, token: u64) {
        let _ = self.take_matching(token);
    }
}

impl Default for DropStore {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn classify_drop_path(path: &Path) -> Option<DropKind> {
    if path.is_dir() {
        return None;
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "toml" | "zip" => Some(DropKind::Table),
        "ct" => Some(DropKind::Ct),
        "caelbit-ptr" => Some(DropKind::Pointers),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
}

/// Clamps persisted window geometry onto the monitor with the largest overlap (falling back to
/// `monitors[0]` when a previously-used external monitor is disconnected).
pub(crate) fn clamp_window_geometry(
    saved: WindowGeometry,
    monitors: &[MonitorRect],
    min_logical_w: u32,
    min_logical_h: u32,
) -> Option<WindowGeometry> {
    if monitors.is_empty() || saved.width == 0 || saved.height == 0 {
        return None;
    }
    if saved.x <= -30000 || saved.y <= -30000 {
        return None;
    }
    let saved_l = saved.x as i64;
    let saved_t = saved.y as i64;
    let saved_r = saved_l.saturating_add(saved.width as i64);
    let saved_b = saved_t.saturating_add(saved.height as i64);

    let mut best_mon = &monitors[0];
    let mut best_area: i64 = 0;
    for mon in monitors {
        if mon.width == 0 || mon.height == 0 {
            continue;
        }
        let ml = mon.x as i64;
        let mt = mon.y as i64;
        let mr = ml.saturating_add(mon.width as i64);
        let mb = mt.saturating_add(mon.height as i64);
        let ox = (saved_r.min(mr) - saved_l.max(ml)).max(0);
        let oy = (saved_b.min(mb) - saved_t.max(mt)).max(0);
        let area = ox.saturating_mul(oy);
        if area > best_area {
            best_area = area;
            best_mon = mon;
        }
    }
    if best_mon.width == 0 || best_mon.height == 0 {
        return None;
    }

    let scale = if best_mon.scale_factor.is_finite() && best_mon.scale_factor > 0.0 {
        best_mon.scale_factor
    } else {
        1.0
    };
    let min_w = ((min_logical_w as f64) * scale)
        .round()
        .max(320.0)
        .min(best_mon.width as f64) as u32;
    let min_h = ((min_logical_h as f64) * scale)
        .round()
        .max(240.0)
        .min(best_mon.height as f64) as u32;

    let width = saved.width.clamp(min_w, best_mon.width);
    let height = saved.height.clamp(min_h, best_mon.height);
    let max_x = best_mon.x.saturating_add((best_mon.width - width) as i32);
    let max_y = best_mon.y.saturating_add((best_mon.height - height) as i32);
    let x = saved.x.clamp(best_mon.x, max_x);
    let y = saved.y.clamp(best_mon.y, max_y);

    Some(WindowGeometry {
        x,
        y,
        width,
        height,
        maximized: saved.maximized,
    })
}

/// Debounced (~300 ms) background persistence for window geometry changes so move/resize
/// streams never stall the UI thread or thrash disk writes.
struct GeometrySaver {
    inner: Arc<(Mutex<GeomSaveState>, Condvar)>,
    state: Arc<AppState>,
}

struct GeomSaveState {
    dirty: bool,
    due_at: Option<Instant>,
    stop: bool,
}

impl GeometrySaver {
    const DEBOUNCE: Duration = Duration::from_millis(300);

    fn spawn(state: Arc<AppState>) -> Self {
        let inner = Arc::new((
            Mutex::new(GeomSaveState {
                dirty: false,
                due_at: None,
                stop: false,
            }),
            Condvar::new(),
        ));
        let worker_inner = Arc::clone(&inner);
        let worker_state = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("caelbit-geom-saver".to_string())
            .spawn(move || {
                let (lock, cv) = &*worker_inner;
                loop {
                    let mut guard = lock.lock().unwrap();
                    while !guard.stop && !guard.dirty {
                        guard = cv.wait(guard).unwrap();
                    }
                    if guard.stop {
                        if guard.dirty {
                            guard.dirty = false;
                            guard.due_at = None;
                            drop(guard);
                            worker_state.save_settings();
                        }
                        break;
                    }
                    if let Some(due) = guard.due_at {
                        let now = Instant::now();
                        if due > now {
                            let (next, _) = cv.wait_timeout(guard, due - now).unwrap();
                            if next.stop {
                                let mut g = next;
                                if g.dirty {
                                    g.dirty = false;
                                    g.due_at = None;
                                    drop(g);
                                    worker_state.save_settings();
                                }
                                break;
                            }
                            continue;
                        }
                    }
                    guard.dirty = false;
                    guard.due_at = None;
                    drop(guard);
                    worker_state.save_settings();
                }
            });
        Self { inner, state }
    }

    fn schedule(&self) {
        let (lock, cv) = &*self.inner;
        let mut guard = lock.lock().unwrap();
        guard.dirty = true;
        guard.due_at = Some(Instant::now() + Self::DEBOUNCE);
        cv.notify_all();
    }

    fn flush(&self) {
        let (lock, cv) = &*self.inner;
        let should_save = {
            let mut guard = lock.lock().unwrap();
            if guard.dirty {
                guard.dirty = false;
                guard.due_at = None;
                cv.notify_all();
                true
            } else {
                false
            }
        };
        if should_save {
            self.state.save_settings();
        }
    }

    fn shutdown_and_flush(&self) {
        let (lock, cv) = &*self.inner;
        let should_save = {
            let mut guard = lock.lock().unwrap();
            guard.stop = true;
            let dirty = guard.dirty;
            guard.dirty = false;
            guard.due_at = None;
            cv.notify_all();
            dirty
        };
        if should_save {
            self.state.save_settings();
        }
    }
}

fn record_window_geometry_event(window: &tauri::Window) {
    if window.label() != "main" {
        return;
    }
    let revealed = window.state::<Arc<AtomicBool>>();
    if !revealed.load(Ordering::Acquire) {
        return;
    }
    if window.is_minimized().unwrap_or(false) || window.is_fullscreen().unwrap_or(false) {
        return;
    }
    let state = window.state::<Arc<AppState>>();
    let maximized = window.is_maximized().unwrap_or(false);
    let next_geom = if maximized {
        state.window_geometry().map(|mut prev| {
            prev.maximized = true;
            prev
        })
    } else {
        let Ok(pos) = window.outer_position() else {
            return;
        };
        let Ok(size) = window.inner_size() else {
            return;
        };
        if size.width < 200 || size.height < 200 || pos.x <= -30000 || pos.y <= -30000 {
            return;
        }
        Some(WindowGeometry {
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
            maximized: false,
        })
    };
    if let Some(geom) = next_geom {
        if state.update_window_geometry_in_memory(geom) {
            window.state::<Arc<GeometrySaver>>().schedule();
        }
    }
}

pub(crate) mod platform {
    use super::font_pref_css_stack;
    use caelbit_app::api::SettingsOut;
    use caelbit_app::state::{sanitize_color_theme, AppearanceSyncOut, ThemeMode};
    use std::sync::Mutex;

    static LAST_SYNCED: Mutex<Option<AppearanceSyncOut>> = Mutex::new(None);

    pub fn should_use_webview_incognito(
        is_windows: bool,
        is_debug: bool,
        automation_env: bool,
    ) -> bool {
        // Upstream wry 0.57 discards tauri-runtime-wry's automation-enabled WebContext when
        // `incognito(true)` is set on WebKitGTK, breaking tauri-driver E2E sessions.
        is_windows || !is_debug || !automation_env
    }

    /// Reads `gpu_acceleration` from `settings.json` strictly before spawning threads on Linux.
    /// Fails closed to `false` (software rendering) on any missing/unreadable/malformed file.
    #[cfg(any(not(target_os = "windows"), test))]
    pub fn peek_gpu_acceleration(settings_path: &std::path::Path) -> bool {
        use std::io::Read;
        const MAX_PEEK_BYTES: u64 = 1024 * 1024;
        let Ok(file) = caelbit_core::util::open_verified_local_file(settings_path) else {
            return false;
        };
        let mut bytes = Vec::new();
        if file
            .take(MAX_PEEK_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() as u64 > MAX_PEEK_BYTES
        {
            return false;
        }
        serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|v| v.get("gpu_acceleration").and_then(|b| b.as_bool()))
            .unwrap_or(false)
    }

    pub fn to_tauri_theme(mode: ThemeMode) -> Option<tauri::Theme> {
        match mode {
            ThemeMode::System => None,
            ThemeMode::Light => Some(tauri::Theme::Light),
            ThemeMode::Dark => Some(tauri::Theme::Dark),
        }
    }

    /// Dynamic `(bg_rgb, caption_bgr, text_bgr)` palette parsed from the active built-in or
    /// user theme CSS (`Win32 COLORREF = 0x00BBGGRR`).
    pub fn appearance_palette(color_theme: &str, dark: bool) -> ((u8, u8, u8), u32, u32) {
        crate::themes::palette_for_theme(color_theme, dark)
    }

    pub fn compute_appearance_sync(settings: &SettingsOut, system_dark: bool) -> AppearanceSyncOut {
        let color_theme = sanitize_color_theme(&settings.color_theme);
        let dark = match settings.theme_mode {
            ThemeMode::System => system_dark,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        };
        AppearanceSyncOut {
            theme_mode: settings.theme_mode,
            color_theme,
            accent_light: cael_core::themes::sanitize_accent_pref(&settings.accent_light),
            accent_dark: cael_core::themes::sanitize_accent_pref(&settings.accent_dark),
            ui_font: cael_core::fonts::sanitize_font_pref(&settings.ui_font),
            mono_font: cael_core::fonts::sanitize_font_pref(&settings.mono_font),
            boost_contrast: settings.boost_contrast,
            backdrop_blur: settings.backdrop_blur,
            resolved_theme: if dark { "dark" } else { "light" }.to_string(),
            system_dark,
        }
    }

    pub fn build_appearance_init_script(
        sync: &AppearanceSyncOut,
        user_theme_css: Option<&str>,
        custom_css: &str,
    ) -> String {
        let resolved = if sync.resolved_theme == "dark" {
            "dark"
        } else {
            "light"
        };
        let color_theme = sanitize_color_theme(&sync.color_theme);
        let blur = if sync.backdrop_blur { "on" } else { "off" };
        let resolved_json = serde_json::to_string(resolved).unwrap_or_else(|_| "\"light\"".into());
        let color_json =
            serde_json::to_string(&color_theme).unwrap_or_else(|_| "\"default\"".into());
        let blur_json = serde_json::to_string(blur).unwrap_or_else(|_| "\"off\"".into());
        let contrast_bool = if sync.boost_contrast { "true" } else { "false" };
        let link_href = if user_theme_css.is_some() {
            "themes/default.css".to_string()
        } else {
            format!("themes/{color_theme}.css")
        };
        let href_json =
            serde_json::to_string(&link_href).unwrap_or_else(|_| "\"themes/default.css\"".into());
        let user_css_json =
            serde_json::to_string(user_theme_css.unwrap_or("")).unwrap_or_else(|_| "\"\"".into());
        let accent_css =
            cael_core::themes::render_accent_override_css(&sync.accent_light, &sync.accent_dark);
        let accent_css_json = serde_json::to_string(&accent_css).unwrap_or_else(|_| "\"\"".into());
        let custom_css_json = serde_json::to_string(custom_css).unwrap_or_else(|_| "\"\"".into());
        let ui_font_stack = font_pref_css_stack(&sync.ui_font, false);
        let mono_font_stack = font_pref_css_stack(&sync.mono_font, true);
        let ui_font_json = serde_json::to_string(&ui_font_stack).unwrap_or_else(|_| "null".into());
        let mono_font_json =
            serde_json::to_string(&mono_font_stack).unwrap_or_else(|_| "null".into());
        format!(
            r#"(() => {{
  const r = document.documentElement;
  if (!r) return;
  r.dataset.theme = {resolved_json};
  r.dataset.colorTheme = {color_json};
  if ({contrast_bool}) r.dataset.contrast = 'high';
  else r.removeAttribute('data-contrast');
  r.dataset.backdropBlur = {blur_json};
  const uiFont = {ui_font_json};
  const monoFont = {mono_font_json};
  if (uiFont) {{
    r.style.setProperty('--ui-font', uiFont);
    r.style.setProperty('--body-font', uiFont);
    r.style.setProperty('--content-font', uiFont);
  }}
  if (monoFont) {{
    r.style.setProperty('--code-font', monoFont);
  }}
  const href = {href_json};
  const userCss = {user_css_json};
  const accentCss = {accent_css_json};
  const customCss = {custom_css_json};
  const applyStyles = () => {{
    const link = document.getElementById('theme-css');
    if (link && link.getAttribute('href') !== href) {{
      link.setAttribute('href', href);
    }}
    const userEl = document.getElementById('user-theme-css');
    if (userEl && userEl.textContent !== userCss) {{
      userEl.textContent = userCss;
    }}
    const accentEl = document.getElementById('user-accent-css');
    if (accentEl && accentEl.textContent !== accentCss) {{
      accentEl.textContent = accentCss;
    }}
    const customEl = document.getElementById('user-custom-css');
    if (customEl && customEl.textContent !== customCss) {{
      customEl.textContent = customCss;
    }}
    return !!(link && userEl && accentEl && customEl);
  }};
  if (!applyStyles() && typeof MutationObserver !== 'undefined') {{
    const obs = new MutationObserver(() => {{
      if (applyStyles()) obs.disconnect();
    }});
    obs.observe(r, {{ childList: true, subtree: true }});
    document.addEventListener('DOMContentLoaded', () => {{
      applyStyles();
      obs.disconnect();
    }}, {{ once: true }});
  }}
}})();"#
        )
    }

    pub fn record_synced_appearance(sync: &AppearanceSyncOut) {
        if let Ok(mut guard) = LAST_SYNCED.lock() {
            *guard = Some(sync.clone());
        }
    }

    pub fn apply_native_appearance(
        window: &tauri::WebviewWindow,
        settings: &SettingsOut,
        system_dark: bool,
        apply_window_theme_prop: bool,
    ) -> AppearanceSyncOut {
        let sync = compute_appearance_sync(settings, system_dark);
        let dark = sync.resolved_theme == "dark";
        let (bg_rgb, caption_bgr, text_bgr) = appearance_palette(&sync.color_theme, dark);
        if apply_window_theme_prop {
            let _ = window.set_theme(to_tauri_theme(sync.theme_mode));
        }
        let _ = window.set_background_color(Some(tauri::window::Color(
            bg_rgb.0, bg_rgb.1, bg_rgb.2, 255,
        )));
        os::apply_os_window_appearance(window, dark, bg_rgb, caption_bgr, text_bgr);
        sync
    }

    pub fn sync_if_needed(
        window: &tauri::WebviewWindow,
        settings: &SettingsOut,
        system_dark: bool,
    ) -> AppearanceSyncOut {
        let next = compute_appearance_sync(settings, system_dark);
        let already_synced = LAST_SYNCED
            .lock()
            .ok()
            .is_some_and(|g| g.as_ref() == Some(&next));
        if already_synced {
            return next;
        }
        let applied = apply_native_appearance(window, settings, system_dark, true);
        record_synced_appearance(&applied);
        applied
    }

    pub fn sync_appearance_on_theme_change(
        window: &tauri::WebviewWindow,
        settings: &SettingsOut,
    ) -> (AppearanceSyncOut, bool) {
        let system_dark = os::is_system_dark_mode();
        let next = compute_appearance_sync(settings, system_dark);
        let (unchanged, native_changed) = {
            let mut guard = LAST_SYNCED.lock().unwrap_or_else(|e| e.into_inner());
            let prev = guard.as_ref();
            if prev == Some(&next) {
                (true, false)
            } else {
                let native = prev.is_none_or(|p| {
                    p.resolved_theme != next.resolved_theme
                        || p.color_theme != next.color_theme
                        || p.accent_light != next.accent_light
                        || p.accent_dark != next.accent_dark
                });
                *guard = Some(next.clone());
                (false, native)
            }
        };
        if unchanged {
            return (next, false);
        }
        if native_changed {
            let _ = apply_native_appearance(window, settings, system_dark, false);
        }
        (next, true)
    }

    pub fn is_system_dark_mode() -> bool {
        os::is_system_dark_mode()
    }

    pub fn tune_webview2_runtime(window: &tauri::WebviewWindow, bg_rgb: (u8, u8, u8)) {
        os::tune_webview2_runtime(window, bg_rgb);
    }

    #[cfg(target_os = "windows")]
    pub fn cleanup_stale_ephemeral_profiles() {
        os::cleanup_stale_ephemeral_profiles();
    }

    #[cfg(target_os = "windows")]
    pub fn cleanup_bg_brush() {
        os::cleanup_bg_brush();
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn build_webview2_browser_args(gpu_enabled: bool) -> String {
        let base = "--disable-background-networking \
             --disable-component-update \
             --disable-domain-reliability \
             --disable-extensions \
             --disable-sync \
             --disable-speech-api \
             --disable-speech-synthesis-api \
             --disable-breakpad \
             --disable-crash-reporter \
             --disable-gpu-shader-disk-cache \
             --disk-cache-size=1 \
             --media-cache-size=1 \
             --renderer-process-limit=1 \
             --disable-features=SpareRendererForSitePerProcess,Translate,OptimizationHints,AutofillServerCommunication,MediaRouter,DialMediaRouteProvider,msEdgeLLM,msEdgeShoppingAssistant,msEdgeCollections,msEdgeSidebarV2,msSmartScreenProtection";
        if gpu_enabled {
            String::from(base)
        } else {
            format!("{base} --disable-gpu --disable-gpu-compositing")
        }
    }

    #[cfg(target_os = "windows")]
    mod os {
        use std::sync::atomic::{AtomicIsize, Ordering};
        use std::sync::Mutex;
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2Controller2, ICoreWebView2Settings4, ICoreWebView2Settings5,
            ICoreWebView2Settings6, ICoreWebView2_19, COREWEBVIEW2_COLOR,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        };
        use windows::core::{w, Interface, PCWSTR};
        use windows::Win32::Foundation::{CloseHandle, COLORREF, ERROR_ACCESS_DENIED, HWND};
        use windows::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
            DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
        };
        use windows::Win32::Graphics::Gdi::{
            CreateSolidBrush, DeleteObject, InvalidateRect, HGDIOBJ,
        };
        use windows::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
            REG_DWORD, REG_VALUE_TYPE,
        };
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        use windows::Win32::UI::WindowsAndMessaging::{SetClassLongPtrW, GCLP_HBRBACKGROUND};

        static CUSTOM_BG_BRUSH: AtomicIsize = AtomicIsize::new(0);
        static BRUSH_LOCK: Mutex<()> = Mutex::new(());

        struct RegKey(HKEY);

        impl Drop for RegKey {
            fn drop(&mut self) {
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }

        fn to_wide_null(s: &str) -> Vec<u16> {
            s.encode_utf16().chain(std::iter::once(0)).collect()
        }

        pub fn is_system_dark_mode() -> bool {
            let wide =
                to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
            let mut hkey = HKEY::default();
            let status = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(wide.as_ptr()),
                    Some(0),
                    KEY_READ,
                    &mut hkey,
                )
            };
            if !status.is_ok() {
                return false;
            }
            let key = RegKey(hkey);
            let mut kind = REG_VALUE_TYPE::default();
            let mut value = 1u32;
            let mut size = std::mem::size_of::<u32>() as u32;
            let status = unsafe {
                RegQueryValueExW(
                    key.0,
                    w!("AppsUseLightTheme"),
                    None,
                    Some(&mut kind),
                    Some((&mut value as *mut u32).cast::<u8>()),
                    Some(&mut size),
                )
            };
            status.is_ok() && kind == REG_DWORD && value == 0
        }

        fn set_window_background_brush(hwnd: isize, r: u8, g: u8, b: u8) {
            if hwnd == 0 {
                return;
            }
            let hwnd_win = HWND(hwnd as *mut std::ffi::c_void);
            let colorref = COLORREF(((b as u32) << 16) | ((g as u32) << 8) | (r as u32));
            let Ok(_guard) = BRUSH_LOCK.lock() else {
                return;
            };
            unsafe {
                let brush = CreateSolidBrush(colorref);
                if !brush.is_invalid() {
                    SetClassLongPtrW(hwnd_win, GCLP_HBRBACKGROUND, brush.0 as isize);
                    let _ = InvalidateRect(Some(hwnd_win), None, true);
                    let prev = CUSTOM_BG_BRUSH.swap(brush.0 as isize, Ordering::AcqRel);
                    if prev != 0 {
                        let _ = DeleteObject(HGDIOBJ(prev as *mut std::ffi::c_void));
                    }
                }
            }
        }

        pub fn cleanup_bg_brush() {
            let Ok(_guard) = BRUSH_LOCK.lock() else {
                return;
            };
            let prev = CUSTOM_BG_BRUSH.swap(0, Ordering::AcqRel);
            if prev != 0 {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(prev as *mut std::ffi::c_void));
                }
            }
        }

        pub fn apply_os_window_appearance(
            window: &tauri::WebviewWindow,
            dark: bool,
            bg_rgb: (u8, u8, u8),
            caption_bgr: u32,
            text_bgr: u32,
        ) {
            let hwnd = window.hwnd().map(|h| h.0 as isize).unwrap_or(0);
            if hwnd != 0 {
                let hwnd_win = HWND(hwnd as *mut std::ffi::c_void);
                let val: i32 = if dark { 1 } else { 0 };
                unsafe {
                    let res = DwmSetWindowAttribute(
                        hwnd_win,
                        DWMWA_USE_IMMERSIVE_DARK_MODE,
                        (&val as *const i32).cast(),
                        std::mem::size_of::<i32>() as u32,
                    );
                    if res.is_err() {
                        let _ = DwmSetWindowAttribute(
                            hwnd_win,
                            DWMWINDOWATTRIBUTE(19),
                            (&val as *const i32).cast(),
                            std::mem::size_of::<i32>() as u32,
                        );
                    }
                    let _ = DwmSetWindowAttribute(
                        hwnd_win,
                        DWMWA_CAPTION_COLOR,
                        (&caption_bgr as *const u32).cast(),
                        std::mem::size_of::<u32>() as u32,
                    );
                    let _ = DwmSetWindowAttribute(
                        hwnd_win,
                        DWMWA_TEXT_COLOR,
                        (&text_bgr as *const u32).cast(),
                        std::mem::size_of::<u32>() as u32,
                    );
                }
                set_window_background_brush(hwnd, bg_rgb.0, bg_rgb.1, bg_rgb.2);
            }

            let _ = window.with_webview(move |wv| {
                let controller = wv.controller();
                if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                    unsafe {
                        let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                            A: 255,
                            R: bg_rgb.0,
                            G: bg_rgb.1,
                            B: bg_rgb.2,
                        });
                    }
                }
            });
        }

        pub fn tune_webview2_runtime(window: &tauri::WebviewWindow, bg_rgb: (u8, u8, u8)) {
            let _ = window.with_webview(move |wv| {
                let controller = wv.controller();
                if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                    unsafe {
                        let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                            A: 255,
                            R: bg_rgb.0,
                            G: bg_rgb.1,
                            B: bg_rgb.2,
                        });
                    }
                }
                let Ok(core) = (unsafe { controller.CoreWebView2() }) else {
                    return;
                };
                if let Ok(wv19) = core.cast::<ICoreWebView2_19>() {
                    unsafe {
                        let _ = wv19
                            .SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
                    }
                }
                if let Ok(settings) = unsafe { core.Settings() } {
                    unsafe {
                        let _ = settings.SetIsBuiltInErrorPageEnabled(false);
                        let _ = settings.SetIsStatusBarEnabled(false);
                    }
                    if let Ok(s4) = settings.cast::<ICoreWebView2Settings4>() {
                        unsafe {
                            let _ = s4.SetIsGeneralAutofillEnabled(false);
                            let _ = s4.SetIsPasswordAutosaveEnabled(false);
                        }
                    }
                    if let Ok(s5) = settings.cast::<ICoreWebView2Settings5>() {
                        unsafe {
                            let _ = s5.SetIsPinchZoomEnabled(false);
                        }
                    }
                    if let Ok(s6) = settings.cast::<ICoreWebView2Settings6>() {
                        unsafe {
                            let _ = s6.SetIsSwipeNavigationEnabled(false);
                        }
                    }
                }
            });
        }

        fn is_windows_process_alive(pid: u32) -> bool {
            const STILL_ACTIVE: u32 = 259;
            match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
                Ok(handle) => {
                    let mut exit_code = 0u32;
                    let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) }.is_ok();
                    let _ = unsafe { CloseHandle(handle) };
                    !ok || exit_code == STILL_ACTIVE
                }
                Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
            }
        }

        pub fn cleanup_stale_ephemeral_profiles() {
            let my_pid = std::process::id();
            let Some(local) = dirs::data_local_dir() else {
                return;
            };
            let udf_root = local.join("Cael").join("CaelBit").join("WebView2");
            let Ok(entries) = std::fs::read_dir(&udf_root) else {
                return;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                let pid_str = name_str
                    .strip_prefix("ephemeral-sw-")
                    .or_else(|| name_str.strip_prefix("ephemeral-gpu-"))
                    .or_else(|| name_str.strip_prefix("ephemeral-"));
                let Some(pid_str) = pid_str else {
                    continue;
                };
                let Ok(pid) = pid_str.parse::<u32>() else {
                    continue;
                };
                if pid == my_pid || is_windows_process_alive(pid) {
                    continue;
                }
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    mod os {
        pub fn is_system_dark_mode() -> bool {
            let mut cmd = std::process::Command::new("gsettings");
            caelbit_app::state::scrub_child_env(&mut cmd);
            if let Ok(output) = cmd
                .args(["get", "org.gnome.desktop.interface", "color-scheme"])
                .output()
            {
                if output.status.success() {
                    let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
                    if text.contains("prefer-dark") {
                        return true;
                    }
                    if text.contains("prefer-light") || text.contains("default") {
                        return false;
                    }
                }
            }
            let mut cmd2 = std::process::Command::new("gsettings");
            caelbit_app::state::scrub_child_env(&mut cmd2);
            if let Ok(output) = cmd2
                .args(["get", "org.gnome.desktop.interface", "gtk-theme"])
                .output()
            {
                if output.status.success() {
                    let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
                    if text.contains("dark") {
                        return true;
                    }
                }
            }
            std::env::var("GTK_THEME")
                .map(|v| v.to_ascii_lowercase().contains("dark"))
                .unwrap_or(false)
        }

        pub fn apply_os_window_appearance(
            _window: &tauri::WebviewWindow,
            _dark: bool,
            _bg_rgb: (u8, u8, u8),
            _caption_bgr: u32,
            _text_bgr: u32,
        ) {
        }

        pub fn tune_webview2_runtime(_window: &tauri::WebviewWindow, _bg_rgb: (u8, u8, u8)) {}
    }
}

fn font_pref_css_stack(raw: &str, is_mono: bool) -> Option<String> {
    let clean = cael_core::fonts::sanitize_font_pref(raw);
    if clean == cael_core::fonts::FONT_VALUE_DEFAULT {
        return None;
    }
    let fallback = if is_mono {
        "\"Cascadia Mono\", \"Consolas\", \"Courier New\", monospace"
    } else {
        "\"Segoe UI Variable\", \"Segoe UI\", system-ui, -apple-system, sans-serif"
    };
    if clean == cael_core::fonts::FONT_VALUE_SYSTEM {
        return Some(fallback.to_string());
    }
    let quoted = serde_json::to_string(&clean).ok()?;
    Some(format!("{quoted}, {fallback}"))
}

fn caelfont_cors_origin() -> &'static str {
    if cfg!(target_os = "windows") {
        "http://tauri.localhost"
    } else {
        "tauri://localhost"
    }
}

fn build_caelfont_response(
    req_path: &str,
    user_fonts: &cael_core::fonts::UserFontStore,
) -> tauri::http::Response<Vec<u8>> {
    let clean = req_path.split('?').next().unwrap_or(req_path);
    if let Some(id) = clean.strip_prefix(cael_core::fonts::USER_FONT_ROUTE_PREFIX) {
        if cael_core::fonts::is_valid_user_font_id(id) {
            if let Some((bytes, mime)) = user_fonts.get_asset(id) {
                return tauri::http::Response::builder()
                    .status(200)
                    .header("Content-Type", mime)
                    .header("Cache-Control", "no-store")
                    .header("X-Content-Type-Options", "nosniff")
                    .header("Access-Control-Allow-Origin", caelfont_cors_origin())
                    .header("Vary", "Origin")
                    .body(bytes.to_vec())
                    .unwrap();
            }
        }
    }
    tauri::http::Response::builder()
        .status(404)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(b"Not Found".to_vec())
        .unwrap()
}

fn main() {
    // Configure Linux WebKit compositing env BEFORE spawning any threads or initializing Tauri/GTK
    // (concurrent setenv/getenv across threads is POSIX UB). Only opt out of disabling compositing
    // when the user explicitly enabled GPU acceleration in settings.json.
    #[cfg(not(target_os = "windows"))]
    {
        let gpu_enabled = caelbit_mcp::helper::default_settings_path()
            .map(|p| platform::peek_gpu_acceleration(&p))
            .unwrap_or(false);
        if !gpu_enabled && std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none() {
            std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
            caelbit_app::state::mark_webkit_compositing_env_set();
        }
    }

    let st = Arc::new(AppState::new());
    let geom_saver = Arc::new(GeometrySaver::spawn(Arc::clone(&st)));
    let revealed = Arc::new(AtomicBool::new(false));
    let drops = Arc::new(DropStore::new());
    st.log("info", "CaelBit started");
    {
        let s = st.clone();
        std::thread::spawn(move || background::run_ticker(s));
        let s = st.clone();
        std::thread::spawn(move || background::run_hotkeys(s));
    }

    let ephemeral_dir_to_clean: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
    let ephemeral_dir_setup = Arc::clone(&ephemeral_dir_to_clean);
    let revealed_setup = Arc::clone(&revealed);
    let geom_saver_exit = Arc::clone(&geom_saver);
    let user_fonts = Arc::new(cael_core::fonts::UserFontStore::new());
    user_fonts.reload(
        &i18n::CAELBIT_META.fonts_dir(),
        &cael_core::app_meta::AppMeta::shared_fonts_dir(),
    );
    let proto_user_fonts = Arc::clone(&user_fonts);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(st)
        .manage(geom_saver)
        .manage(revealed)
        .manage(drops)
        .manage(user_fonts)
        .manage(Arc::new(ClaudeConnection::new()))
        .register_uri_scheme_protocol("caelfont", move |_ctx, req| {
            build_caelfont_response(req.uri().path(), &proto_user_fonts)
        })
        .setup(move |app| {
            // settings live in the user's app-data folder (%APPDATA%\Cael\CaelBit on Windows)
            if let Some(file) = caelbit_mcp::helper::default_settings_path() {
                app.state::<Arc<AppState>>().load_settings(file);
            }
            // "Let Claude use CaelBit": starts listening only if it was left switched on in Settings
            let state = app.state::<Arc<AppState>>();
            app.state::<Arc<ClaudeConnection>>().apply(&state);

            let settings = state.settings_get();
            let system_dark = platform::is_system_dark_mode();
            let sync = platform::compute_appearance_sync(&settings, system_dark);
            let dark = sync.resolved_theme == "dark";
            let (bg_rgb, _, _) = platform::appearance_palette(&sync.color_theme, dark);
            let resolved_theme = themes::resolve_active_theme(&sync.color_theme);
            let custom_css = themes::load_custom_css();
            let init_script = platform::build_appearance_init_script(
                &sync,
                resolved_theme.is_user.then_some(resolved_theme.css.as_str()),
                &custom_css,
            );

            let revealed_load = Arc::clone(&revealed_setup);

            let use_incognito = platform::should_use_webview_incognito(
                cfg!(target_os = "windows"),
                cfg!(debug_assertions),
                std::env::var("TAURI_WEBVIEW_AUTOMATION").as_deref() == Ok("true"),
            );

            let builder = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("CaelBit")
            .inner_size(1280.0, 800.0)
            .min_inner_size(1000.0, 620.0)
            .center()
            .visible(false)
            .incognito(use_incognito)
            .background_color(tauri::window::Color(bg_rgb.0, bg_rgb.1, bg_rgb.2, 255))
            .theme(platform::to_tauri_theme(settings.theme_mode))
            .initialization_script(&init_script)
            .on_page_load(move |win, payload| {
                if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished)
                    && !revealed_load.swap(true, Ordering::AcqRel)
                {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            });

            #[cfg(target_os = "windows")]
            let builder = {
                let base_udf = dirs::data_local_dir()
                    .unwrap_or_else(std::env::temp_dir)
                    .join("Cael")
                    .join("CaelBit")
                    .join("WebView2");
                let prefix = if settings.gpu_acceleration {
                    "ephemeral-gpu"
                } else {
                    "ephemeral-sw"
                };
                let ephemeral_dir = base_udf.join(format!("{prefix}-{}", std::process::id()));
                let _ = std::fs::create_dir_all(&ephemeral_dir);
                if let Ok(mut guard) = ephemeral_dir_setup.lock() {
                    *guard = Some(ephemeral_dir.clone());
                }
                builder
                    .data_directory(ephemeral_dir)
                    .additional_browser_args(&platform::build_webview2_browser_args(
                        settings.gpu_acceleration,
                    ))
            };

            #[cfg(not(target_os = "windows"))]
            let builder = if !use_incognito {
                let ephemeral_dir =
                    std::env::temp_dir().join(format!("caelbit-e2e-webkit-{}", std::process::id()));
                let _ = std::fs::create_dir_all(&ephemeral_dir);
                if let Ok(mut guard) = ephemeral_dir_setup.lock() {
                    *guard = Some(ephemeral_dir.clone());
                }
                builder.data_directory(ephemeral_dir)
            } else {
                builder
            };

            let window = builder.build()?;
            platform::apply_native_appearance(&window, &settings, system_dark, false);
            platform::record_synced_appearance(&sync);
            platform::tune_webview2_runtime(&window, bg_rgb);

            // Restore monitor-clamped window geometry before revealing the window.
            if let Some(saved) = state.window_geometry() {
                if let Ok(monitors) = window.available_monitors() {
                    let rects: Vec<MonitorRect> = monitors
                        .into_iter()
                        .map(|m| {
                            let p = m.position();
                            let s = m.size();
                            MonitorRect {
                                x: p.x,
                                y: p.y,
                                width: s.width,
                                height: s.height,
                                scale_factor: m.scale_factor(),
                            }
                        })
                        .collect();
                    if let Some(clamped) = clamp_window_geometry(saved, &rects, 1000, 620) {
                        let _ = window.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(
                            clamped.width,
                            clamped.height,
                        )));
                        let _ = window.set_position(tauri::Position::Physical(
                            tauri::PhysicalPosition::new(clamped.x, clamped.y),
                        ));
                        if clamped.maximized {
                            let _ = window.maximize();
                        }
                    }
                }
            }

            // the pin in the top bar was left on
            if settings.on_top {
                let _ = window.set_always_on_top(true);
            }

            let win_fallback = window.clone();
            let revealed_fallback = Arc::clone(&revealed_setup);
            let _ = std::thread::Builder::new()
                .name("caelbit-reveal-fallback".to_string())
                .spawn(move || {
                    std::thread::sleep(Duration::from_millis(350));
                    if !revealed_fallback.swap(true, Ordering::AcqRel) {
                        let _ = win_fallback.show();
                        let _ = win_fallback.set_focus();
                    }
                });

            #[cfg(target_os = "windows")]
            let _ = std::thread::Builder::new()
                .name("caelbit-ephemeral-cleanup".to_string())
                .spawn(platform::cleanup_stale_ephemeral_profiles);

            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                window.state::<Arc<GeometrySaver>>().flush();
                let state = window.state::<Arc<AppState>>();
                // unsaved table changes or unsaved pointer scan results
                // (one lock at a time)
                let table_dirty = state.table.lock().unwrap().dirty;
                let dirty = table_dirty || state.pointers.lock().unwrap().unsaved();
                if dirty {
                    let mut last = state.close_requested_at.lock().unwrap();
                    // a second close within a few seconds always closes, in case the page can't ask
                    let recent = last
                        .map(|t| t.elapsed() < Duration::from_secs(4))
                        .unwrap_or(false);
                    if !recent {
                        *last = Some(Instant::now());
                        api.prevent_close();
                        let _ = window.emit("close-requested", ());
                    }
                }
            }
            tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => {
                record_window_geometry_event(window);
            }
            tauri::WindowEvent::DragDrop(ev) if window.label() == "main" => match ev {
                DragDropEvent::Enter { .. } => {
                    let _ = window.emit("file-drag-hover", serde_json::json!({ "active": true }));
                }
                DragDropEvent::Leave => {
                    let _ = window.emit("file-drag-hover", serde_json::json!({ "active": false }));
                }
                DragDropEvent::Drop { paths, .. } => {
                    let _ = window.emit("file-drag-hover", serde_json::json!({ "active": false }));
                    let Some(path) = paths.first() else {
                        return;
                    };
                    let display_name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "file".to_string());
                    let safe_name = commands::sanitize_window_title(&display_name);
                    let Some(kind) = classify_drop_path(path) else {
                        let _ = window.emit(
                            "file-drop-rejected",
                            serde_json::json!({
                                "name": safe_name,
                                "reason": "CaelBit opens .toml/.zip tables, .ct Cheat Engine tables, and .caelbit-ptr pointer results."
                            }),
                        );
                        return;
                    };
                    if let Err(err) = caelbit_core::util::validate_local_read_file(path) {
                        let _ = window.emit(
                            "file-drop-rejected",
                            serde_json::json!({
                                "name": safe_name,
                                "reason": err.to_string(),
                            }),
                        );
                        return;
                    }
                    let token = window
                        .state::<Arc<DropStore>>()
                        .store(path.clone(), kind);
                    let _ = window.emit(
                        "file-dropped",
                        serde_json::json!({
                            "token": token,
                            "kind": kind,
                            "name": safe_name,
                        }),
                    );
                }
                _ => {}
            },
            tauri::WindowEvent::ThemeChanged(_) if window.label() == "main" => {
                let state = window.state::<Arc<AppState>>();
                let settings = state.settings_get();
                if let Some(wv) = window.app_handle().get_webview_window("main") {
                    let (sync, changed) = platform::sync_appearance_on_theme_change(&wv, &settings);
                    if changed {
                        let _ = wv.emit("theme-changed", &sync);
                    }
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_processes,
            commands::attach,
            commands::detach,
            commands::status,
            commands::scan_start,
            commands::scan_reset,
            commands::job_cancel,
            commands::scan_results,
            commands::write_address,
            commands::table_get,
            commands::table_set_list,
            commands::table_values,
            commands::entry_add,
            commands::entry_add_address,
            commands::entry_update,
            commands::entry_delete,
            commands::entry_move,
            commands::entry_set_value,
            commands::entry_freeze,
            commands::entry_preview,
            commands::entries_set_value,
            commands::entries_set_number,
            commands::entries_freeze,
            commands::entries_link,
            commands::entry_unlink,
            commands::entry_add_linked,
            commands::entries_patch,
            commands::entries_duplicate,
            commands::entry_copy_action,
            commands::write_addresses,
            commands::undo_change,
            commands::entry_restore,
            commands::read_memory,
            commands::resolve_address,
            commands::describe_address,
            commands::scan_undo,
            commands::pointer_save,
            commands::pointer_open,
            commands::attach_suggestion,
            commands::table_suggestion,
            commands::table_open_latest,
            commands::settings_get,
            commands::settings_set,
            commands::settings_set_speeds,
            commands::settings_set_performance,
            commands::settings_set_zoom,
            commands::settings_set_extensions_on_open,
            commands::settings_set_columns,
            commands::settings_set_appearance,
            commands::fonts_get_user,
            commands::fonts_list_system,
            commands::fonts_reload,
            commands::fonts_open_folder,
            commands::i18n_get,
            commands::i18n_set_language,
            commands::i18n_reload,
            commands::i18n_open_folder,
            commands::i18n_export_template,
            commands::themes_list,
            commands::themes_open_folder,
            commands::themes_reload,
            commands::themes_export_current,
            commands::app_memory_usage,
            commands::check_for_updates,
            commands::open_external_url,
            commands::drop_accept,
            commands::drop_discard,
            commands::window_on_top,
            commands::window_set_title,
            commands::window_toggle_fullscreen,
            commands::window_sync_theme,
            commands::claude_get,
            commands::claude_set,
            commands::claude_new_key,
            commands::table_new,
            commands::table_open,
            commands::table_save,
            commands::table_set_info,
            commands::ct_import,
            commands::pointer_scan_start,
            commands::pointer_results,
            commands::pointer_filter,
            commands::pointer_add,
            commands::pointer_clear,
            commands::readme,
            commands::ext_state,
            commands::ext_add,
            commands::ext_remove,
            commands::ext_enable,
            commands::ext_reload,
            commands::ext_answer,
            commands::ext_invoke,
            commands::ext_picker_rows,
            commands::ext_picker_pick,
            commands::log_since,
            commands::app_quit,
        ])
        .build(tauri::generate_context!())
        .expect("error while building CaelBit");

    app.run(move |_app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            geom_saver_exit.shutdown_and_flush();
            #[cfg(target_os = "windows")]
            platform::cleanup_bg_brush();
            if let Ok(guard) = ephemeral_dir_to_clean.lock() {
                if let Some(ref dir) = *guard {
                    for attempt in 0..4 {
                        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
                            break;
                        }
                        if attempt < 3 {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        build_caelfont_response, caelfont_cors_origin, clamp_window_geometry, classify_drop_path,
        platform, DropKind, MonitorRect,
    };
    use caelbit_app::state::{AppearanceSyncOut, ThemeMode, WindowGeometry};
    use std::path::Path;

    #[test]
    fn webview_incognito_policy_only_relaxes_for_linux_debug_automation() {
        assert!(platform::should_use_webview_incognito(true, true, true));
        assert!(platform::should_use_webview_incognito(true, false, true));
        assert!(platform::should_use_webview_incognito(false, false, true));
        assert!(platform::should_use_webview_incognito(false, true, false));
        assert!(platform::should_use_webview_incognito(false, false, false));
        assert!(!platform::should_use_webview_incognito(false, true, true));
    }

    #[test]
    fn webview2_browser_args_respect_gpu_toggle_and_trim_features() {
        let sw = platform::build_webview2_browser_args(false);
        assert!(sw.contains("--disable-gpu"));
        assert!(sw.contains("--disable-gpu-compositing"));
        assert!(sw.contains("--disk-cache-size=1"));
        assert!(sw.contains("--media-cache-size=1"));
        assert!(sw.contains("--renderer-process-limit=1"));
        assert!(sw.contains("SpareRendererForSitePerProcess"));

        let gpu = platform::build_webview2_browser_args(true);
        assert!(!gpu.contains("--disable-gpu "));
        assert!(!gpu.ends_with("--disable-gpu"));
        assert!(!gpu.contains("--disable-gpu-compositing"));
        assert!(gpu.contains("--disk-cache-size=1"));
        assert!(gpu.contains("--disable-gpu-shader-disk-cache"));
        assert!(gpu.contains("SpareRendererForSitePerProcess"));
    }

    #[test]
    fn appearance_palette_matches_four_quadrants() {
        assert_eq!(
            platform::appearance_palette("default", false),
            ((255, 255, 255), 0x00F6F4F3, 0x0028231F)
        );
        assert_eq!(
            platform::appearance_palette("default", true),
            ((0, 0, 0), 0x000A0A0A, 0x00F6F3F0)
        );
        assert_eq!(
            platform::appearance_palette("high-contrast", false),
            ((255, 255, 255), 0x00F4F1EE, 0x00000000)
        );
        assert_eq!(
            platform::appearance_palette("high-contrast", true),
            ((0, 0, 0), 0x00080605, 0x00FFFFFF)
        );
    }

    #[test]
    fn appearance_init_script_sets_dataset_and_user_styles() {
        let sync = AppearanceSyncOut {
            theme_mode: ThemeMode::Dark,
            color_theme: "my-custom".to_string(),
            accent_light: "emerald".to_string(),
            accent_dark: "#f5b83d".to_string(),
            ui_font: "default".to_string(),
            mono_font: "default".to_string(),
            boost_contrast: true,
            backdrop_blur: true,
            resolved_theme: "dark".to_string(),
            system_dark: false,
        };
        let js = platform::build_appearance_init_script(
            &sync,
            Some("html[data-theme=\"dark\"] { --bg: #010203; }"),
            "body { font-size: 13px; }",
        );
        assert!(js.contains("r.dataset.theme = \"dark\""));
        assert!(js.contains("r.dataset.colorTheme = \"my-custom\""));
        assert!(js.contains("r.dataset.contrast = 'high'"));
        assert!(js.contains("r.dataset.backdropBlur = \"on\""));
        assert!(js.contains("user-theme-css"));
        assert!(js.contains("user-accent-css"));
        assert!(js.contains("#0d7a52"));
        assert!(js.contains("#f5b83d"));
        assert!(js.contains("user-custom-css"));
        assert!(js.contains("MutationObserver"));
        assert!(js.contains("themes/default.css"));
        assert!(js.contains("const uiFont = null;"));
        assert!(js.contains("const monoFont = null;"));
    }

    #[test]
    fn test_caelfont_protocol_serves_opaque_ids_cors_and_rejects_hostile() {
        let tmp =
            std::env::temp_dir().join(format!("caelbit-caelfont-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let shared = tmp.join("Cael").join("fonts");
        let app = tmp.join("Cael").join("CaelBit").join("fonts");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::create_dir_all(&app).unwrap();
        let mut fake = vec![0u8; 64];
        fake[0..4].copy_from_slice(b"wOF2");
        std::fs::write(app.join("MyFace-Regular.woff2"), &fake).unwrap();

        let store = cael_core::fonts::UserFontStore::new();
        let payload = store.reload(&app, &shared);
        let id = payload.faces[0].id.clone();

        let ok = build_caelfont_response(&format!("/cael/user-fonts/{id}"), &store);
        assert_eq!(ok.status(), 200);
        assert_eq!(ok.headers().get("Content-Type").unwrap(), "font/woff2");
        assert_eq!(ok.headers().get("Cache-Control").unwrap(), "no-store");
        assert_eq!(
            ok.headers().get("X-Content-Type-Options").unwrap(),
            "nosniff"
        );
        assert_eq!(
            ok.headers().get("Access-Control-Allow-Origin").unwrap(),
            caelfont_cors_origin()
        );
        assert_eq!(ok.headers().get("Vary").unwrap(), "Origin");
        assert_eq!(ok.body().as_slice(), fake.as_slice());

        // Reload invalidates old ID; traversal/invalid IDs return 404.
        let _ = store.reload(&app, &shared);
        for bad in [
            format!("/cael/user-fonts/{id}"),
            "/cael/user-fonts/../secret".to_string(),
            "/cael/user-fonts/UF-1-0".to_string(),
        ] {
            let resp = build_caelfont_response(&bad, &store);
            assert_eq!(resp.status(), 404, "expected 404 for {bad}");
            assert_eq!(
                resp.headers().get("X-Content-Type-Options").unwrap(),
                "nosniff"
            );
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn peek_gpu_acceleration_handles_missing_valid_and_malformed() {
        let dir = std::env::temp_dir().join(format!("caelbit-peek-gpu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");

        assert!(!platform::peek_gpu_acceleration(&file));
        std::fs::write(&file, r#"{ "gpu_acceleration": true }"#).unwrap();
        assert!(platform::peek_gpu_acceleration(&file));
        std::fs::write(&file, r#"{ "gpu_acceleration": false }"#).unwrap();
        assert!(!platform::peek_gpu_acceleration(&file));
        std::fs::write(&file, "{ not json").unwrap();
        assert!(!platform::peek_gpu_acceleration(&file));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classify_drop_path_handles_supported_and_rejected_extensions() {
        assert_eq!(
            classify_drop_path(Path::new("game.toml")),
            Some(DropKind::Table)
        );
        assert_eq!(
            classify_drop_path(Path::new("pack.ZIP")),
            Some(DropKind::Table)
        );
        assert_eq!(
            classify_drop_path(Path::new("legacy.CT")),
            Some(DropKind::Ct)
        );
        assert_eq!(
            classify_drop_path(Path::new("scan.caelbit-ptr")),
            Some(DropKind::Pointers)
        );
        assert_eq!(classify_drop_path(Path::new("notes.txt")), None);
        assert_eq!(classify_drop_path(Path::new("game.toml.exe")), None);
        assert_eq!(classify_drop_path(Path::new("noext")), None);
    }

    #[test]
    fn clamp_window_geometry_clamps_disconnected_oversized_and_negative_monitors() {
        let primary = MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale_factor: 1.0,
        };
        let left_monitor = MonitorRect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
            scale_factor: 1.0,
        };

        // Valid normal restore.
        let ok = clamp_window_geometry(
            WindowGeometry {
                x: 100,
                y: 80,
                width: 1280,
                height: 800,
                maximized: false,
            },
            &[primary],
            1000,
            620,
        )
        .unwrap();
        assert_eq!(ok.x, 100);
        assert_eq!(ok.y, 80);

        // Disconnected external monitor falls back onto primary.
        let off = clamp_window_geometry(
            WindowGeometry {
                x: 3200,
                y: 120,
                width: 1280,
                height: 800,
                maximized: false,
            },
            &[primary],
            1000,
            620,
        )
        .unwrap();
        assert_eq!(off.x, 1920 - 1280);
        assert_eq!(off.y, 120);

        // Oversized window shrinks to fit.
        let big = clamp_window_geometry(
            WindowGeometry {
                x: -50,
                y: -50,
                width: 2400,
                height: 1400,
                maximized: true,
            },
            &[primary],
            1000,
            620,
        )
        .unwrap();
        assert_eq!((big.x, big.y, big.width, big.height), (0, 0, 1920, 1080));
        assert!(big.maximized);

        // Negative multi-monitor coordinate preserved when visible.
        let neg = clamp_window_geometry(
            WindowGeometry {
                x: -1700,
                y: 100,
                width: 1200,
                height: 750,
                maximized: false,
            },
            &[primary, left_monitor],
            1000,
            620,
        )
        .unwrap();
        assert_eq!(neg.x, -1700);
        assert_eq!(neg.y, 100);

        // Minimized sentinel (-32000) rejected.
        assert_eq!(
            clamp_window_geometry(
                WindowGeometry {
                    x: -32000,
                    y: -32000,
                    width: 1280,
                    height: 800,
                    maximized: false,
                },
                &[primary],
                1000,
                620,
            ),
            None
        );
    }
}
