# Changelog

All notable changes to CaelBit will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Release automation reads each `## [version]` / `## <version>` section directly as the release notes. Until `0.15.0` the program was called Engram; older sections keep that name.

## [Unreleased]

## [0.21.0] - 2026-12-29

### Added
- **Persisted UI Zoom Controls (`50%`–`250%`):** Added toolbar zoom controls (`#btn-zoom-out`, `#btn-zoom-reset`, `#btn-zoom-in`), **View** menu items (**Zoom In** `Ctrl+=`, **Zoom Out** `Ctrl+-`, **Reset Zoom** `Ctrl+0`), and capture/keyboard shortcuts scaling `#main` via `--zoom-scale` while keeping `#toolbar`, `#status-bar`, and `getBoundingClientRect()` coordinates unscaled. Persisted `zoom_percent` leniently in `settings.json` via `settings_set_zoom`.
- **Automated `cael-kit` Dependency Sync Workflow:** Added `.github/workflows/sync-cael-kit.yml` delegating `repository_dispatch` (`cael-kit-release`) and manual `workflow_dispatch` syncs to `cael-apps/.github`.

### Changed
- **`cael-kit v0.10.0` UI Sync:** Bumped `cael-core` and `cael-ui` to `cael-kit v0.10.0`, synced `app/ui/{base-tokens.css,chrome.css,chrome.js,i18n.js}` (centered `84px` `#btn-theme`, tabular `#btn-zoom-reset`) and `scripts/ci/cael_ui_conformance.py`, and bumped app version to `0.21.0`.

## [0.20.0] - 2026-12-28

### Added
- **Configurable Light & Dark Accent Colors (`cael-kit v0.9.0`):** Added separate **Light Accent** and **Dark Accent** preferences in **Preferences → Appearance** (`Theme Default`, 8 WCAG AA preset swatches, native color picker, and `#rgb`/`#rrggbb` hex input with live contrast warning and live preview cleared on Cancel). Accent overrides are sanitized via `cael_core::themes::sanitize_accent_pref`, persisted in `settings.json`, injected zero-flash into `#user-accent-css` between theme CSS and `custom.css`, and synced with `chrome.css` / `chrome.js`. Bumped `cael-core` and `cael-ui` to `cael-kit v0.9.0` and app version to `0.20.0`.

## [0.19.0] - 2026-12-28

### Changed
- **Standardized External Link Confirmation Dialog (Option A, `cael-kit v0.8.0`):** Updated About external links (**GitHub Repository**, **View Release on GitHub**, **MIT License**, **SIL OFL 1.1**) to show URL hover tooltips and open the uniform confirmation dialog with **Open in Browser** (validated backend `open_external_url` command), **Copy Link** (with confirmation toast), and **Cancel**. Synced `app/ui/chrome.js`, bumped `cael-core` and `cael-ui` to `cael-kit v0.8.0`, and bumped app version to `0.19.0`. Third-party table README links remain inert copy-only text.

## [0.18.0] - 2026-12-27

### Added
- **66-Locale Baseline (`cael-kit v0.7.0`):** Expanded built-in localization from 47 to **66 embedded locales** (**59 full base catalogs + 7 sparse regional deltas**, excluding `ru` and `he`), adding `bn`, `ur` (RTL), `fil`, `ms`, `ta`, `te`, `mr`, `gu`, `pa`, `sr`, `sl`, `lv`, `sq`, `ka`, `az`, `kk`, `is`, `eu`, and `gl`. Bumped app version to `0.18.0` and updated `cael-core` and `cael-ui` to `cael-kit v0.7.0` (including updated CLDR plural rules, `tl` → `fil` alias, and 128 drop-in file cap).

### Fixed
- **Release Tooling Keep-a-Changelog Headings (`scripts/ci/publish_release.py`, `scripts/ci/test_release_tools.py`):** Supported both plain `## X.Y.Z` and bracketed Keep-a-Changelog `## [X.Y.Z] - date` headings, and fell back to `## [Unreleased]` when testing an unreleased workspace version.
- **Preferences Locale-Aware Sorting (`cael-kit v0.6.2`):** Sorted the **Preferences → Language** dropdown (`#pref-language-select`) alphabetically after `System default` via `Intl.Collator(activeLocale, { sensitivity: "base", numeric: true })`, synced `app/ui/chrome.js` from `cael-kit v0.6.2`, and updated `openSettings()` to default to the first alphabetically sorted category for the active locale instead of hardcoding `'appearance'`.
- **Command Palette Modal Focus Trap:** Filtered `tabindex="-1"` elements out of `focusablesIn` in `app/ui/app.js` (matching `cael-kit v0.6.1`), marked `#skip-link` inert while any modal is open, and set `tabindex="-1"` on `#palette-list` so `Tab` / `Shift+Tab` never escape the Command Palette dialog.

### Changed
- **UI Conformance Suite:** Updated `scripts/ci/check_locales.py`, `scripts/ci/cael_ui_conformance.py`, and `app/ui-test/run_ui_test.py` for 66 locales, `ur` RTL mirroring, and alphabetical Preferences category and language option ordering after live locale switches (`ar`, `ur`, `de-CH`).
- **Tier 2 UI Conformance & Linux Packaging Alignment:** Vendored the shared `scripts/ci/cael_ui_conformance.py` module into `app/ui-test/run_ui_test.py` and CI self-tests (covering full-DOM raw i18n/BiDi leak scans, all 9 CLDR plural locales, merged `de-CH` zero-`ß` checks, `forced-colors` / `prefers-reduced-motion`, 12-theme ordering, and `Tab`/`Shift+Tab` modal focus traps), added Linux `.deb` and `.rpm` packaging (`packaging/linux/caelbit.desktop`, `app/Cargo.toml`), and wired `CHANGELOG.md` release-notes extraction into `.github/workflows/release.yml`.

## 0.17.2

### Fixed
- **Linux ARM64 Memory & Module Discovery:** Fixed `/proc/<pid>/maps` parsing in `caelbit-core` (`process/linux.rs`) dropping valid `aarch64` userspace mappings above `0x8000_0000_0000` (such as PIE binaries at `0xaaaa...` and high userspace regions up to `0x0000_ffff_ffff_ffff`), restricting the ceiling filter to kernel-space/non-`i64` offsets (`> i64::MAX`) while still skipping `[vvar*]` and `[vsyscall]`.

## 0.17.1

### Added
- **Manual-Only Winget Publishing:** Added manual `workflow_dispatch`-only `.github/workflows/winget.yml` workflow (`Cael.CaelBit`, `\.zip$`).
- **Hardened Dual-Directory Theme Drop-Ins (`0.17.0`, `cael-kit v0.6.0`):** Added shared publisher `themes/` folder support (`%APPDATA%\Cael\themes\` / `~/.config/cael/themes/`, overridden by app-specific `themes/`), pre-open UNC/device/ADS/symlink/reparse directory and file validation, resource caps (`2 MiB`, `32/dir`, `64 total`, `256 scanned`, `32 warnings`), ignored OS junk / `README.md`, BiDi-stripped `@name:` headers and basename-only warnings, `themes_open_folder` / `themes_reload` / `themes_export_current` commands (with atomic export and live native titlebar palette resync), synced `chrome.js`, standardized **Preferences → Appearance** controls, and unit + Playwright UI tests.
- **Shared Atkinson Font System & Custom Drop-In Fonts (`cael-kit v0.5.0`):** Bundled **Atkinson Hyperlegible Next** and **Atkinson Hyperlegible Mono** variable `.woff2` fonts (upright + italic, SIL OFL 1.1, `app/ui/fonts/OFL.txt`) with OS native script fallbacks, lazy OS font enumeration, and **UI Font** / **Monospace Font** pickers in **Preferences → Appearance** (`Default`, `System Default`, drop-in `fonts/` folders, and OS fonts) with **Open Fonts Folder**, **Reload Fonts**, and inline basename-only warnings. Drop-in `.woff2`/`.ttf`/`.otf` files from `%APPDATA%\Cael\CaelBit\fonts\` / `~/.config/cael/caelbit/fonts/` (and shared `%APPDATA%\Cael\fonts\` / `~/.config/cael/fonts/`) are validated (pre-open directory hardening, extension allowlist, magic-byte header verification, resource caps, family-name sanitization) and served via opaque `/cael/user-fonts/<id>` IDs on the custom `caelfont` protocol (`X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, exact-origin CORS). Added SIL OFL 1.1 attribution in `THIRD_PARTY_LICENSES.md` and the About modal, plus font unit, protocol, and Playwright UI tests.
- **Offline-First Localization & 47-Locale Full Pack:** Powered by `cael-kit` `v0.4.0` (`cael-core::i18n` and `cael-ui` `i18n.js`), embedding gzip-compressed catalogs at build time for 47 locales (40 full base catalogs + 7 sparse regional deltas: `en-GB`, `en-CA`, `en-AU`, `es-419`, `fr-CA`, `de-CH` without `ß`, and `pt-PT`; excluding `ru` and `he`). Includes RTL chrome mirroring for `ar` (6-form CLDR plurals) and `fa` while keeping technical tables, address/number/hotkey inputs, raw hex, the memory viewer, and the Log LTR-isolated, plus 4-form CLDR plurals (`uk`, `pl`, `cs`, `sk`, `lt`) and 3-form plurals (`hr`, `ro`). Supports user drop-in `.json` catalogs in `%APPDATA%\Cael\CaelBit\locales\` / `~/.config/cael/caelbit/locales/` and shared `%APPDATA%\Cael\locales\` / `~/.config/cael/locales/`.
- **Preferences → Language & Locale Validation CI:** Added **Preferences → Language** (`Ctrl+,`, globe icon, alphabetical category ordering via `Intl.Collator`) with OS locale detection (`language = "system"`), live switching without restart, **Open Locales Folder**, **Export Translation Template…** (`caelbit-en-US.json` via localized save dialog), **Export Current Locale…**, **Reload Locales**, and inline warning diagnostics. Localized `Default` and `High Contrast` built-in theme names while keeping named palette themes, custom `.css` themes, the `Log` stream, `caelbit-mcp` / `caelbit-claude`, raw hex, and native table/pointer/extension file dialogs in English. Added `scripts/ci/check_locales.py` (`--self-test` and `--strict app/locales`) to GitHub Actions and Forgejo CI workflows, and added `app/ui/i18n.js` to Biome linting.
- **Flat Coral Red `01` Icon & CaelKit Chrome Alignment:** Added `scripts/build-icon-source.ps1` and regenerated the master `assets/icon-source.png` and multi-size Windows/Linux/UI icons in the CaelApps dark charcoal squircle silhouette with a flat Coral Red (`#F05252`) `01` mark; adopted `cael-kit` v0.3.3's canonical `base-tokens.css`, `chrome.css`, and `chrome.js` (`File · Edit · View · Commands · About` menu bar with popover menus, Target Program section above **Find a value**, table-header **Refresh values** icon beside **+ Add manually**, `28px` status bar, `24×24px` SVG chevron tree disclosures, segmented Theme mode control in Preferences, top-aligned fuzzy-scored Command Palette, uniform About modal with `MIT License` footer and safe **External Link** copy confirmation, `role="alertdialog"` on warning/error modals, and bottom-right toast notifications).
- **Full 12-Theme Pack & User Custom Themes:** Added all 12 canonical CaelApps themes embedded via `build.rs` (`Default`, `Catppuccin`, `Dracula`, `GitHub`, `Gruvbox`, `High Contrast`, `Nord`, `One Dark`, `Paper`, `Sepia`, `Solarized`, `Tokyo Night`), verified user themes from `<config_dir>/themes/*.css` (`/* @name: ... */`, 2 MB cap) and `<config_dir>/custom.css`, and dynamic OS titlebar/background palette extraction.
- **Command Palette (`Ctrl+K`):** Added a keyboard-accessible Command Palette supporting `>` commands & toggles, `@` color themes, `#` table entries & groups, and mixed search with `<button role="option">` rows.
- **Monitor-Clamped Window Geometry & Drag-and-Drop Open:** Restores window position/size/maximized state clamped onto available monitors via a debounced (~300 ms) background saver flushed on close/exit, and supports dropping `.toml`, `.zip`, `.ct`, and `.caelbit-ptr` files using one-shot Rust validation tokens.
- **Opt-In GPU Toggle, RAM Metrics & Throttled Update Check:** Added **WebView hardware acceleration (GPU)** (off by default, dual Windows WebView2 UDFs `ephemeral-sw-<pid>` / `ephemeral-gpu-<pid>`), opt-in status-bar **RAM usage** (zero background polling when off; Windows Private Working Set / Linux `/proc/self/smaps_rollup` PSS), and a strictly user-triggered **Check for Updates…** button in the About modal (HTTPS with timeout, 512 KB cap, release URL allowlist, backend RAII in-flight guard + 5 min success / 60 s error cache, and persisted 30 s UI cooldown across modal reopen).
- **Unified Light/Dark/System Appearance & 27-Token Theme System:** Added `System`, `Light`, and true-black `Dark` theme modes, built-in `Default` and `High Contrast` color themes, **Boost UI contrast** and **Modal backdrop blur** toggles in Preferences, `Ctrl+Shift+T` theme cycling, screen-reader live announcements (`#sr-announcer`), `@media (forced-colors: active)` and `@media (prefers-reduced-motion: reduce)` support, and automated WCAG 2.1 AA contrast tests (`theme_contrast_test`).
- **Categorized Preferences, About Modal & Reserved Shortcuts:** Replaced the flat Settings modal with a left-sidebar categorized **Preferences** dialog (`Ctrl+,`: `Appearance`, `Table & Extensions`, `Behavior`, `Performance`, `Security`), added an **About** modal (accessible from `#btn-brand` and `#btn-about`), wired `Ctrl+N`, `Ctrl+Shift+P`, `F11`, and `F6`/`Shift+F6`, stopped unconditionally blocking `Ctrl+F`, and added Light/Dark documentation screenshots (`docs/screenshots/{light,dark}.png`).
- **Themed Dialogs & WCAG 2.1 AA Accessibility:** Added themed in-app `info`/`warning`/`error` dialogs with severity icons and selectable monospaced detail blocks, modal `aria-labelledby`, background `inert`, `Tab` focus trap, focus restoration, `role="tab"`/`role="tabpanel"` roving `tabindex` with arrow/`Home`/`End` navigation, `>= 24×24px` icon targets, `aria-label` attributes on icon-only controls, and a non-color cue for memory-change flashes.
- **Repository & CI Standards Alignment:** Added GitHub Actions CI (`check-and-test`, `check-and-test-linux`, `security-audit`), GitHub release and Dependabot workflows, Biome frontend linting (`biome.json`), `.githooks/pre-commit` (streamlined by removing `pre-push`), `scripts/setup-local.ps1`, `scripts/generate-icon.ps1`, `scripts/tidy_builds.py`, and `THIRD_PARTY_LICENSES.md`.

### Changed
- **Dirty Title Prefix & Low-Memory WebView Defaults:** Prefixed dirty window titles with `● ` (synced to the native OS titlebar via `window_set_title`), disabled WebView GPU compositing by default (`--disable-gpu --disable-gpu-compositing` on Windows; `WEBKIT_DISABLE_COMPOSITING_MODE=1` set before worker threads on Linux and scrubbed from child processes), enabled per-process ephemeral WebView2 profiles under `%LOCALAPPDATA%\Cael\CaelBit\WebView2` and incognito WebKit contexts on Linux, applied WebView2 COM low-memory tuning, and added Windows DWM titlebar color syncing with zero-flash startup fills.
- **CLI Error Formatting:** Prefixed `caelbit-claude` CLI error output on `stderr` with `error: `.

### Security
- **Guaranteed O(N) Theme Block Parser:** Updated `app/src/themes.rs` `find_theme_block` and `find_matching_brace` to ignore CSS comments and quoted strings with guaranteed linear scanning on pathological inputs.
- **BiDi Neutralization & Stale-Dialog Guards:** Neutralized Unicode BiDi control characters in displayed paths, table names, readme addresses, error details, and native window titles, and bound async confirmation continuations to a monotonic `stateToken` so stale confirmations cannot act on changed state.
- **Pre-Open Path Hardening & Atomic Writes:** Enforced pre-open UNC share, raw device path, Windows reserved name, NTFS Alternate Data Stream colon, and multi-hop symlink/reparse validation across table open/import/pointer/extension/readme paths, added canonical parent containment and bounded reads for table readmes, and switched `.toml` table and `.caelbit-ptr` pointer saves to same-directory temp file + `sync_all` + atomic rename with `CRLF`/`LF` and UTF-8 BOM preservation.

## 0.16.0

### Changed
- **Engram is now called CaelBit.** Too many other programs are called Engram. Only names changed: everything works the way it did in 0.15.0.
- **Your tables open as before**, table files and one-file tables alike, and so do their extensions.
- **The program is `CaelBit.exe`.** Unzip it into a folder of its own; the old `Engram.exe` can be deleted.
- **Settings are now in `%APPDATA%\Cael\CaelBit`.** CaelBit doesn't look for Engram's. To keep yours (which table goes with which game, the columns, the connection for Claude), close both programs and copy `settings.json` there from `%APPDATA%\app.engram.memoryeditor` before you start CaelBit for the first time.
- **Saved pointer scan results end in `.caelbit-ptr`.** CaelBit can't open results that Engram saved (`.engram-ptr`), so scan again for those.
- **Claude's extension is now `CaelBit-for-Claude.mcpb`**, and Claude's actions start with `caelbit_`. Install the new one and remove the one called Engram. In Claude Code, copy the setup command from Settings again.

## 0.15.0

### Added
- **A choice you can't make right now can be greyed out** instead of being left out of extension pickers. It stays in the list and the search finds it, with the reason beside it, so you can see that it exists and why you can't have it yet.
- **A choice can have a second line** that says what it does. The search looks through that line too. When it is too long for the list, point at the row to see all of it.
- **Extension picker syntax:** a row with `false` as its key is a greyed-out one, as in `["Golden Sword", false, "too heavy"]`, and a fourth part is the second line, as in `["Sword", 12, "weapon", "Damage 4 to 7"]`. The README has both under "A list to pick from". Lists without them look and work as before.
- An extension that uses either needs this version. In an older Engram its list doesn't open, and the Log says why.

## 0.14.1

### Changed
- **The number on the Log tab is yellow when there are only warnings, and red as soon as there is an error.** Until now it was always red, so a warning that needs nothing from you, such as one about a game that is still loading a save, looked as if something was broken.
- **Point at the Log tab to see how many of each**, for example "2 warnings, 1 error". As before, the number counts both together, and opening the tab clears it.
- **The download is smaller.** `engram-claude.exe`, the small helper that Claude starts, carried parts of Engram it never used. They are gone; it does what it did before. If Claude already uses your Engram, you don't have to install anything again.

## 0.14.0

### Added
- **Claude can open a table**, a table file or a one-file table, by its path on this PC. In the window it looks as if you had opened it yourself, with every group folded, and a notice says that Claude did it. If the table that is open has unsaved changes, Engram refuses and tells Claude to ask you first. It also refuses while you have a dialog open or are typing a value.
- **Claude can turn a table's extensions on and off**, see the lines of text they show, and have a script read again after its file was changed. Your own choice still counts: Engram does what your Settings say, and where it would ask you, Claude has to ask you. What Claude turns on or off isn't remembered as your choice for the table. Claude can't use an extension's buttons, switches and lists.
- **Claude can read the Log**, so you no longer have to copy an error out of it.

### Changed
- **Opening a table comes first.** **Open…** is now in front of **New** at the top, and an empty table has a large **Open a table…** button, right where you look when Engram has just started.
- The Claude extension you installed keeps working: it asks the running Engram which actions it has. A chat that was already open may need to be started again to see the new ones.

## 0.13.0

### Added
- **Multipliers, for games that keep a larger number than they show.** Some games show 500 gold and keep 50000000 in memory, 100000 times as much. Set `multiplier` in the entry's editor (**Edit…**, under *Multiplier*), or right-click one or more entries and choose **Multiplier…**. Everything in the table uses the game's number: the value, **Set value…**, the step, the hotkeys, the names for values, and what **Undo** tells you. Decimals work too (`12.5` becomes `1250000`). A multiplier below 1 (such as `0.01`) handles games that store a smaller number than they show.
- **The table shows the Type column**, between Name and Value. It says how the value is stored and, for an entry with a multiplier, the multiplier: `8 bytes ± ×100000`. **Columns…** switches Type on or off.
- **Columns can be moved.** Drag a column's heading to the left or to the right, or right-click it and choose **Move … to the left** or **Move … to the right**. Engram remembers the order, and the last line of the **Columns…** list puts everything back.
- **A pin keeps Engram on top of the other windows**, also of a game that runs in a window or in borderless full screen. It is at the top right, between **Import .CT…** and the gear. Engram remembers it for the next start.
- **An entry the game doesn't have right now is grey.** It still shows `??`, and its value and its **Freeze** box can't be clicked until the game has it again. You can still select, edit and delete it, or take off a freeze it already had.

### Fixed
- **A number that was refused isn't written later.** If an entry was frozen and then showed `??`, a number typed into it gave an error, but went into the game as soon as the value was back. Now the freeze keeps the number it had.
- **No white flash at the start.** Engram's window is dark from the first moment.

## 0.12.1

### Fixed
- **A frozen value stays in the program it belongs to.** Every entry is unfrozen when the program closes, when you detach, or when you choose another program, and the Log says how many that were.
- **Undo no longer writes over something else.** For a change to an entry, Engram checks where the entry's value is now before undoing; if it has moved (e.g. after loading a save), it leaves the old address alone and tells you what the value was.
- **Setting a few bytes or a short text leaves its neighbours alone.** Only what you type is written, and a text gets the single zero terminator that ends it.
- **Undo scan never brings back wrong values.** After a cancelled **Next scan** where earlier values are gone, **Undo scan** is hidden instead of keeping stale earlier values.
- **An odd character in a list of bytes no longer jams Engram.** Both scans and byte-pattern entries now report a clear error instead of hanging or failing all entries.
- **A table can't make Engram close any more.** Deeply nested brackets in addresses or deeply nested groups in `.CT` imports are refused with an error.
- **Settings aren't lost.** The settings file is replaced atomically, and a damaged file is preserved as `settings.json.damaged` instead of being overwritten.
- **`1,5` is now one and a half, not 15.** Decimals can have a point or a comma in front, thousands have no separator, and ambiguous `1,500` prompts for clarification.
- **Scans miss less.** Unaligned scans and pointer scans no longer skip values across 16 MB boundaries or partially unreadable 8 MB blocks.
- **Scanning for a number that is everywhere takes much less memory.** Scanning for `0` now uses a small fraction of the previous memory without slowing down.
- **A script can't hold Engram up.** Extension calls time out after 10 seconds (`on_tick` and UI callbacks after 2 seconds), and freezing continues alongside scripts.
- **A hotkey held down in Engram doesn't go off in the game** when switching windows.
- **A name from an extension can't take the place of an address.** Numeric hex-only names and module names are refused in `register_symbol`.
- **`read_string` reads short texts everywhere**, including right before unreadable memory.

### Security
- **A table can't make Engram read a script from another computer.** Remote UNC extension paths are refused with a clear message.
- Updated three dependencies to resolve known vulnerabilities.

## 0.12.0

### Added
- **Readmes.** A table and each of its extensions can name a Markdown file (`readme = "my-game.md"`), shown from a **Readme** button in a read-only viewer inside Engram.
- **One-file tables carry the readmes their table lists.** **Save as…** with **One file, with its extensions (.zip)…** packs the table, its listed scripts, and its listed readmes.

### Changed
- **A table opens with every group folded.** Folding is no longer stored in the table file (`folded = [...]` is omitted on save).

### Security
- **Safe readme rendering:** Readmes render only basic Markdown blocks/inlines as plain DOM text (images, tables, and HTML render as literal text), and links require manual copying via **Copy address** without opening external URLs.

## 0.11.0

### Added
- **One-file tables.** A table, its extensions, and its readmes can travel as one `.zip` file that Engram reads in place without unpacking to disk. **Save as…** lets you pack into `.zip` or unpack into a folder (`.toml`) without overwriting existing files.
- **Choose which of a table's extensions are on.** When opening a table with extensions, Engram lists each with a checkbox, `name`, `about`, and `needed` support, and remembers your per-table choices by script fingerprint.
- **A table has a version of its own.** Set `version = 3` in the table file or **Table details**, shown after the table's name (`My game · v3`).

### Fixed
- **When an extension is turned off, the names it gave go with it.** Entries referencing symbols registered by a disabled extension show `??` until re-enabled.
- A long table name truncates cleanly while keeping the table version visible.

### Security
- One-file `.zip` tables allowlist only `.toml`, `.rhai`, `.md`, and `.txt` files, reject path traversal, and enforce 500-file / 100 MB unpacked limits.

## 0.10.1

### Changed
- Version bump to test single-commit pipeline deduplication (`scripts/ci` and workflow automation); application behavior is identical to 0.10.0.

## 0.10.0

### Added
- **Names for values.** Entries can map numbers to human-readable labels via `[entry.values]` or shared `[[list]]` / `[list.values]` blocks, shown inline in the table with a searchable dropdown when editing, in **Set value…**, in **Set to** hotkeys, and via Claude's MCP tools.

## 0.9.2

### Changed
- **A line of text in the Extensions tab has a row of its own** (`ui_label`), keeping surrounding buttons and toggles neatly separated.

## 0.9.1

### Changed
- **The number on a group's heading counts the group's own entries** (subgroups show their own counts, and subgroup-only headings show no count).
- **Inside a group, the groups it holds come first**, followed by the group's own entries. Each group appears once where its first entry sits.
- **▲** and **▼** move the selected entry among its displayed siblings (stepping over whole groups at top level).

## 0.9.0

### Added
- **A list to pick from, in the Extensions tab (`ui_picker`).** Extensions can open a searchable picker supporting up to 20,000 rows (`[text, key, note]`) with keyboard navigation.
- **Fold or unfold every group with one click** via the arrow button in the **Name** column heading.

## 0.8.0

### Added
- **Choose the table's columns** via **Columns…** or right-clicking column headings, drag columns wider or narrower, and hover truncated cells for full text.
- **A table's extensions can be turned on when you open it**, with a Settings preference (`Ask`, `Turn them on`, or `Leave them off`).
- **Sections in the Extensions tab** via `ui_section("Title")`.

## 0.7.0

### Added
- **Groups inside groups** using `/` paths (`Character 1 / Abilities`), with a checkbox on each group heading to freeze everything inside it.
- **Folded groups are remembered** in the table file on save (superseded in `0.12.0`).
- **Notes in the table** via a dedicated **Notes** column with full-text hover tooltips.

### Changed
- **Clicking away sets a value** when editing in the table (Esc cancels; unchanged values write nothing).
- **Tab order:** Table, Extensions, Pointer scan, Memory, Log.

## 0.6.0

### Added
- **One-way freeze** (`When frozen`: `Hold at one value`, `Don't let it drop`, `Don't let it rise`), including `↑`/`↓` indicators, linked-copy support, and Claude MCP support.
- **Freeze speed and refresh speed** selectors in Settings (freeze up to 100 times a second).
- **Game engine recognition** for Unity in the Log and program tooltip.

## 0.5.1

### Changed
- Updated README and Settings instructions for installing `Engram-for-Claude.mcpb` via Claude Desktop Extensions settings.
- First release built and published automatically by the repository pipeline.

## 0.5.0

### Added
- **Let Claude use Engram:** opt-in localhost-only MCP server with bearer key authentication, `Engram-for-Claude.mcpb` extension, and `engram-claude.exe` helper.

## 0.4.0

### Added
- Memory viewer with live change highlighting and inline editing.
- Save and open pointer scan results.
- Undo last scan; undo and restore values Engram changed.
- Table-and-game attachment/open prompts and Settings window.

## 0.3.0

### Added
- Right-click context menus throughout the interface.

## 0.2.0

### Added
- Linked copies (write and freeze multiple addresses as one entry) and multi-entry editing.

## 0.1.0

### Added
- Initial release: process picker, value scanner, table with freezing and hotkeys, pointer scanner, Cheat Engine `.CT` import, Rhai extensions, and activity log.
