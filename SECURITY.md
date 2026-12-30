# Security Policy

## Supported Versions

| Version | Supported |
| --- | --- |
| Latest release | Yes |

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately through GitHub Security Advisories:
https://github.com/cael-apps/caelbit/security/advisories/new

Include a clear description of the issue, reproduction steps (or a sample table/extension file), and the affected version.

## Security Architecture Summary

CaelBit treats opened tables, extensions, readmes, and `.CT` files as untrusted input:
- Intended strictly for single-player offline games without anti-cheat; includes no Auto Assembler, code injection, or debugger, and makes zero background or startup network requests.
- Pre-open path validation rejects UNC network shares (`\\server\share`, `//server/share`), raw NT device paths (`\\.\...`, `\??\...`, `\\?\GLOBALROOT\...`), Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`), NTFS Alternate Data Stream colons, and symlinks or disallowed reparse points (using `O_NOFOLLOW` on Linux). Table readmes are confined to the table's canonical directory and read with a bounded `512 KB` stream cap.
- Table (`.toml`) and pointer (`.caelbit-ptr`) saves write to a same-directory temporary file, call `sync_all`, and atomically replace the target while preserving existing `CRLF`/`LF` line endings and UTF-8 BOM.
- One-file `.zip` table bundles allow only `.toml`, `.rhai`, `.md`, and `.txt` entries, reject path traversal, and enforce limits of at most `500` files and `100 MB` unpacked.
- Extension scripts run in a sandboxed Rhai engine with no file, network, or process APIs (`import` and `eval` are disabled) and are capped at `2,000,000` steps and `10 s` per call (`2 s` for `on_tick`, `ui_label`, and picker button callbacks).
- The desktop shell enforces a strict static Content Security Policy (`default-src 'self'; script-src 'self'`), uses ephemeral per-process WebView profiles by default, renders memory/file/script text strictly via `textContent`, and renders Markdown readmes as inert plain text without loading images or opening links.
- When explicitly enabled in Settings, the local MCP server binds only to `127.0.0.1`, requires a randomly generated bearer token, rejects requests with a browser `Origin` header, logs every call, and refuses to overwrite unsaved user tables or interrupt active dialogs.
