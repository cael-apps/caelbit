//! Built-in 12-theme embedding, verified user custom theme & `custom.css` loading,
//! and dynamic OS titlebar/background palette extraction.

use cael_core::themes::{
    format_exported_theme_css, valid_theme_slug, ThemeWarning, MAX_USER_THEME_FILES_PER_DIR,
    MAX_USER_THEME_FILES_TOTAL, MAX_USER_THEME_SCANNED_ENTRIES, MAX_USER_THEME_WARNINGS,
};
use cael_core::util::{
    has_ntfs_ads_colon, has_relative_symlink_component, is_symlink_or_reparse_path,
    is_unc_or_device_path_str, strip_bidi_controls, symlink_targets_unc,
};
use caelbit_app::state::sanitize_color_theme;
use caelbit_core::util::open_verified_local_file;
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/builtin_themes.rs"));

pub const MAX_USER_CSS_BYTES: usize = cael_core::themes::MAX_USER_CSS_BYTES;
const MAX_WARNING_FILE_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThemeInfoOut {
    pub id: String,
    pub name: String,
    pub is_user: bool,
    pub css: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThemesOut {
    pub themes: Vec<ThemeInfoOut>,
    pub custom_css: String,
    pub warnings: Vec<ThemeWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTheme {
    pub id: String,
    pub css: String,
    pub is_user: bool,
}

pub fn user_themes_dir() -> PathBuf {
    cael_core::themes::user_themes_dir(&crate::i18n::CAELBIT_META)
}

pub fn shared_themes_dir() -> PathBuf {
    cael_core::AppMeta::shared_themes_dir()
}

pub fn custom_css_path() -> PathBuf {
    cael_core::themes::custom_css_path(&crate::i18n::CAELBIT_META)
}

#[allow(dead_code)]
pub fn sanitize_display_name(raw: &str) -> String {
    cael_core::themes::sanitize_theme_display_name(raw)
}

#[allow(dead_code)]
pub fn parse_theme_display_name(id: &str, css: &str) -> String {
    cael_core::themes::parse_theme_display_name(id, css)
}

fn sanitize_warning_text(raw: &str, max_chars: usize) -> String {
    strip_bidi_controls(raw)
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect()
}

fn warning_file_label(source_label: &str, file_name: &str) -> String {
    let safe_source = sanitize_warning_text(source_label, 16);
    let safe_name = sanitize_warning_text(file_name, MAX_WARNING_FILE_LEN);
    if safe_source.is_empty() {
        safe_name
    } else if safe_name.is_empty() {
        safe_source
    } else {
        format!("{safe_source}/{safe_name}")
    }
}

fn push_warning(warnings: &mut Vec<ThemeWarning>, file: String, message: &str) {
    if warnings.len() < MAX_USER_THEME_WARNINGS {
        warnings.push(ThemeWarning {
            file,
            message: message.to_string(),
        });
    }
}

fn is_ignored_theme_dir_file(file_name: &str) -> bool {
    matches!(
        file_name.to_ascii_lowercase().as_str(),
        "desktop.ini" | "thumbs.db" | ".ds_store" | "readme.md"
    )
}

fn tail_base(dir: &Path, tail_levels: usize) -> Option<&Path> {
    let mut cur = dir;
    for _ in 0..tail_levels {
        cur = cur.parent()?;
    }
    Some(cur)
}

fn is_safe_theme_dir_path(dir: &Path, tail_levels: usize) -> bool {
    let dir_str = dir.to_string_lossy();
    if is_unc_or_device_path_str(&dir_str) || has_ntfs_ads_colon(dir) || symlink_targets_unc(dir) {
        return false;
    }
    if let Some(base) = tail_base(dir, tail_levels) {
        if has_relative_symlink_component(base, dir) {
            return false;
        }
    }
    true
}

fn read_verified_capped_css(path: &Path, max_bytes: usize) -> Result<String, &'static str> {
    let file = open_verified_local_file(path).map_err(|_| "Could not safely open theme file.")?;
    let meta = file
        .metadata()
        .map_err(|_| "Could not inspect theme file.")?;
    if !meta.is_file() {
        return Err("Skipped non-regular theme file.");
    }
    let mut bytes = Vec::new();
    let cap = (max_bytes as u64).saturating_add(1);
    file.take(cap)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read theme file.")?;
    if bytes.is_empty() {
        return Err("Skipped empty theme file.");
    }
    if bytes.len() > max_bytes {
        return Err("Skipped theme file exceeding size limit.");
    }
    String::from_utf8(bytes).map_err(|_| "Skipped theme file (invalid UTF-8).")
}

#[allow(clippy::too_many_arguments)]
fn load_user_theme_dir(
    dir: &Path,
    source_label: &str,
    tail_levels: usize,
    max_file_bytes: usize,
    max_files_per_dir: usize,
    max_files_total: usize,
    loaded_total: &mut usize,
    themes: &mut [ThemeInfoOut],
    extra_user: &mut Vec<ThemeInfoOut>,
    warnings: &mut Vec<ThemeWarning>,
) {
    if dir.as_os_str().is_empty() {
        return;
    }
    if !is_safe_theme_dir_path(dir, tail_levels) {
        push_warning(
            warnings,
            sanitize_warning_text(source_label, 16),
            "Skipped unsafe themes directory path.",
        );
        return;
    }

    let dir_meta = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(_) => {
            push_warning(
                warnings,
                sanitize_warning_text(source_label, 16),
                "Could not inspect themes directory.",
            );
            return;
        }
    };
    if is_symlink_or_reparse_path(dir, &dir_meta) || !dir_meta.is_dir() {
        push_warning(
            warnings,
            sanitize_warning_text(source_label, 16),
            "Skipped themes directory (not a regular local directory).",
        );
        return;
    }

    let Ok(read_dir) = std::fs::read_dir(dir) else {
        push_warning(
            warnings,
            sanitize_warning_text(source_label, 16),
            "Could not read themes directory.",
        );
        return;
    };

    let mut entries: Vec<_> = read_dir
        .flatten()
        .take(MAX_USER_THEME_SCANNED_ENTRIES + 1)
        .collect();
    if entries.len() > MAX_USER_THEME_SCANNED_ENTRIES {
        entries.truncate(MAX_USER_THEME_SCANNED_ENTRIES);
        push_warning(
            warnings,
            sanitize_warning_text(source_label, 16),
            "Stopped scanning after directory entry limit.",
        );
    }
    entries.sort_by_key(|e| e.file_name());

    let mut loaded_in_dir = 0usize;
    for entry in entries {
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if is_ignored_theme_dir_file(&file_name) {
            continue;
        }

        let label = warning_file_label(source_label, &file_name);
        let entry_meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                push_warning(warnings, label, "Could not inspect theme file.");
                continue;
            }
        };
        if is_symlink_or_reparse_path(&path, &entry_meta) {
            push_warning(warnings, label, "Skipped symlink or reparse point.");
            continue;
        }
        if entry_meta.file_type().is_dir() {
            continue;
        }
        if !entry_meta.file_type().is_file() {
            push_warning(warnings, label, "Skipped non-regular theme file.");
            continue;
        }

        let is_css = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("css"));
        if !is_css {
            push_warning(
                warnings,
                label,
                "Unsupported file extension (allowed: .css).",
            );
            continue;
        }

        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            push_warning(warnings, label, "Invalid theme filename.");
            continue;
        };
        let Some(id) = valid_theme_slug(stem) else {
            push_warning(
                warnings,
                label,
                "Invalid theme filename (use 1-64 ASCII letters, digits, '-' or '_').",
            );
            continue;
        };

        if loaded_in_dir >= max_files_per_dir {
            push_warning(
                warnings,
                sanitize_warning_text(source_label, 16),
                "Stopped loading after per-folder theme file limit.",
            );
            break;
        }
        if *loaded_total >= max_files_total {
            push_warning(
                warnings,
                sanitize_warning_text(source_label, 16),
                "Stopped loading after total theme file limit.",
            );
            break;
        }

        let css = match read_verified_capped_css(&path, max_file_bytes) {
            Ok(c) => c,
            Err(msg) => {
                push_warning(warnings, label, msg);
                continue;
            }
        };

        let name = parse_theme_display_name(&id, &css);
        if let Some(existing) = themes.iter_mut().find(|t| t.id == id) {
            existing.name = name;
            existing.is_user = true;
            existing.css = Some(css);
        } else if let Some(existing) = extra_user.iter_mut().find(|t| t.id == id) {
            existing.name = name;
            existing.is_user = true;
            existing.css = Some(css);
        } else {
            extra_user.push(ThemeInfoOut {
                id,
                name,
                is_user: true,
                css: Some(css),
            });
        }
        loaded_in_dir += 1;
        *loaded_total += 1;
    }
}

pub fn list_themes_with_dirs(app_dir: &Path, shared_dir: &Path, custom_path: &Path) -> ThemesOut {
    let mut themes: Vec<ThemeInfoOut> = BUILTIN_THEMES
        .iter()
        .map(|(id, name, _)| ThemeInfoOut {
            id: (*id).to_string(),
            name: (*name).to_string(),
            is_user: false,
            css: None,
        })
        .collect();
    let mut extra_user = Vec::new();
    let mut warnings = Vec::new();
    let mut loaded_total = 0usize;

    load_user_theme_dir(
        shared_dir,
        "shared",
        2,
        MAX_USER_CSS_BYTES,
        MAX_USER_THEME_FILES_PER_DIR,
        MAX_USER_THEME_FILES_TOTAL,
        &mut loaded_total,
        &mut themes,
        &mut extra_user,
        &mut warnings,
    );
    load_user_theme_dir(
        app_dir,
        "app",
        3,
        MAX_USER_CSS_BYTES,
        MAX_USER_THEME_FILES_PER_DIR,
        MAX_USER_THEME_FILES_TOTAL,
        &mut loaded_total,
        &mut themes,
        &mut extra_user,
        &mut warnings,
    );

    extra_user.sort_by(|a, b| a.id.cmp(&b.id));
    themes.extend(extra_user);

    let custom_css = load_custom_css_from(custom_path);
    ThemesOut {
        themes,
        custom_css,
        warnings,
    }
}

#[allow(dead_code)]
pub fn list_themes_with_dir(user_dir: &Path, custom_path: &Path) -> ThemesOut {
    list_themes_with_dirs(user_dir, Path::new(""), custom_path)
}

pub fn list_themes() -> ThemesOut {
    list_themes_with_dirs(&user_themes_dir(), &shared_themes_dir(), &custom_css_path())
}

pub fn load_custom_css_from(path: &Path) -> String {
    if path.as_os_str().is_empty() {
        return String::new();
    }
    let path_str = path.to_string_lossy();
    if is_unc_or_device_path_str(&path_str) || has_ntfs_ads_colon(path) || symlink_targets_unc(path)
    {
        return String::new();
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return String::new();
    };
    if is_symlink_or_reparse_path(path, &meta) || !meta.is_file() {
        return String::new();
    }
    read_verified_capped_css(path, MAX_USER_CSS_BYTES).unwrap_or_default()
}

pub fn load_custom_css() -> String {
    load_custom_css_from(&custom_css_path())
}

fn try_read_theme_in_dir(dir: &Path, tail_levels: usize, clean_id: &str) -> Option<String> {
    if dir.as_os_str().is_empty() || !is_safe_theme_dir_path(dir, tail_levels) {
        return None;
    }
    let dir_meta = std::fs::symlink_metadata(dir).ok()?;
    if is_symlink_or_reparse_path(dir, &dir_meta) || !dir_meta.is_dir() {
        return None;
    }
    let candidate = dir.join(format!("{clean_id}.css"));
    let entry_meta = std::fs::symlink_metadata(&candidate).ok()?;
    if is_symlink_or_reparse_path(&candidate, &entry_meta) || !entry_meta.is_file() {
        return None;
    }
    read_verified_capped_css(&candidate, MAX_USER_CSS_BYTES).ok()
}

pub fn resolve_active_theme_with_dirs(
    id: &str,
    app_dir: &Path,
    shared_dir: &Path,
) -> ResolvedTheme {
    let clean = sanitize_color_theme(id);
    if let Some(css) = try_read_theme_in_dir(app_dir, 3, &clean) {
        return ResolvedTheme {
            id: clean,
            css,
            is_user: true,
        };
    }
    if let Some(css) = try_read_theme_in_dir(shared_dir, 2, &clean) {
        return ResolvedTheme {
            id: clean,
            css,
            is_user: true,
        };
    }
    if let Some((bid, _, css)) = BUILTIN_THEMES.iter().find(|(bid, _, _)| *bid == clean) {
        return ResolvedTheme {
            id: (*bid).to_string(),
            css: (*css).to_string(),
            is_user: false,
        };
    }
    let default_css = BUILTIN_THEMES
        .iter()
        .find(|(bid, _, _)| *bid == "default")
        .map(|(_, _, css)| (*css).to_string())
        .unwrap_or_default();
    ResolvedTheme {
        id: "default".to_string(),
        css: default_css,
        is_user: false,
    }
}

#[allow(dead_code)]
pub fn resolve_active_theme_with_dir(id: &str, user_dir: &Path) -> ResolvedTheme {
    resolve_active_theme_with_dirs(id, user_dir, Path::new(""))
}

pub fn resolve_active_theme(id: &str) -> ResolvedTheme {
    resolve_active_theme_with_dirs(id, &user_themes_dir(), &shared_themes_dir())
}

pub fn build_export_theme_css(active_theme_id: &str) -> (String, String) {
    let resolved = resolve_active_theme(active_theme_id);
    format_exported_theme_css(&resolved.id, &resolved.css)
}

fn strip_css_comments(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
        } else {
            let Some(ch) = input[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn skip_css_comment(bytes: &[u8], i: usize) -> Option<usize> {
    if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
        let mut j = i + 2;
        while j + 1 < bytes.len() {
            if bytes[j] == b'*' && bytes[j + 1] == b'/' {
                return Some(j + 2);
            }
            j += 1;
        }
        Some(bytes.len())
    } else {
        None
    }
}

fn skip_css_string(s: &str, i: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let quote = bytes.get(i).copied()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j += 1;
            if j < bytes.len() {
                let ch = s[j..].chars().next().unwrap();
                j += ch.len_utf8();
            }
            continue;
        }
        if bytes[j] == quote {
            return Some(j + 1);
        }
        let ch = s[j..].chars().next().unwrap();
        j += ch.len_utf8();
    }
    Some(bytes.len())
}

fn find_matching_brace(after_open: &str) -> Option<usize> {
    let bytes = after_open.as_bytes();
    let mut depth = 1usize;
    let mut i = 0;
    while i < bytes.len() {
        if let Some(next) = skip_css_comment(bytes, i) {
            i = next;
            continue;
        }
        if let Some(next) = skip_css_string(after_open, i) {
            i = next;
            continue;
        }
        if bytes[i] == b'{' {
            depth += 1;
            i += 1;
        } else if bytes[i] == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
            i += 1;
        } else {
            let ch = after_open[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
    }
    None
}

/// Extracts the body of the `html[data-theme="light"]` or `html[data-theme="dark"]` block,
/// ignoring CSS comments and quoted strings, with guaranteed O(N) scanning.
pub fn find_theme_block(theme_css: &str, dark: bool) -> Option<&str> {
    let needle = if dark {
        "data-theme=\"dark\""
    } else {
        "data-theme=\"light\""
    };
    let bytes = theme_css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(next) = skip_css_comment(bytes, i) {
            i = next;
            continue;
        }
        if theme_css[i..].starts_with(needle) {
            let mut j = i + needle.len();
            let mut hit_sep = false;
            while j < bytes.len() {
                if let Some(next) = skip_css_comment(bytes, j) {
                    j = next;
                    continue;
                }
                if let Some(next) = skip_css_string(theme_css, j) {
                    j = next;
                    continue;
                }
                if bytes[j] == b'{' {
                    let rest = &theme_css[j + 1..];
                    let close = find_matching_brace(rest)?;
                    return Some(&rest[..close]);
                }
                if bytes[j] == b';' || bytes[j] == b'}' {
                    hit_sep = true;
                    break;
                }
                let ch = theme_css[j..].chars().next().unwrap();
                j += ch.len_utf8();
            }
            if !hit_sep {
                return None;
            }
            i = j + 1;
            continue;
        }
        if let Some(next) = skip_css_string(theme_css, i) {
            i = next;
            continue;
        }
        let ch = theme_css[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    None
}

fn find_css_var_in_block(block: &str, var_name: &str) -> Option<String> {
    let clean = strip_css_comments(block);
    for decl in clean.split(';') {
        if let Some((lhs, rhs)) = decl.split_once(':') {
            if lhs.trim() == var_name {
                let value = rhs.trim();
                if !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let hex = raw.trim().strip_prefix('#')?;
    if !hex.is_ascii() {
        return None;
    }
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some((r, g, b))
    } else if hex.len() == 3 {
        let r1 = u8::from_str_radix(&hex[0..1], 16).ok()?;
        let g1 = u8::from_str_radix(&hex[1..2], 16).ok()?;
        let b1 = u8::from_str_radix(&hex[2..3], 16).ok()?;
        Some((r1 * 17, g1 * 17, b1 * 17))
    } else {
        None
    }
}

fn rgb_to_colorref((r, g, b): (u8, u8, u8)) -> u32 {
    ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

/// Extracts `(bg_rgb, caption_bgr, text_bgr)` from a theme's `light` or `dark` block.
pub fn parse_palette_from_css(css: &str, dark: bool) -> Option<((u8, u8, u8), u32, u32)> {
    let block = find_theme_block(css, dark)?;
    let bg_rgb = find_css_var_in_block(block, "--bg").and_then(|v| parse_hex_rgb(&v))?;
    let caption_rgb = find_css_var_in_block(block, "--bg-toolbar")
        .and_then(|v| parse_hex_rgb(&v))
        .unwrap_or(bg_rgb);
    let text_rgb = find_css_var_in_block(block, "--text").and_then(|v| parse_hex_rgb(&v))?;
    Some((
        bg_rgb,
        rgb_to_colorref(caption_rgb),
        rgb_to_colorref(text_rgb),
    ))
}

fn default_fallback_palette(dark: bool) -> ((u8, u8, u8), u32, u32) {
    if dark {
        ((0, 0, 0), 0x000A0A0A, 0x00F6F3F0)
    } else {
        ((255, 255, 255), 0x00F6F4F3, 0x0028231F)
    }
}

pub fn palette_for_theme_with_dirs(
    id: &str,
    dark: bool,
    app_dir: &Path,
    shared_dir: &Path,
) -> ((u8, u8, u8), u32, u32) {
    let resolved = resolve_active_theme_with_dirs(id, app_dir, shared_dir);
    if let Some(p) = parse_palette_from_css(&resolved.css, dark) {
        return p;
    }
    if resolved.id != "default" {
        if let Some((_, _, css)) = BUILTIN_THEMES.iter().find(|(bid, _, _)| *bid == "default") {
            if let Some(p) = parse_palette_from_css(css, dark) {
                return p;
            }
        }
    }
    default_fallback_palette(dark)
}

#[allow(dead_code)]
pub fn palette_for_theme_with_dir(
    id: &str,
    dark: bool,
    user_dir: &Path,
) -> ((u8, u8, u8), u32, u32) {
    palette_for_theme_with_dirs(id, dark, user_dir, Path::new(""))
}

pub fn palette_for_theme(id: &str, dark: bool) -> ((u8, u8, u8), u32, u32) {
    palette_for_theme_with_dirs(id, dark, &user_themes_dir(), &shared_themes_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "caelbit-themes-test-{}-{}",
            label,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn all_twelve_builtin_themes_embedded_with_default_first() {
        assert_eq!(BUILTIN_THEMES.len(), 12);
        assert_eq!(BUILTIN_THEMES[0].0, "default");
        for (id, name, css) in BUILTIN_THEMES {
            assert!(!name.is_empty(), "empty name for {id}");
            assert!(
                parse_palette_from_css(css, false).is_some(),
                "light palette failed for {id}"
            );
            assert!(
                parse_palette_from_css(css, true).is_some(),
                "dark palette failed for {id}"
            );
        }
    }

    #[test]
    fn dynamic_palette_matches_default_and_high_contrast_exact_quadrants() {
        let empty = temp_dir("empty-palette");
        assert_eq!(
            palette_for_theme_with_dir("default", false, &empty),
            ((255, 255, 255), 0x00F6F4F3, 0x0028231F)
        );
        assert_eq!(
            palette_for_theme_with_dir("default", true, &empty),
            ((0, 0, 0), 0x000A0A0A, 0x00F6F3F0)
        );
        assert_eq!(
            palette_for_theme_with_dir("high-contrast", false, &empty),
            ((255, 255, 255), 0x00F4F1EE, 0x00000000)
        );
        assert_eq!(
            palette_for_theme_with_dir("high-contrast", true, &empty),
            ((0, 0, 0), 0x00080605, 0x00FFFFFF)
        );
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn user_theme_discovery_strips_bidi_and_enforces_size_cap() {
        let dir = temp_dir("user-discovery");
        let custom_path = dir.join("custom.css");
        std::fs::write(&custom_path, "body { --x: 1; }").unwrap();

        let themes_dir = dir.join("themes");
        std::fs::create_dir_all(&themes_dir).unwrap();
        let good_css = "/* @name: Ocean \u{202E}Blue\u{2066} */\nhtml[data-theme=\"light\"] { --bg: #fafcff; --bg-toolbar: #eef3fa; --text: #102030; }\nhtml[data-theme=\"dark\"] { --bg: #050a10; --bg-toolbar: #0b131d; --text: #e8f0f8; }\n";
        std::fs::write(themes_dir.join("ocean-blue.css"), good_css).unwrap();

        // Invalid filename slug (dot inside stem) must be skipped.
        std::fs::write(themes_dir.join("bad.name.css"), good_css).unwrap();

        // Oversized (> 2 MB) theme must be skipped.
        let big = " ".repeat(MAX_USER_CSS_BYTES + 16);
        std::fs::write(themes_dir.join("too-big.css"), big).unwrap();

        let out = list_themes_with_dir(&themes_dir, &custom_path);
        assert_eq!(out.custom_css, "body { --x: 1; }");
        let ocean = out
            .themes
            .iter()
            .find(|t| t.id == "ocean-blue")
            .expect("ocean-blue discovered");
        assert!(ocean.is_user);
        assert_eq!(ocean.name, "Ocean Blue");
        assert!(ocean.css.is_some());
        assert!(!out.themes.iter().any(|t| t.id == "too-big"));
        assert!(!out.themes.iter().any(|t| t.id.contains("bad")));

        assert_eq!(
            palette_for_theme_with_dir("ocean-blue", false, &themes_dir),
            ((0xFA, 0xFC, 0xFF), 0x00FAF3EE, 0x00302010)
        );
        let fallback = resolve_active_theme_with_dir("../evil", &themes_dir);
        assert_eq!(fallback.id, "default");
        assert!(!fallback.is_user);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn user_theme_rejects_symlinks() {
        let dir = temp_dir("symlink");
        let themes_dir = dir.join("themes");
        std::fs::create_dir_all(&themes_dir).unwrap();
        let target = dir.join("real.css");
        std::fs::write(
            &target,
            "html[data-theme=\"light\"] { --bg: #ffffff; --bg-toolbar: #eeeeee; --text: #000000; }",
        )
        .unwrap();
        std::os::unix::fs::symlink(&target, themes_dir.join("linked.css")).unwrap();

        let out = list_themes_with_dir(&themes_dir, &dir.join("custom.css"));
        assert!(!out.themes.iter().any(|t| t.id == "linked"));
        let resolved = resolve_active_theme_with_dir("linked", &themes_dir);
        assert_eq!(resolved.id, "default");
        assert!(!resolved.is_user);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_theme_block_ignores_strings_and_comments() {
        let css = r#"
        /* html[data-theme="dark"] { --bg: #ff0000; } */
        .note::before { content: "html[data-theme=\"dark\"] { --bg: #00ff00; }"; }
        html[data-theme="dark"] {
          /* --bg: #111111; */
          --bg: #123456;
          --bg-toolbar: #234567;
          --text: #abcdef;
        }
        "#;
        assert_eq!(
            parse_palette_from_css(css, true),
            Some(((0x12, 0x34, 0x56), 0x00674523, 0x00EFCDAB))
        );
    }

    #[test]
    fn find_theme_block_is_linear_on_pathological_1mb_input() {
        use std::time::{Duration, Instant};

        let unit = "html[data-theme=\"dark\"];";
        let repeats = (1024 * 1024) / unit.len();
        let mut big_semicolons = unit.repeat(repeats);
        big_semicolons.push_str("html[data-theme=\"dark\"] { --bg: #123456; --text: #ffffff; }");

        let t0 = Instant::now();
        assert_eq!(
            parse_palette_from_css(&big_semicolons, true).map(|p| p.0),
            Some((0x12, 0x34, 0x56))
        );
        assert!(
            t0.elapsed() < Duration::from_secs(1),
            "semicolon-separated pathological CSS took {:?}",
            t0.elapsed()
        );

        let no_brace_unit = "html[data-theme=\"dark\"] ";
        let mut big_no_brace = no_brace_unit.repeat((1024 * 1024) / no_brace_unit.len());
        big_no_brace.push_str("/* unclosed comment");

        let t1 = Instant::now();
        assert_eq!(find_theme_block(&big_no_brace, true), None);
        assert!(
            t1.elapsed() < Duration::from_secs(1),
            "no-brace pathological CSS took {:?}",
            t1.elapsed()
        );
    }

    #[test]
    fn dual_dir_precedence_warnings_caps_and_export_roundtrip() {
        let root = temp_dir("dual-dir");
        let shared = root.join("Cael").join("themes");
        let app = root.join("Cael").join("CaelBit").join("themes");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::create_dir_all(&app).unwrap();

        let shared_css = "/* @name: Shared Duo */\nhtml[data-theme=\"light\"] { --bg: #111111; --bg-toolbar: #121212; --text: #fefefe; }\n";
        let app_css = "/* @name: App \u{202E}Duo */\nhtml[data-theme=\"light\"] { --bg: #222222; --bg-toolbar: #232323; --text: #ffffff; }\n";
        std::fs::write(shared.join("duo.css"), shared_css).unwrap();
        std::fs::write(app.join("duo.css"), app_css).unwrap();
        std::fs::write(shared.join("README.md"), "ignored").unwrap();
        std::fs::write(shared.join("desktop.ini"), "ignored").unwrap();
        std::fs::write(shared.join("bad\u{202E}file.txt"), "nope").unwrap();

        let out = list_themes_with_dirs(&app, &shared, &root.join("missing-custom.css"));
        let duo = out.themes.iter().find(|t| t.id == "duo").unwrap();
        assert_eq!(duo.name, "App Duo");
        assert!(duo.is_user);
        assert_eq!(
            palette_for_theme_with_dirs("duo", false, &app, &shared),
            ((0x22, 0x22, 0x22), 0x00232323, 0x00FFFFFF)
        );
        assert!(!out.warnings.is_empty());
        assert!(out.warnings.iter().all(|w| {
            !w.file.contains("README.md")
                && !w.file.contains("desktop.ini")
                && !w.file.contains('\u{202E}')
                && !w.file.contains('\\')
                && !w.file.contains("caelbit-themes-test-")
        }));

        // Verify per-dir cap (32) and warning cap (32).
        let cap_dir = temp_dir("cap-dir");
        let cap_themes = cap_dir.join("Cael").join("CaelBit").join("themes");
        std::fs::create_dir_all(&cap_themes).unwrap();
        for i in 0..35 {
            std::fs::write(
                cap_themes.join(format!("t-{i:02}.css")),
                "html[data-theme=\"light\"] { --bg: #ffffff; }\n",
            )
            .unwrap();
        }
        let cap_out = list_themes_with_dirs(&cap_themes, Path::new(""), &cap_dir.join("none.css"));
        let user_count = cap_out.themes.iter().filter(|t| t.is_user).count();
        assert_eq!(user_count, MAX_USER_THEME_FILES_PER_DIR);
        assert!(!cap_out.warnings.is_empty());
        assert!(cap_out.warnings.len() <= MAX_USER_THEME_WARNINGS);

        // Verify export formatting and atomic write roundtrip.
        let (suggested, exported) = build_export_theme_css("nord");
        assert_eq!(suggested, "nord-custom.css");
        let export_path = app.join(&suggested);
        cael_core::themes::write_exported_theme_atomic(&export_path, &exported).unwrap();
        let reloaded = list_themes_with_dirs(&app, &shared, &root.join("missing-custom.css"));
        let nord_custom = reloaded
            .themes
            .iter()
            .find(|t| t.id == "nord-custom")
            .expect("exported theme loaded");
        assert!(nord_custom.is_user);
        assert!(nord_custom.name.contains("(Custom)"));

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&cap_dir);
    }
}
