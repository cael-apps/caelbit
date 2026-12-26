use std::path::{Path, PathBuf};

fn parse_theme_display_name(id: &str, css: &str) -> String {
    for line in css.lines().take(5) {
        let trimmed = line.trim();
        if let Some(inner) = trimmed
            .strip_prefix("/*")
            .and_then(|s| s.strip_suffix("*/"))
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
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next()
                .map(|f| f.to_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn generate_builtin_themes(manifest_dir: &Path, out_dir: &Path) {
    let themes_dir = manifest_dir.join("ui").join("themes");
    println!("cargo:rerun-if-changed={}", themes_dir.display());
    let mut entries = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(&themes_dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if !path.is_file()
                || !path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("css"))
            {
                continue;
            }
            println!("cargo:rerun-if-changed={}", path.display());
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let id: String = stem
                .to_ascii_lowercase()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if id.is_empty() || id.len() > 64 {
                continue;
            }
            let css = std::fs::read_to_string(&path).unwrap_or_default();
            let name = parse_theme_display_name(&id, &css);
            entries.push((id, name, css));
        }
    }
    entries.sort_by(|a, b| match (a.0 == "default", b.0 == "default") {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.0.cmp(&b.0),
    });
    let mut out = String::from("pub const BUILTIN_THEMES: &[(&str, &str, &str)] = &[\n");
    for (id, name, css) in &entries {
        out.push_str(&format!("    ({id:?}, {name:?}, {css:?}),\n"));
    }
    out.push_str("];\n");
    std::fs::write(out_dir.join("builtin_themes.rs"), out).expect("write builtin_themes.rs");
}

fn main() {
    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    generate_builtin_themes(&manifest_dir, &out_dir);
    tauri_build::build()
}
