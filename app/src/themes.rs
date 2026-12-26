//! Built-in 12-theme embedding, verified user custom theme & `custom.css` loading,
//! and dynamic OS titlebar/background palette extraction.

use caelbit_app::state::sanitize_color_theme;
use caelbit_core::util::open_verified_local_file;
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/builtin_themes.rs"));

pub const MAX_USER_CSS_BYTES: usize = 2 * 1024 * 1024;
const MAX_DISPLAY_NAME_CHARS: usize = 64;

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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTheme {
    pub id: String,
    pub css: String,
    pub is_user: bool,
}

pub fn user_themes_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    #[cfg(target_os = "windows")]
    {
        base.join("Cael").join("CaelBit").join("themes")
    }
    #[cfg(not(target_os = "windows"))]
    {
        base.join("cael").join("caelbit").join("themes")
    }
}

pub fn custom_css_path() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    #[cfg(target_os = "windows")]
    {
        base.join("Cael").join("CaelBit").join("custom.css")
    }
    #[cfg(not(target_os = "windows"))]
    {
        base.join("cael").join("caelbit").join("custom.css")
    }
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{061C}'
    )
}

pub fn sanitize_display_name(raw: &str) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut last_space = false;
    for ch in raw.chars() {
        if is_bidi_control(ch) || ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            if last_space || out.is_empty() {
                continue;
            }
            last_space = true;
            if count >= MAX_DISPLAY_NAME_CHARS {
                break;
            }
            out.push(' ');
            count += 1;
        } else {
            last_space = false;
            if count >= MAX_DISPLAY_NAME_CHARS {
                break;
            }
            out.push(ch);
            count += 1;
        }
    }
    out.trim_end().to_string()
}

pub fn parse_theme_display_name(id: &str, css: &str) -> String {
    for line in css.lines().take(5) {
        let trimmed = line.trim();
        if let Some(inner) = trimmed
            .strip_prefix("/*")
            .and_then(|rest| rest.strip_suffix("*/"))
        {
            if let Some(name) = inner.trim().strip_prefix("@name:") {
                let clean = sanitize_display_name(name);
                if !clean.is_empty() {
                    return clean;
                }
            }
        }
    }
    let derived = id
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = first.to_uppercase().to_string();
                    out.push_str(chars.as_str());
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let clean = sanitize_display_name(&derived);
    if clean.is_empty() {
        id.to_string()
    } else {
        clean
    }
}

fn read_verified_capped_css(path: &Path, max_bytes: usize) -> Option<String> {
    let file = open_verified_local_file(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let cap = (max_bytes as u64).saturating_add(1);
    file.take(cap).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() > max_bytes {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn valid_slug_from_stem(stem: &str) -> Option<String> {
    let trimmed = stem.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    if trimmed
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        Some(trimmed)
    } else {
        None
    }
}

pub fn list_themes_with_dir(user_dir: &Path, custom_path: &Path) -> ThemesOut {
    let mut themes: Vec<ThemeInfoOut> = BUILTIN_THEMES
        .iter()
        .map(|(id, name, _)| ThemeInfoOut {
            id: (*id).to_string(),
            name: (*name).to_string(),
            is_user: false,
            css: None,
        })
        .collect();

    let mut extra_user: Vec<ThemeInfoOut> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(user_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_css = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("css"));
            if !is_css {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(id) = valid_slug_from_stem(stem) else {
                continue;
            };
            let Some(css) = read_verified_capped_css(&path, MAX_USER_CSS_BYTES) else {
                continue;
            };
            let name = parse_theme_display_name(&id, &css);
            if let Some(existing) = themes.iter_mut().find(|t| t.id == id) {
                existing.name = name;
                existing.is_user = true;
                existing.css = Some(css);
            } else if !extra_user.iter().any(|t| t.id == id) {
                extra_user.push(ThemeInfoOut {
                    id,
                    name,
                    is_user: true,
                    css: Some(css),
                });
            }
        }
    }

    extra_user.sort_by(|a, b| a.id.cmp(&b.id));
    themes.extend(extra_user);

    let custom_css = load_custom_css_from(custom_path);
    ThemesOut { themes, custom_css }
}

pub fn list_themes() -> ThemesOut {
    list_themes_with_dir(&user_themes_dir(), &custom_css_path())
}

pub fn load_custom_css_from(path: &Path) -> String {
    read_verified_capped_css(path, MAX_USER_CSS_BYTES).unwrap_or_default()
}

pub fn load_custom_css() -> String {
    load_custom_css_from(&custom_css_path())
}

pub fn resolve_active_theme_with_dir(id: &str, user_dir: &Path) -> ResolvedTheme {
    let clean = sanitize_color_theme(id);
    let user_file = user_dir.join(format!("{clean}.css"));
    if let Some(css) = read_verified_capped_css(&user_file, MAX_USER_CSS_BYTES) {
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

pub fn resolve_active_theme(id: &str) -> ResolvedTheme {
    resolve_active_theme_with_dir(id, &user_themes_dir())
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

pub fn palette_for_theme_with_dir(
    id: &str,
    dark: bool,
    user_dir: &Path,
) -> ((u8, u8, u8), u32, u32) {
    let resolved = resolve_active_theme_with_dir(id, user_dir);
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

pub fn palette_for_theme(id: &str, dark: bool) -> ((u8, u8, u8), u32, u32) {
    palette_for_theme_with_dir(id, dark, &user_themes_dir())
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
}
