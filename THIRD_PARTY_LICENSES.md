# Third-Party Licenses & Notices

CaelBit uses pure vanilla HTML, CSS, and JavaScript (`app/ui/`) with zero embedded JavaScript frameworks, zero Node.js runtime, and zero npm runtime dependencies. The application binaries are built on the open-source Rust crates listed below.

## Rust Crates (`Cargo.toml` / `Cargo.lock`)

| Crate | Version | License | Purpose |
| --- | --- | --- | --- |
| `tauri` / `tauri-build` / `tauri-plugin-dialog` | `2.12.5` / `2.7.4` / `2.8.4` | Apache-2.0 OR MIT | Desktop window shell, IPC, and native file dialogs |
| `wry` / `tao` | `0.57.1` / `0.37.2` | Apache-2.0 OR MIT (`tao`: Apache-2.0) | Native windowing and WebView2 / WebKitGTK embedding |
| `webview2-com` | `0.39.1` | MIT | Windows Edge WebView2 COM runtime configuration |
| `windows` / `windows-sys` | `0.62.2` / `0.59.0` | MIT OR Apache-2.0 | Win32 memory, process, hotkey, DWM, registry, and filesystem APIs |
| `anyhow` | `1.0.104` | MIT OR Apache-2.0 | Application error propagation |
| `serde` / `serde_json` | `1.0.229` / `1.0.157` | MIT OR Apache-2.0 | Settings and IPC JSON serialization |
| `toml` | `0.8.23` | MIT OR Apache-2.0 | Table file (`.toml`) parsing and serialization |
| `rayon` | `1.12.0` | MIT OR Apache-2.0 | Parallel memory scanning |
| `memchr` | `2.8.3` | Unlicense OR MIT | Fast byte-pattern scanning |
| `roxmltree` | `0.20.0` | MIT OR Apache-2.0 | Cheat Engine `.CT` XML parsing |
| `rhai` | `1.27.0` | MIT OR Apache-2.0 | Sandboxed extension scripting engine |
| `tempfile` | `3.27.0` | MIT OR Apache-2.0 | Atomic write temp files and test directories |
| `zip` | `9.8.2` | MIT | Pure-Rust one-file table `.zip` archive support |
| `flate2` | `1.1.11` | MIT OR Apache-2.0 | Deflate compression/decompression for `.zip` tables |
| `pulldown-cmark` | `0.13.6` | MIT | Table and extension Markdown readme parsing |
| `sha2` | `0.10.9` | MIT OR Apache-2.0 | Extension script fingerprinting |
| `tiny_http` | `0.12.0` | MIT OR Apache-2.0 | Localhost-only MCP HTTP server |
| `getrandom` | `0.3.4` | MIT OR Apache-2.0 | OS CSPRNG for MCP bearer token generation |
| `base64` | `0.22.1` | MIT OR Apache-2.0 | Bearer token encoding |
| `dirs` | `7.0.0` | MIT OR Apache-2.0 | Standard OS config and local data directory discovery |

## Bundled Fonts (`app/ui/fonts/`)

| Font Family | Files | License | Source |
| --- | --- | --- | --- |
| Atkinson Hyperlegible Next & Atkinson Hyperlegible Mono | `AtkinsonHyperlegibleNext-Variable.woff2`, `AtkinsonHyperlegibleNext-Italic-Variable.woff2`, `AtkinsonHyperlegibleMono-Variable.woff2`, `AtkinsonHyperlegibleMono-Italic-Variable.woff2` | SIL Open Font License 1.1 (`app/ui/fonts/OFL.txt`, <https://openfontlicense.org/>) | Braille Institute (<https://github.com/googlefonts/atkinson-hyperlegible-next> / `cael-kit`) |

## Release Packaging Tooling (Build-Time Only)

| Tool | Version | License | Purpose |
| --- | --- | --- | --- |
| `@anthropic-ai/mcpb` | `2.1.2` | MIT | Validates and packs `CaelBit-for-Claude.mcpb` during release builds (not bundled in binaries) |
