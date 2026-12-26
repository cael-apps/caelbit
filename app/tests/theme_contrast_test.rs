//! Standalone, zero-dependency (`std`-only) WCAG 2.1 AA theme integrity test
//! for CaelBit (`app/ui/themes/` and `app/ui/app.css`).

use std::fs;
use std::path::{Path, PathBuf};

/// Canonical 27 CSS custom properties required in both `light` and `dark` blocks.
pub const REQUIRED_VARS: &[&str] = &[
    "--bg",
    "--bg-elevated",
    "--bg-toolbar",
    "--bg-hover",
    "--bg-active",
    "--text",
    "--text-muted",
    "--border",
    "--border-muted",
    "--accent",
    "--accent-fg",
    "--code-bg",
    "--inline-code-bg",
    "--quote-border",
    "--table-alt",
    "--shadow",
    "--find-bg",
    "--find-active-bg",
    "--find-active-fg",
    "--alert-note",
    "--alert-tip",
    "--alert-important",
    "--alert-warning",
    "--alert-caution",
    "--scrollbar-track",
    "--scrollbar-thumb",
    "--scrollbar-thumb-hover",
];

/// Parses a 3-digit or 6-digit ASCII hex color (`#rgb` or `#rrggbb`) into `(r, g, b)`.
pub fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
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

/// Converts a hex color into a Windows Win32 `COLORREF` (`0x00BBGGRR`).
pub fn parse_hex_colorref(raw: &str) -> Option<u32> {
    let (r, g, b) = parse_hex_rgb(raw)?;
    Some(((b as u32) << 16) | ((g as u32) << 8) | (r as u32))
}

/// Replaces CSS `/* ... */` comments with spaces for clean declaration scanning.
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
            if i + 1 < bytes.len() {
                i += 2;
            } else {
                i = bytes.len();
            }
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

/// Extracts the body of the `html[data-theme="light"]` or `html[data-theme="dark"]` block.
/// Ignores occurrences inside CSS comments.
pub fn find_theme_block(theme_css: &str, dark: bool) -> Option<&str> {
    let needle = if dark {
        "data-theme=\"dark\""
    } else {
        "data-theme=\"light\""
    };
    let bytes = theme_css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if theme_css[i..].starts_with(needle) {
            let after = &theme_css[i..];
            let open = after.find('{')?;
            let rest = &after[open + 1..];
            let close = find_matching_brace(rest)?;
            return Some(&rest[..close]);
        }
        let ch = theme_css[i..].chars().next()?;
        i += ch.len_utf8();
    }
    None
}

fn find_matching_brace(after_open: &str) -> Option<usize> {
    let bytes = after_open.as_bytes();
    let mut depth = 1usize;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'{' {
            depth += 1;
        } else if bytes[i] == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// Finds the value of a CSS custom property (`--name`) inside a declaration block,
/// ignoring CSS comments.
pub fn find_css_var_in_block(block: &str, var_name: &str) -> Option<String> {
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

/// Computes WCAG 2.1 relative luminance for an sRGB color.
pub fn srgb_luminance((r, g, b): (u8, u8, u8)) -> f64 {
    let channel = |v: u8| {
        let c = v as f64 / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

/// Computes WCAG 2.1 contrast ratio (`1.0` to `21.0`) between two sRGB colors.
pub fn wcag_contrast_ratio(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let l1 = srgb_luminance(a);
    let l2 = srgb_luminance(b);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// Parses `/* @name: Display Name */` from the first 5 lines of a theme file.
pub fn parse_theme_display_name(id: &str, css: &str) -> String {
    for line in css.lines().take(5) {
        let trimmed = line.trim();
        if let Some(inner) = trimmed
            .strip_prefix("/*")
            .and_then(|rest| rest.strip_suffix("*/"))
        {
            if let Some(name) = inner.trim().strip_prefix("@name:") {
                let name = name.trim();
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
    }
    id.split(['-', '_'])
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
        .join(" ")
}

fn extract_titlebar_colors(css: &str, dark: bool) -> (Option<u32>, Option<u32>) {
    let Some(block) = find_theme_block(css, dark) else {
        return (None, None);
    };
    let bg = find_css_var_in_block(block, "--bg-toolbar")
        .or_else(|| find_css_var_in_block(block, "--bg"))
        .and_then(|v| parse_hex_colorref(&v));
    let fg = find_css_var_in_block(block, "--text").and_then(|v| parse_hex_colorref(&v));
    (bg, fg)
}

/// Validates a single theme CSS document against the CaelApps 27-token contract
/// and WCAG 2.1 AA (`>= 4.5:1`) contrast requirements in both Light and Dark modes.
pub fn validate_theme_css(id: &str, name: &str, css: &str) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err("theme id is empty".to_string());
    }
    if name.trim().is_empty() {
        return Err(format!("empty name for theme {id}"));
    }

    let stripped = strip_css_comments(css);
    let mut depth = 0i32;
    let mut blocks = 0usize;
    for ch in stripped.chars() {
        if ch == '{' {
            depth += 1;
            blocks += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth < 0 {
                return Err(format!("unbalanced closing brace in theme {id}"));
            }
        }
    }
    if depth != 0 {
        return Err(format!("unbalanced braces in theme {id}"));
    }
    if blocks < 2 {
        return Err(format!("expected light and dark blocks in theme {id}"));
    }

    let light_block =
        find_theme_block(css, false).ok_or_else(|| format!("theme {id} missing light block"))?;
    let dark_block =
        find_theme_block(css, true).ok_or_else(|| format!("theme {id} missing dark block"))?;

    for var in REQUIRED_VARS {
        if find_css_var_in_block(light_block, var).is_none() {
            return Err(format!("theme {id} light block missing {var}"));
        }
        if find_css_var_in_block(dark_block, var).is_none() {
            return Err(format!("theme {id} dark block missing {var}"));
        }
    }

    let (l_bg, l_fg) = extract_titlebar_colors(css, false);
    if l_bg.is_none() || l_fg.is_none() {
        return Err(format!("theme {id} light titlebar colors invalid"));
    }
    let (d_bg, d_fg) = extract_titlebar_colors(css, true);
    if d_bg.is_none() || d_fg.is_none() {
        return Err(format!("theme {id} dark titlebar colors invalid"));
    }

    for (mode, block) in [("light", light_block), ("dark", dark_block)] {
        let hex = |var: &str| -> Result<(u8, u8, u8), String> {
            let raw = find_css_var_in_block(block, var)
                .ok_or_else(|| format!("theme {id} {mode} missing {var}"))?;
            parse_hex_rgb(&raw).ok_or_else(|| format!("theme {id} {mode} invalid hex {var}={raw}"))
        };

        let bg = hex("--bg")?;
        let bg_elev = hex("--bg-elevated")?;
        let bg_tb = hex("--bg-toolbar")?;
        let text = hex("--text")?;
        let muted = hex("--text-muted")?;
        let accent = hex("--accent")?;
        let accent_fg = hex("--accent-fg")?;
        let alert_tip = hex("--alert-tip")?;
        let alert_warn = hex("--alert-warning")?;
        let alert_caution = hex("--alert-caution")?;

        for (label, fg_c, bg_c) in [
            ("text/bg", text, bg),
            ("text/bg-toolbar", text, bg_tb),
            ("text-muted/bg", muted, bg),
            ("text-muted/bg-elevated", muted, bg_elev),
            ("text-muted/bg-toolbar", muted, bg_tb),
            ("accent/bg", accent, bg),
            ("accent-fg/accent", accent_fg, accent),
            ("alert-warning/bg-toolbar", alert_warn, bg_tb),
            ("alert-tip/bg-elevated", alert_tip, bg_elev),
            ("alert-caution/bg-elevated", alert_caution, bg_elev),
        ] {
            let ratio = wcag_contrast_ratio(fg_c, bg_c);
            if ratio < 4.5 {
                return Err(format!(
                    "theme {id} {mode} {label} contrast {ratio:.2}:1 is below WCAG AA 4.5:1"
                ));
            }
        }

        if id == "high-contrast" {
            let find_bg = hex("--find-bg")?;
            let find_ratio = wcag_contrast_ratio(text, find_bg);
            if find_ratio < 4.5 {
                return Err(format!(
                    "high-contrast {mode} text/find-bg contrast {find_ratio:.2}:1 is below WCAG AA 4.5:1"
                ));
            }
        }
    }

    Ok(())
}

/// Validates every `*.css` file in `dir`, ensuring at least one theme exists
/// and that `default.css` is present.
pub fn validate_themes_dir(dir: &Path) -> Result<usize, Vec<String>> {
    let entries = fs::read_dir(dir)
        .map_err(|e| vec![format!("failed to read themes dir {}: {e}", dir.display())])?;

    let mut paths = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_css = path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("css"));
        if is_css {
            paths.push(path);
        }
    }
    paths.sort();

    if paths.is_empty() {
        return Err(vec![format!(
            "no .css theme files found in {}",
            dir.display()
        )]);
    }

    let mut errors = Vec::new();
    let mut saw_default = false;
    let mut count = 0usize;

    for path in paths {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let id: String = stem
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if id == "default" {
            saw_default = true;
        }
        let css = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                errors.push(format!("failed to read {}: {e}", path.display()));
                continue;
            }
        };
        let name = parse_theme_display_name(&id, &css);
        if let Err(err) = validate_theme_css(&id, &name, &css) {
            errors.push(err);
        } else {
            count += 1;
        }
    }

    if !saw_default {
        errors.push("required default.css theme is missing".to_string());
    }

    if errors.is_empty() {
        Ok(count)
    } else {
        Err(errors)
    }
}

/// Finds hardcoded `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA` (or URL-encoded `%23...`)
/// hex color literals inside CSS declaration values, ignoring CSS comments and ID selectors.
pub fn find_hex_color_literals(css: &str) -> Vec<String> {
    let clean = strip_css_comments(css);
    let bytes = clean.as_bytes();
    let mut hits = Vec::new();
    let mut rule_blocks: Vec<bool> = Vec::new();
    let mut prelude_start = 0usize;
    let mut paren_depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut in_value = false;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = Some(b),
                b'(' => paren_depth += 1,
                b')' => paren_depth = paren_depth.saturating_sub(1),
                b'{' if paren_depth == 0 => {
                    let prelude = clean[prelude_start..i].trim_start();
                    let lower = prelude.to_ascii_lowercase();
                    let nested_rules = lower.starts_with("@media")
                        || lower.starts_with("@supports")
                        || lower.starts_with("@keyframes")
                        || lower.starts_with("@-webkit-keyframes")
                        || lower.starts_with("@layer")
                        || lower.starts_with("@container")
                        || lower.starts_with("@document")
                        || lower.starts_with("@scope");
                    rule_blocks.push(nested_rules);
                    in_value = false;
                    prelude_start = i + 1;
                }
                b'}' if paren_depth == 0 => {
                    rule_blocks.pop();
                    in_value = false;
                    prelude_start = i + 1;
                }
                b';' if paren_depth == 0 => {
                    in_value = false;
                    prelude_start = i + 1;
                }
                b':' if paren_depth == 0 && rule_blocks.last().copied() == Some(false) => {
                    in_value = true;
                }
                _ => {}
            }
        }

        let in_decl_block = rule_blocks.last().copied() == Some(false);
        if in_decl_block && in_value {
            let prefix_len = if b == b'#' {
                Some(1)
            } else if b == b'%'
                && i + 2 < bytes.len()
                && bytes[i + 1] == b'2'
                && bytes[i + 2] == b'3'
            {
                Some(3)
            } else {
                None
            };
            if let Some((tok, next_i)) = prefix_len.and_then(|plen| scan_hex_token(&clean, i, plen))
            {
                hits.push(tok);
                i = next_i;
                continue;
            }
        }

        i += 1;
    }

    hits
}

fn scan_hex_token(clean: &str, start: usize, prefix_len: usize) -> Option<(String, usize)> {
    let bytes = clean.as_bytes();
    let mut end = start + prefix_len;
    while end < bytes.len()
        && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'-')
    {
        end += 1;
    }
    let hex = &clean[start + prefix_len..end];
    if matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        Some((clean[start..end].to_string(), end))
    } else {
        None
    }
}

fn manifest_dir() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .or_else(|| option_env!("CARGO_MANIFEST_DIR").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_valid_theme() -> String {
        r##"/* @name: Sample */
html[data-theme="light"] {
  color-scheme: light;
  --bg: #ffffff;
  --bg-elevated: #f6f8fa;
  --bg-toolbar: #f3f4f6;
  --bg-hover: #eaeef2;
  --bg-active: #ddf4ff;
  --text: #1f2328;
  --text-muted: #59636e;
  --border: #d0d7de;
  --border-muted: #e5e8eb;
  --accent: #0969da;
  --accent-fg: #ffffff;
  --code-bg: #f6f8fa;
  --inline-code-bg: rgba(175, 184, 193, 0.2);
  --quote-border: #d0d7de;
  --table-alt: #f6f8fa;
  --shadow: 0 8px 24px rgba(0, 0, 0, 0.15);
  --find-bg: #fff8c5;
  --find-active-bg: #ff9632;
  --find-active-fg: #1f2328;
  --alert-note: #0969da;
  --alert-tip: #1a7f37;
  --alert-important: #8250df;
  --alert-warning: #956400;
  --alert-caution: #cf222e;
  --scrollbar-track: #f6f8fa;
  --scrollbar-thumb: #c5cdd6;
  --scrollbar-thumb-hover: #9aa5b1;
}
html[data-theme="dark"] {
  color-scheme: dark;
  --bg: #000000;
  --bg-elevated: #0b0d10;
  --bg-toolbar: #0a0a0a;
  --bg-hover: #1a1e24;
  --bg-active: rgba(56, 139, 253, 0.22);
  --text: #f0f3f6;
  --text-muted: #939ca6;
  --border: #262b33;
  --border-muted: #1a1e24;
  --accent: #58a6ff;
  --accent-fg: #000000;
  --code-bg: #0d1015;
  --inline-code-bg: rgba(139, 148, 158, 0.24);
  --quote-border: #30363d;
  --table-alt: #0a0c10;
  --shadow: 0 8px 28px rgba(0, 0, 0, 0.75);
  --find-bg: rgba(210, 153, 34, 0.35);
  --find-active-bg: #d29922;
  --find-active-fg: #000000;
  --alert-note: #2f81f7;
  --alert-tip: #3fb950;
  --alert-important: #a371f7;
  --alert-warning: #d29922;
  --alert-caution: #f85149;
  --scrollbar-track: #0a0a0a;
  --scrollbar-thumb: #2b313a;
  --scrollbar-thumb-hover: #444d5a;
}
"##
        .to_string()
    }

    #[test]
    fn test_themes_dir_passes_wcag_aa() {
        let dir = std::env::var_os("CAEL_THEMES_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| manifest_dir().join("ui").join("themes"));
        match validate_themes_dir(&dir) {
            Ok(count) => {
                assert_eq!(
                    count,
                    12,
                    "expected all 12 canonical themes in {}",
                    dir.display()
                );
                assert!(dir.join("default.css").is_file(), "missing default.css");
                assert!(
                    dir.join("high-contrast.css").is_file(),
                    "missing high-contrast.css"
                );
                println!(
                    "Validated {count} themes in {} (WCAG 2.1 AA pass)",
                    dir.display()
                );
            }
            Err(errors) => panic!(
                "theme validation failed for {}:\n{}",
                dir.display(),
                errors.join("\n")
            ),
        }
    }

    #[test]
    fn test_app_css_has_no_hardcoded_hex_colors() {
        let app_css_path = manifest_dir().join("ui").join("app.css");
        let css = fs::read_to_string(&app_css_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", app_css_path.display()));
        let hits = find_hex_color_literals(&css);
        assert!(
            hits.is_empty(),
            "{} contains hardcoded hex color literals: {:?}",
            app_css_path.display(),
            hits
        );
    }

    #[test]
    fn test_chrome_css_has_no_hardcoded_hex_colors() {
        let chrome_css_path = manifest_dir().join("ui").join("chrome.css");
        let css = fs::read_to_string(&chrome_css_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", chrome_css_path.display()));
        let hits = find_hex_color_literals(&css);
        assert!(
            hits.is_empty(),
            "{} contains hardcoded hex color literals: {:?}",
            chrome_css_path.display(),
            hits
        );
    }

    #[test]
    fn test_hex_literal_scanner_catches_hostile_inputs() {
        let sample = r##"
        /* #ffffff in a comment is ignored */
        #cafe { color: var(--text); }
        .utf8-ok::before { content: "▾"; color: var(--text-muted); }
        .bad1 { color: #fff; background: #1c1915; border-color: #12345678; }
        .bad2 { background: url("data:image/svg+xml,%3Cpath fill='%23a89c86'/%3E"); }
        @media (forced-colors: active) { .bad3 { color: #abcd; } }
        "##;
        assert_eq!(
            find_hex_color_literals(sample),
            vec!["#fff", "#1c1915", "#12345678", "%23a89c86", "#abcd"]
        );
    }

    #[test]
    fn test_rejects_low_contrast() {
        let css = sample_valid_theme().replace("--text: #1f2328;", "--text: #d0d0d0;");
        let err = validate_theme_css("low", "Low", &css).unwrap_err();
        assert!(err.contains("WCAG AA 4.5:1"), "unexpected error: {err}");

        let hc_bad = sample_valid_theme().replace("--find-bg: #fff8c5;", "--find-bg: #222222;");
        let hc_err = validate_theme_css("high-contrast", "High Contrast", &hc_bad).unwrap_err();
        assert!(
            hc_err.contains("text/find-bg"),
            "unexpected error: {hc_err}"
        );
    }

    #[test]
    fn test_rejects_missing_var() {
        let css = sample_valid_theme().replace("  --quote-border: #d0d7de;\n", "");
        let err = validate_theme_css("missing", "Missing", &css).unwrap_err();
        assert!(err.contains("--quote-border"), "unexpected error: {err}");
    }

    #[test]
    fn test_rejects_unbalanced_braces() {
        let css = format!("{}\n}}", sample_valid_theme());
        let err = validate_theme_css("braces", "Braces", &css).unwrap_err();
        assert!(err.contains("brace"), "unexpected error: {err}");
    }

    #[test]
    fn test_rejects_missing_dark_block() {
        let full = sample_valid_theme();
        let dark_start = full.find("html[data-theme=\"dark\"]").unwrap();
        let light_only = format!("{} /* dummy {{}} */", &full[..dark_start]);
        let err = validate_theme_css("nodark", "No Dark", &light_only).unwrap_err();
        assert!(
            err.contains("expected light and dark blocks") || err.contains("missing dark block"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_rejects_invalid_hex() {
        let css = sample_valid_theme().replace("--accent: #0969da;", "--accent: rgb(9,105,218);");
        let err = validate_theme_css("badhex", "Bad Hex", &css).unwrap_err();
        assert!(err.contains("invalid hex"), "unexpected error: {err}");
    }
}
