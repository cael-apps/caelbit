# CaelBit

**A fast, single-binary offline memory editor for single-player PC games on Windows and Linux written in Rust.**

While a game is running, you can find a number in it (gold, health, ammo), change it, freeze it so it stays put, and save what you found as a reusable *table*—with zero Electron or Node.js runtime overhead. You can also open tables made by other people, import Cheat Engine `.CT` tables, and add *extensions* (small Rhai scripts) that give a game its own buttons and hotkeys.

If you use Claude (an AI assistant), you can also let it do the scanning and editing in CaelBit for you while you keep playing; see [Letting Claude use CaelBit](#letting-claude-use-caelbit). That connection is off unless you switch it on.

CaelBit covers the everyday parts of Cheat Engine: value scanning, freezing, hotkeys, pointer scanning, a memory viewer, tables, and scripting. It does **not** include Cheat Engine's code-injection tools (Auto Assembler) or a debugger.

---

## Screenshots

| Light Mode | Dark Mode |
| --- | --- |
| ![CaelBit Light](docs/screenshots/light.png) | ![CaelBit Dark](docs/screenshots/dark.png) |

---

## Highlights

- **Single-Binary Desktop App:** Pure Rust backend (`caelbit-core`, `caelbit-app`, `caelbit-mcp`, and Tauri v2) with a vanilla HTML/CSS/JS frontend aligned to CaelKit chrome (`36px` flat toolbar with `Commands` & `Theme`, `28px` status bar, `24×24px` SVG chevron disclosures, uniform About modal with safe external-link confirmation, and bottom-right toasts)—zero Node.js or Electron runtime.
- **Appearance & Accessibility:** `System`, `Light`, and true-black `Dark` theme modes, full 12-theme canonical pack (`Default`, `Catppuccin`, `Dracula`, `GitHub`, `Gruvbox`, `High Contrast`, `Nord`, `One Dark`, `Paper`, `Sepia`, `Solarized`, `Tokyo Night`) plus user `themes/*.css` (`/* @name: ... */`, 2 MB cap) & `custom.css`, offline bundled **Atkinson Hyperlegible Next** & **Atkinson Hyperlegible Mono** variable fonts (SIL OFL 1.1) with separate **UI Font** & **Monospace Font** pickers (`Default`, `System Default`, drop-in `fonts/` folders, and OS fonts queried lazily), `Ctrl+K` Command Palette (`>`/`@`/`#`), `Ctrl+Shift+T` theme cycling, **Boost UI contrast**, **Modal backdrop blur**, opt-in **WebView hardware acceleration (GPU)**, opt-in status-bar **RAM metrics**, Windows DWM titlebar color sync with zero-flash startup, `@media (forced-colors: active)`, and `@media (prefers-reduced-motion: reduce)`.
- **Window Ergonomics:** Monitor-clamped window geometry restoration across restarts (with debounced background saves) and drag-and-drop opening for `.toml`, `.zip`, `.ct`, and `.caelbit-ptr` files via one-shot backend validation tokens.
- **Fast Memory & Pointer Scanning:** Multi-threaded exact, range, unknown-initial, and relative scans (`1`/`2`/`4`/`8`-byte integers, `float`, `double`, UTF-8/UTF-16 text, byte patterns), Undo scan, and multi-level pointer scanning saved in `.caelbit-ptr` files.
- **Flexible Tables & One-File Sharing:** TOML tables (`format = 1`) with nested `/` groups, one-way freezes (*Hold at one value*, *Don't let it drop*, *Don't let it rise*), linked copies, multipliers, value-name lists, customizable/reorderable columns, and single-file `.zip` table bundles read directly in memory without unpacking.
- **Sandboxed Rhai Extensions & Safe Readmes:** Game-specific `.rhai` scripts add buttons, toggles, number inputs, live labels, searchable pickers, and global hotkeys, alongside read-only Markdown readmes rendered as plain DOM text.
- **Offline-First Localization:** 66 embedded built-in locales (59 full base catalogs + 7 sparse regional deltas; `ar`, `fa`, and `ur` include RTL chrome mirroring with LTR-isolated technical tables/inputs/hex/memory/Log), live switching under **Preferences → Language**, localized `Default` / `High Contrast` built-in theme names, and user drop-in `.json` catalog support.
- **Opt-In Local Claude MCP Integration:** Built-in localhost-only HTTP MCP server + `CaelBit-for-Claude.mcpb` extension (`caelbit-claude`) with bearer-key auth, explicit origin rejection, and full activity logging.

---

## Security Model

CaelBit is designed to be safe when opening tables, extensions, readmes, and `.CT` files from untrusted sources:

1. **Single-Player Offline Scope & No Code Injection:** Intended strictly for single-player games without anti-cheat. CaelBit includes no Auto Assembler, code injection, or debugger, and makes zero background or startup network requests.
2. **Pre-Open Path Validation:** Before opening, canonicalizing, or saving files (`table_open_path`, `ct_import_path`, `pointer_open_path`, `ext_add_path`, `readme`, and saves), CaelBit rejects UNC network shares (`\\server\share`, `//server/share`), raw NT device paths (`\\.\...`, `\??\...`, `\\?\GLOBALROOT\...`), Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`), NTFS Alternate Data Stream colons, and symlinks or disallowed reparse points (allowing only OS-managed cloud/WOF placeholders on Windows, and using `O_NOFOLLOW` on Linux). Table readmes are additionally confined to the table's canonical directory and read with a bounded `512 KB` stream cap.
3. **Atomic Saves:** Table (`.toml`) and pointer (`.caelbit-ptr`) saves write to a same-directory temporary file, call `sync_all`, and atomically replace the target while preserving existing `CRLF`/`LF` line endings and UTF-8 BOM.
4. **One-File `.zip` Limits & Allowlist:** `.zip` table bundles allow only `.toml`, `.rhai`, `.md`, and `.txt` entries, reject path traversal, and enforce limits of at most `500` files and `100 MB` unpacked.
5. **Rhai Sandbox & Execution Caps:** Extension scripts have no file, network, or process APIs (`import` and `eval` are disabled) and are capped at `2,000,000` steps and `10 s` per call (`2 s` for `on_tick`, `ui_label`, and picker button callbacks).
6. **Strict CSP & Safe Readme Rendering:** The desktop shell enforces a strict static CSP (`default-src 'self'; script-src 'self'`), uses ephemeral per-process WebView profiles by default, renders memory/file/script text strictly via `textContent` (never HTML injection), and renders Markdown readmes as inert text without loading images or opening links.
7. **Localhost-Only Bearer-Key MCP:** When explicitly switched on in Settings, the MCP server binds only to `127.0.0.1`, requires a randomly generated bearer token, rejects browser `Origin` requests, logs every call, and never overwrites unsaved user tables or opens dialogs without consent.

---

## Installation & Usage

### Portable Archives & Packages

- **Windows (`x64` / `ARM64`):** Download `caelbit-windows-x64.zip` (or `caelbit-windows-arm64.zip`) from [GitHub Releases](https://github.com/cael-apps/caelbit/releases), unzip into a folder you'll keep (for example `D:\Apps\CaelBit`), and launch `CaelBit.exe`.
  - If the archive includes `WebView2Loader.dll` (GNU toolchain builds), keep it in the same folder as `CaelBit.exe`.
  - CaelBit uses Microsoft Edge WebView2 (built into Windows 11 and most Windows 10 PCs). If missing, install Microsoft's Evergreen Bootstrapper: <https://developer.microsoft.com/microsoft-edge/webview2/>
  - To uninstall, delete the folder.
- **Linux (`x64` / `ARM64`):** Download packages or portable archives from [GitHub Releases](https://github.com/cael-apps/caelbit/releases):
  - **Debian / Ubuntu (`.deb`):** `sudo apt install ./caelbit-linux-x64.deb` (or `arm64`)
  - **Fedora / RHEL / openSUSE (`.rpm`):** `sudo dnf install ./caelbit-linux-x64.rpm` (or `arm64`)
  - **Portable archive (`.tar.gz`):** Ensure GTK 3 and WebKitGTK 4.1 are installed (`sudo apt install libgtk-3-0 libwebkit2gtk-4.1-0`), extract `caelbit-linux-x64.tar.gz` (or `caelbit-linux-arm64.tar.gz`), and run `caelbit`.
- **Winget (Windows, when published):**
  ```powershell
  winget install Cael.CaelBit
  ```

The release folder also contains `CaelBit-for-Claude.mcpb` and `caelbit-claude.exe` (`caelbit-claude` on Linux). They are only used if you let Claude work in CaelBit for you; see [Letting Claude use CaelBit](#letting-claude-use-caelbit).

### Before You Start

- **Single-player games only.** Online games with anti-cheat (for example Easy Anti-Cheat, BattlEye, Vanguard) look for memory editors and can ban your account. Don't use CaelBit with them.
- **Back up your saves first.** Writing the wrong value to the wrong place can crash a game or damage a save file.
- **Windows may warn you the first time.** CaelBit isn't commercially code-signed, so Windows SmartScreen may say *"Windows protected your PC"*. Click **More info → Run anyway**. Some antivirus programs also flag memory editors because reading another program's memory is what they do.
- **Some games need administrator rights.** If a game shows up but can't be opened ("access denied"), close CaelBit, then right-click `CaelBit.exe` → **Run as administrator**.

### Words You'll See

| Word | What it means |
|---|---|
| **Memory** | Where a running program keeps everything it's working with, including every number the game shows you. |
| **Address** | A position in memory, written in hexadecimal (base 16, digits 0–9 and A–F), like `1F2A3B4C5D0`. |
| **Value type** | How a number is stored: whole numbers come in 1, 2, 4 or 8 bytes; decimal numbers are *float* (4 bytes) or *double* (8 bytes). Most game numbers are 4-byte whole numbers or floats. |
| **Scan** | Searching the game's memory for a value. The *first scan* checks everything; each *next scan* narrows down the previous results. |
| **Freeze** | CaelBit keeps putting the value back many times a second, so the game can't change it. A freeze can also work one way only, for example letting health rise but not fall. See [Freezing a Value](#freezing-a-value). |
| **Multiplier** | How many times larger a game keeps a number than it shows it. An entry with the multiplier 100 shows 500 where the memory holds 50000. See [When the Game Keeps a Larger Number Than It Shows](#when-the-game-keeps-a-larger-number-than-it-shows). |
| **Table** | Your list of found values (called *entries*), saved as a `.toml` file. |
| **One-file table** | A table, its extensions and its readmes packed into one ordinary `.zip` file, to hand to someone else. CaelBit opens it as it is: nothing has to be unpacked. See [Tables](#tables). |
| **Table version** | A whole number a table's author gives the table and raises each time a changed table is handed out, so anyone can tell which of two copies is the newer one. CaelBit shows it after the table's name: "My game · v3". |
| **Group** | Entries you gave the same group name, shown together under a heading. A group can be *folded*: closed, so that only its heading shows. A table opens with its groups folded. Groups can be inside other groups. See [Tables](#tables). |
| **Readme** | How a table, or one of its extensions, is used, written down by whoever made it. A table or an extension that has one gets a **Readme** button. See [Readmes](#readmes). |
| **Module** | A program file loaded by the game: its `.exe` and its `.dll` files. |
| **Offset** | A distance added to an address, also in hexadecimal. `Game.exe+1A2B` means "1A2B bytes after the start of Game.exe". |
| **Pointer** | A value that is itself an address: it says where something else is. |
| **Pointer chain** | A path of pointers from a fixed spot in a module to your value. It still works after the game restarts, unlike a plain address. |
| **Byte pattern** (signature) | A short sequence of bytes, like `48 8B 05 ?? ?? ?? ??`, used to find a spot in the game's code even after the game is updated. `??` means "any byte". |
| **Extension** | A small script (`.rhai` file) that adds buttons, switches and hotkeys for one game. |
| **Hotkey** | A key combination that does something while you're playing (for example Ctrl+F1 = add 1,000 gold). |
| **Game engine** | The ready-made software a game is built on, such as Unity. When CaelBit recognises it, the Log says so after you choose the program (for example "Game engine: Unity (Mono)"), and so does the program's name at the top left when you point at it. |

### Quick Start: Change Your Gold

1. Start the game and load your save. Note how much gold you have, say **734551**.
2. In CaelBit, click **Choose a program…** (top left), pick the game and click **Use this program**.
3. Under **Find a value**, type `734551`. Leave *Scan type* on **Exact value** and *Value type* on **4-byte whole number**. Click **First scan**.
4. You'll probably get thousands of results. Go back to the game and change your gold: buy or sell something.
5. Type the new amount in CaelBit and click **Next scan**. Repeat steps 4–5 until only a few addresses are left (often 1–3).
6. Double-click a result (or select it and click **Add to table**). It appears in the **Table** on the right.
7. In the table, click the value, type a new number and press **Enter**, or click anywhere else. (**Esc** leaves the value as it was.) Check the game.
8. Tick **Freeze** to lock the value. Untick it to let the game change it again.
9. Click the entry's name, then **Edit…** to rename it ("Gold"), or press **F2**.
10. Click **Save** to keep your table.

**Typing numbers.** Type thousands without a separator: `1500`, also when the game shows `1,500` or `1.500`. Decimals can have a point or a comma in front: `1.5` and `1,5` are the same number. `1,500` could be meant either way, so CaelBit doesn't guess and asks you to type the one you mean. With a point there is no doubt: `1.500` is one and a half.

If nothing is found: the game may store the number differently. Try **New scan** with *Value type* set to **Decimal number (float)**, or **8-byte whole number**. Some games keep a number 100 or 1000 times larger than they show it: see [When the Game Keeps a Larger Number Than It Shows](#when-the-game-keeps-a-larger-number-than-it-shows).

### Values You Can't See as a Number (Like a Health Bar)

1. Set *Scan type* to **Unknown starting value**, *Value type* to **Decimal number (float)** (health is often a float), and click **First scan**. This finds millions of results, which is normal.
2. In the game, lose some health. Back in CaelBit, choose **Decreased** and click **Next scan**.
3. Heal a little, then scan with **Increased**. Do something that doesn't change your health and scan with **Unchanged**.
4. Repeat until a few addresses are left. Add them to the table and test them one at a time.

Floats are matched with rounding, like in Cheat Engine: scanning for `95` also finds 94.6 and 95.4; scanning for `95.2` finds 95.15–95.25.

An unknown-value scan keeps a copy of the game's memory in your OS temp folder so the next scan can compare. For a big game that can be several GB. The copy is deleted when you click **New scan**, detach, or close CaelBit. Any other scan that finds a very large number of different values does the same for the parts of memory they are in.

### Freezing a Value

Tick **Freeze** on an entry and CaelBit keeps putting its value back, 10 times a second, until you untick it. Changing a frozen value yourself still works: the new number is the one that is kept. To freeze a whole group of entries at once, tick the box on the group's heading (see [Tables](#tables)).

**A freeze ends with the program.** When the game closes, when you detach, or when you choose another program, every entry is unfrozen, and the Log says how many that were. A frozen number belongs to the program it was read from: in another one, or in the game after a restart, the same address can be something else. Tick **Freeze** again when you are back in the game.

**Three ways to freeze.** Each entry has a *When frozen* setting:

| Setting | What it does |
|---|---|
| **Hold at one value** | The value stays at the number it had when you froze it. This is what every entry does unless you change it. |
| **Don't let it drop** | The value may rise, and CaelBit puts it back whenever it falls. On health, healing and level-ups still work and damage is undone. The highest value seen is the one kept. |
| **Don't let it rise** | The reverse: the value may fall, and is put back whenever it rises. Useful for a number that counts something bad, such as damage taken or a timer counting up. |

Choose it in the entry's editor (**Edit…**, under *When frozen*), or right-click one or more entries and pick **When frozen**. The table shows a small **↑** or **↓** next to the tick box of an entry that freezes one way. The setting is saved with the table, and hotkeys that freeze an entry freeze it the same way. With linked copies, the value kept follows the main address, and every copy that moved the wrong way is put back to it. The one-way settings are for numbers; text and bytes are always held.

**What a freeze can't do.** CaelBit isn't inside the game: it looks at the value many times a second and puts it back. Between two looks the game can still act on what it sees. So one hit bigger than all your health can still land, because the game sees the health reach zero before CaelBit has put it back.

**Making that gap shorter.** Click **⚙** (Settings) and change **Put frozen values back** from 10 times a second up to 100 times a second. That helps with values the game checks often. It can't close the gap completely. **Read the table's values again**, next to it, only changes how often the *Value* column is brought up to date (from once to 10 times a second); it doesn't affect the game.

### Right-Click Menus

Almost everything can be right-clicked. The menu acts on everything you've selected; right-clicking a row that isn't selected selects just that row first. Buttons that do the same things are still there.

- **Table entries:** set value, freeze or unfreeze, choose what freezing does (*When frozen*), restore the previous value, browse the memory around it, edit, duplicate, change the value type, show as hex, give a multiplier, put in a group, link or unlink copies, pointer scan, copy the address, value or name, move up or down, delete.
- **Group headings:** select, freeze or set every entry in the group (the groups inside it included), rename the group, ungroup, fold or unfold all groups.
- **The table's column headings:** choose which columns the table shows, move the one you clicked to the left or to the right, or go back to the usual columns, order and widths. The **Columns…** button above the table opens the same list, without the lines for moving a column.
- **Linked copies** (the rows that open under a "+5 copies" tag): copy the address or value, browse the memory there, make that copy the main one (the value shown and frozen is read from it), split it off as its own entry, or remove it.
- **Scan results:** add to the table, add as copies, change the value straight in the game without adding it, pointer scan, browse the memory there, copy addresses and values.
- **Pointer scan results:** add to the table, browse the memory the chain leads to, or copy the chain as one address you can paste anywhere, like `[[Game.exe+5A1F20]+40]+18`.
- **The memory viewer:** add a value to the table (as any type), change it, follow a pointer, start the offsets from there, pointer scan, copy.
- **Log lines and extensions:** copy lines or the whole log, clear it, turn an extension on or off, reload or remove it.

From the keyboard: **Shift+F10** or the **Menu** key opens the menu for the selected rows. Arrow keys move around (Right opens a submenu), Enter picks, Esc closes.

When **Show as hex** is on for an entry, values you type for it are read as hex too (typing `FF` means 255).

### Undoing Things

- **Undo scan.** After a **Next scan**, the **Undo scan** button brings back the results from before it, for example when you clicked *Increased* but meant *Decreased*. Only the last scan can be undone. If you cancel a **Next scan**, the results stay as they were, but when there were very many of them the scan before it can't be undone any more, and the button goes away.
- **Undo a change.** When you change several entries at once, use **Set value…**, or change a value in the scan results or the memory viewer, a notice appears at the bottom left with an **Undo** button. It puts back exactly what was in memory before (for linked copies, each copy gets its own old value back).
- **Restore previous value.** Right-click an entry and choose **Restore previous value** to put back what it held before the last change CaelBit made to it. Choose it again to go back one more step. It's greyed out for entries CaelBit hasn't changed.

CaelBit remembers the last 200 changes until you detach or close it. Undo only covers changes CaelBit made.

**Undo writes only where the value still is.** Loading a save, for example, often gives values a new place in memory, and the old place is then used for something else. So for a change to an entry, CaelBit first looks where the entry's value is now. If it is where it was, undoing puts the old number back, also over a number the game itself has written there since. If it has moved, CaelBit leaves the old place alone and tells you what the value was, so you can type it yourself. A change made straight to an address, in the scan results or the memory viewer, has no entry to follow. It is undone only if the address still holds what it held right after the change.

### When the Game Keeps the Same Value in Several Places

Games often store a number more than once: the "real" value plus copies used for the screen, menus or saving. You'll notice it when a next scan leaves several addresses that all changed to the same new value. If you change only one of them, the game may put the old value back.

**Change them all at once.** In the table, select the entries (click the first, Shift+click the last, or Ctrl+click each one). Then click any of their values, type the new number and press **Enter** (or click anywhere else): every selected entry is written at the same moment. Ticking **Freeze** on one of them freezes all the selected ones. **Set value…** in the toolbar (or the Enter key) does the same through a small window, and the Space key freezes or unfreezes the selection.

**Link them into one entry.** Select the entries and click **Link copies**. They become one entry with a tag like **+5 copies** (next to its address, or next to its name when the Address column isn't shown). Changing that entry, freezing it and its hotkeys always write to every copy. The value shown is read from the first address (the main one). Click the tag to see each copy and its value. A red **≠** next to a value means some copies hold something different right now: the game hasn't caught up yet, or that address isn't really a copy. **Unlink copies** splits them into separate entries again. From the scan results you can do it in one step: select the addresses and click **Add as copies**.

**Which addresses to include.** Only the ones that change together. Results that kept the old value while the others changed are usually old snapshots (for example from the last save), so leave those out. Writing to an address that isn't really a copy can crash the game or damage a save, so keep a backup and test.

**Finding the main copy (optional).** Change one copy at a time to a different number, then do something in the game that uses the value. If the other copies follow the one you changed, that's the main one, and it's the best one to pointer-scan.

### When Changing the Number Does Nothing

Sometimes you find the number, change it, and nothing happens in the game, or the old number is back a moment later, even when it's frozen. Usually that address is only a copy the game makes for the screen. The game keeps a different number, works the one on screen out from it, and writes the result over your change many times a second.

A common case: the game doesn't store "what you have left". It stores the most you can have and how much has been used up, and shows the first minus the second. Say a bar reads 62 out of 100. The game may hold 100 and 38, and the 62 exists only for the screen. Freezing the 62 does nothing. Setting the 38 to 0 fills the bar, and freezing it at 0 keeps it full.

**Signs that you've found a copy for the screen:**

- The value snaps back by itself as soon as you change it.
- The number on screen changes, but the game doesn't act on it: the bar looks full and the next hit still ends the game.

**What to look for instead:**

- **The amount used up or lost.** It is 0 when the bar is full and grows as the bar empties. Scan for `0` while full, then for the amount lost.
- **The same thing, without knowing the amounts.** Use **Unknown starting value**, and remember that this number moves the other way: when the bar goes down, scan **Increased**.
- **Another value type.** The game may store a decimal number and show it as a whole number, or the other way round.
- **A share instead of an amount.** A bar that is 62% full may be stored as `0.62` or `62`.

A number that counts what was used up is where **Don't let it rise** is the right way to freeze: it can still go down when you recover (see [Freezing a Value](#freezing-a-value)).

**Reading the results after the value changes in the game:**

| What an address did | What it is |
|---|---|
| Changed to the new value, together with others | A live copy. Link them (see [When the Game Keeps the Same Value in Several Places](#when-the-game-keeps-the-same-value-in-several-places)). |
| Kept the old value | A stale copy, such as a snapshot from the last save. Leave it out. |
| Snaps back when you write to it | A copy for the screen. Look for the number behind it. |
| Went to 0 or to something unrelated | Not your value. It only matched by chance. |

### When the Game Keeps a Larger Number Than It Shows

Some games keep their numbers a fixed number of times larger than they show them. The screen says 500 gold, and the memory holds 50000000: 100000 times as much. Games do that to have decimals without using decimal numbers: the 50000000 can also be 50012345, which is 500.12345 gold, and the screen leaves off what comes after the point.

**Finding such a number.** A scan for what the screen shows finds nothing, or nothing that works. Scans look for what is in memory, so scan for the number as the game keeps it: try the number on the screen times 10, 100, 1000 and so on, as a **4-byte** and as an **8-byte whole number**. If the screen leaves decimals off, the number in memory is a bit more than that: use **Between…**, for 500 gold and 100000 times for example from 50000000 to 50099999. With **Unknown starting value**, followed by **Increased** and **Decreased**, you don't need to know how many times larger it is, and you can work that out from the first address that behaves.

**Telling CaelBit.** Select the entry, click **Edit…** and type how many times larger the number in memory is under *Multiplier*, here `100000`. The box further down shows at once what the entry will show. To give several entries a multiplier together, select them, right-click and choose **Multiplier…**. To take it away, empty the box.

From then on the table speaks the game's numbers, and only the memory holds the large ones:

- The **Value** column shows `500`, and when you type `700`, the game gets 70000000. Point at the value, and its hint says what is in memory. The **Type** column says the multiplier after the type: `8 bytes ± ×100000`.
- **Decimals work**, also for a whole number in memory: `12.5` becomes 1250000. What you type is rounded to the nearest number the game can keep. The table shows every decimal that counts, so a value can read `512.73941` where the game's screen says 512.
- **Set value…**, the entry's *Step*, its hotkeys and the names for its values are all the game's numbers: **Increase by** `100` adds 100 gold. Numbers you typed there before you set the multiplier are not converted, so look at them once.
- **Freezing** keeps the exact number that is in memory.
- A number that is too large for the entry is refused, and the message says the largest one it can hold.
- Linked copies share the entry's multiplier. Entries can be linked only when theirs are the same.

A multiplier can be any number above 0, with at most 15 digits. One below 1 is for a game that keeps a smaller number than it shows: with `0.01`, an entry whose memory holds 0.5 shows 50, for a game that says 50%. Only numbers can have a multiplier, not text, and an entry with one can't be shown as hex.

Everything outside the table stays with the number in memory: scans and their results, the memory viewer, the pointer scan, and the scripts of extensions.

### Making an Entry Work After a Restart (Pointer Scan)

Most values move to a new address every time the game starts, so a plain address stops working. A **pointer chain** fixes that.

1. Find the value with the scanner as usual.
2. Select the result and click **Pointer scan…**. The **Pointer scan** tab opens with the address filled in.
3. Click **Start pointer scan**. This can take a while and may find thousands of chains.
4. Close the game and start it again. Find the value with the scanner again; it will have a new address.
5. Under **After restarting the game**, paste the new address and click **Filter**. Only chains that still lead to your value are kept. (Or type the current value and filter by value.)
6. Repeat after another restart or two, then click **Add to table** on one of the remaining chains. Shorter chains, with fewer steps and small offsets, tend to be the most reliable.

If nothing is found, try **Max steps** 5 or 6, or a **Max offset** of 2000–4000. If the game has more than one program file, put the game's `.exe` in **Only start in** to speed things up.

**Keep the results between restarts.** Click **Save results…** after the scan (and after each filter) to save the chains to a `.caelbit-ptr` file. After restarting the game, and even after closing CaelBit, click **Open results…**, choose the game again and carry on filtering. A **● not saved** mark shows when the results have changed since you last saved them. CaelBit asks before a new pointer scan or opening a file would replace unsaved results, and when you close it.

### Looking Around in Memory (Memory Viewer)

Values that belong together usually sit next to each other in memory: your gold might be followed by silver, then your level. The **Memory** tab shows the memory around an address, live.

- Right-click an entry, a scan result, a linked copy or a pointer chain and choose **Browse memory here**. Or type an address in the box at the top, like `1F2A3B4C5D0` or `Game.exe+1A2B3C`, and press **Enter** (any address syntax works).
- **Show as** picks how to read the memory: **Bytes (hex)** shows 16 bytes per row plus the same bytes as text; the number types show one value per row. The address you opened is underlined, and **Offset** says how far each row is from it (in hex), which helps when you add the neighbours to the table.
- Numbers that change while you watch flash red.
- Double-click a value (or select it and press **Enter**) to change it. In **Bytes** you type hex bytes, like `FF` or `64 00 00 00`, written from that address on. A notice offers **Undo**.
- The panel on the right shows the selected address as every type at once, as text, and as a pointer. Its **+** buttons add the address to your table as that type, and **Follow** jumps to where a pointer points. **◀ Back** returns to where you were.
- Scroll with the mouse wheel, **Page Up** / **Page Down** or the ▲ ▼ buttons. `??` means that memory can't be read (nothing is there).

### Hotkeys

Open an entry (**Edit…**) and click **+ Add hotkey**. Click **Record** and press the key combination, or type it, like `Ctrl+Shift+F1`. Then choose what it does:

- **Freeze on/off**, **Freeze**, **Unfreeze** (the entry is frozen the way its *When frozen* setting says)
- **Set to** a value
- **Increase by** / **Decrease by** an amount (the entry's *Step* is used if you leave the amount empty)

Hotkeys work while the game is in front. They are ignored while CaelBit's own window is in front, so typing in CaelBit never sets them off. A key you are still holding down when you switch to the game doesn't count either, until you let go of it and press it again. The keys still reach the game.

To see every entry's hotkeys in the table, switch on the **Hotkeys** column (**Columns…** above the table).

Key names you can type: `A`–`Z`, `0`–`9`, `F1`–`F24`, `Num0`–`Num9`, `NumAdd`, `NumSubtract`, `NumMultiply`, `NumDivide`, `NumDecimal`, `Space`, `Enter`, `Tab`, `Backspace`, `Escape`, `Insert`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Up`, `Down`, `Left`, `Right`, `Pause`, `CapsLock`, `ScrollLock`, `NumLock`, `PrintScreen`, `;`, `=`, `,`, `-`, `.`, `/`, `` ` ``, `[`, `\`, `]`, `'`, `MouseMiddle`, `Mouse4`, `Mouse5`. Modifiers: `Ctrl`, `Shift`, `Alt`.

### Keeping CaelBit on Top of the Game

Click the pin at the top right, between **Import .CT…** and **⚙** (or press **Ctrl+Shift+P**), and CaelBit's window stays on top of all the others, also while you click in the game. The pin is lit while it is on. Click it again to let go. CaelBit remembers it for the next time it starts.

This works with a game that runs in a window or in borderless full screen (often called *borderless* or *windowed full screen* in the game's video settings). A game in exclusive full screen has the whole screen to itself and covers every window. If CaelBit disappears behind a game, switch the game to borderless.

### Tables

- **Open…** at the top opens a table that you saved or that someone gave you (**Ctrl+O**). While your table is empty, as it is when CaelBit has just started, there is also a large **Open a table…** button where the entries will be.
- **Save** writes the table to its file. A table file is a `.toml` file: plain text, so you can open it in Notepad. **Save as…** first asks which kind of file you want, in a small menu under the button: a table file (`.toml`), or one file with the table's extensions in it (`.zip`; see [One-file tables](#tables)). **Open…** shows both kinds together.
- **Table details** (click the table name at the top) holds the table's name, the game's program file, the table's version and notes. When the program file is set, CaelBit suggests that program in **Choose a program**. Saving a table while a game is attached fills in the program file for you if it's empty.
- **Tables and games find each other.** When you open a table and its game is already running, CaelBit asks whether to attach to it. When you attach to a game, CaelBit offers to open the table you last opened or saved for that game. It always asks first, and nothing happens when CaelBit starts or when a game starts. Turn either question off with the **⚙** (Settings) button at the top right, where you can also make CaelBit forget which tables go with which games.
- **Columns.** The table shows five columns unless you choose others: **Freeze**, **Name**, **Type** (how the value is stored, and the entry's multiplier if it has one), **Value** and **Notes**. Two more can be switched on: **Address** (where the value is) and **Hotkeys**. Click **Columns…** above the table, or right-click the column headings, and tick the ones you want. The list stays open while you tick; **Esc** or a click anywhere else closes it. Every column can be switched off except Name, because the group headings are in it.
  - **Another order.** Drag a column's heading to the left or to the right. A line shows where the column will go when you let go; **Esc** leaves it where it was. You can also right-click a heading and choose **Move … to the left** or **Move … to the right**.
  - **Wider or narrower.** Drag the line after a column's heading. Double-click the line and that column has its usual width again. The last column has no line: it takes the room that is left. (Freeze always has the same width, so when Freeze is last, that is the column before it.) When the columns need more room than the window has, the table scrolls sideways.
  - **Back to the usual columns, order and widths** is the last line of the same list.
  - **When something is cut off,** point at it. A name, a value or an address that doesn't fit in its column is shown whole in a box, the same kind of box that shows an entry's notes. Pointing at a type says it in full words.
  - **CaelBit remembers** your columns, their order and their widths the next time it starts. They are yours, not a table's: they are kept with the other settings and are the same for every table you open.
- **Changing a value.** Click the value, type the new one, and press **Enter** or click anywhere else. **Esc** leaves it as it was. If you click away without having changed the number, nothing is written to the game.
- **Grey entries.** When the game doesn't have a value right now, its entry is grey and shows `??`. The health of a fifth party member, for example, is only there while the party has five. There is nothing to change then, so its value and its **Freeze** box can't be clicked. Point at the `??` and the hint says what is missing. The entry comes back by itself as soon as the game has the value.
  - You can still select, edit, move and delete a grey entry, because that only changes the table.
  - An entry that was frozen before it went grey stays frozen, and the freeze goes on when the value is back. Untick **Freeze** if you don't want that.
  - When you change or freeze several entries at once, the grey ones are left alone, and CaelBit says how many that were.
- **Changing text or bytes.** Only what you type is written. `FF` in an entry of 16 bytes changes the first byte and leaves the other 15 as they are. A text that is shorter than the entry gets a zero after it, which is how a game knows where a text ends, and what comes after that stays as it is. What you type is cut off at the entry's length, which you can set in the editor.
- **Names for values.** Some numbers stand for something: 0 is *Off* and 1 is *On*, or 4132 is the *Iron sword*. An entry can carry names for its numbers. The table then shows the name where the number was, with a small arrow after it.
  - **Giving the names.** Select the entry, click **Edit…**, and under *Names for its values* click **+ Add a name** for each one: the number on the left, its name on the right. Only numbers can have names, not text.
  - **Changing the value.** Click the value, and the names appear in a list under the box. Click a name to set it. Or type: the list narrows to the names that have what you typed in them, the first one is marked, and **Enter** takes it. The **↑** and **↓** keys move through the list.
  - **Any other number can still be typed.** Type it and press **Enter**, as for an entry without names. A number that has no name is shown as a number.
  - **The number behind a name.** Point at the value, and its hint says the number.
  - **One list for several entries.** In the editor, type a name for the list under *Name of this list*. Another entry gets the same list when you type or choose that name in its editor. The list then belongs to the table: changing it in one entry's editor changes it for every entry that uses it, and the editor says how many those are. Without a list name, the names belong to that one entry.
  - **A name also works wherever you type a value for the entry:** in **Set value…**, and as the value of a **Set to** hotkey.
  - The names are listed in the order of their numbers, and they are saved with the table.
- **Notes:** every entry can have notes: what the value does, what to set it to, anything you want to remember. Write them in the editor (**Edit…**, under *Notes*); they can be long and have several lines. The table's **Notes** column shows the start of them on one line. Point at a note and, after a moment, a box shows the whole text. Notes are saved with the table.
- **Groups:** give entries the same *Group* name in the editor, or right-click them and choose **Group**, to show them together under a heading. A table opens with every group folded (closed, so only the heading shows), which makes a long table a short list of headings to begin with. Click a heading to unfold the group, or to fold it again. To fold every group at once, click the small arrow at the left of the **Name** heading; when no group is open, the same arrow unfolds them all. The right-click menu of a group heading, and of the empty part of the table, has both as **Collapse all groups** and **Expand all groups**. A group is shown once, where its first entry is, and its entries stay in the order you gave them; CaelBit doesn't sort them. The **▲** and **▼** buttons above the table move the selected entry one place among the entries it is shown with. An entry that is in no group steps over a whole group at a time.
  - **Groups inside groups.** A group name can be a path: the names from the outside in, with a `/` between them. `Character 1 / Abilities` is the group *Abilities* inside the group *Character 1*. Spaces around the `/` don't matter. Each level gets its own heading, set a step further in than the one it is inside. Inside a group, the groups it holds come first and its own entries after them, like folders before files. The number on a heading counts the group's own entries only: what is in the groups inside it is counted on their headings, and a group that holds nothing but other groups has no number. Folding a group hides everything inside it.
  - **The tick box on a heading** freezes everything in the group at once, the groups inside it included, each entry in its own way (its *When frozen* setting). Unticking it unfreezes them all. The box is ticked when every entry in the group is frozen and empty when none is. When only some are, it shows a dash, and a click freezes the rest. Grey entries that aren't frozen don't count here.
  - **The heading's right-click menu** works on everything in the group as well: select, freeze, set one value for all. **Rename group…** changes the name of that one level for everything inside it, and **Ungroup** takes that one level away, so what was directly in the group moves up a level (ungrouping *B* turns `A / B / C` into `A / C`).
  - **A table always opens folded.** Every group starts folded, at every level, each time a table is opened. Which groups you have open is not saved with the table, and folding or unfolding never counts as an unsaved change. A group that appears while you work, because you put an entry into a new group, starts open so you can see it. The groups a Cheat Engine import brings in start folded.
- Keep extensions in the same folder as the table. CaelBit stores their paths relative to the table, so you can move the whole folder, or pack it into a one-file table to share it. When you open a table that comes with extensions, CaelBit asks the first time which of them to turn on, and remembers your answer (see [Extensions](#extensions)).
- **A table's version.** A table can carry a version of its own: a whole number, 1 for the first one you hand out, 2 for the next. Set it under *Version* in **Table details**. CaelBit shows it after the table's name at the top ("My game · v3"), in the Log when the table is opened, and in the question about the table's extensions. CaelBit never changes it by itself: raise it when you hand out a changed table. A higher number is a newer table, and that is all it says. The version is kept inside the table file. CaelBit puts it into the name it suggests for a one-file table, and never reads one out of a file's name.
- **One-file tables.** A table that comes with extensions is several files: the table, and each script. To hand it to someone else, pack it into one. A *one-file table* is an ordinary `.zip` file that holds the table, the extensions it lists and the readmes it lists. Whoever gets it picks that one file in **Open…** and has everything. CaelBit reads the zip where it is: nothing is unpacked onto your disk.
  - **Packing.** With the table open, click **Save as…** and choose **One file, with its extensions (.zip)…**. The file gets the table, every script the table lists and every readme the table lists (see [Readmes](#readmes)). Nothing else from the folder goes in, so notes you keep next to the table for yourself stay with you. A script the table lists from another folder goes in under its file name. If a readme the table lists isn't there, or is one CaelBit couldn't show (too big, or not text), CaelBit says which one and saves nothing. CaelBit suggests the table file's name with the table's version after it: `my-game-v3.zip` for version 3 of `my-game.toml`. The files inside keep their names.
  - **Using one.** A one-file table works like any other table. **Save** writes the whole file again: CaelBit puts the table in, and leaves the scripts and the text inside, such as the readmes, as they are. In the Extensions tab an extension is shown with its script's name and the file it is in. **Add** copies the script you pick into the file at the next Save. **Remove** takes a script out of the file at the next Save, and the extension's readme with it unless something else in the table names the same readme; neither has a file of its own that would stay, so unpack the table first if you want to keep them. **Reload** reads the script out of the file again. CaelBit remembers a one-file table for its game like any other table.
  - **Unpacking.** A script can't be edited inside the zip. To change one, click **Save as…**, choose **Table file (.toml)…** and pick an empty folder. The table goes there, and its scripts and text files next to it. Unpacking never writes over a file: if one of them is already there, CaelBit says which and writes nothing. From then on you are working with the unpacked table: edit a script in any text editor and click **Reload**.
  - **Making one without CaelBit.** Any program that makes zip files will do, and so does Windows itself: select the table file and its scripts, or the folder they are in, right-click, and choose **Compress to ZIP file**.
  - **What CaelBit accepts in one.** Only text: files that end in `.toml`, `.rhai`, `.md` or `.txt`. Exactly one table file, at the top of the zip or in the one folder that holds everything. Every script the table lists has to be inside, and no path inside may lead out of the zip. At most 500 files, and 100 MB once unpacked. A zip that breaks one of these rules is not opened at all, and CaelBit says what is wrong with it. A zip of a whole working folder is therefore refused when the folder holds anything else, a picture for example: pack with **Save as…**, or compress only the files that belong.
  - Versions older than 0.11.0 can't open a one-file table. Unpack the zip with Windows (right-click, **Extract All…**) and open the `.toml` file inside.

### Importing Cheat Engine Tables

Click **Import .CT…** and pick a Cheat Engine table. Its entries are added to your current table.

What comes across: names, addresses (including `"game.exe"+1234`), pointer offsets, value types, groups (groups inside groups stay that way), "show as hex", and hotkeys that freeze, unfreeze, set, increase or decrease a value.

What doesn't: **Auto Assembler scripts** (code injection, often the "infinite health" style cheats) and **Lua** code. CaelBit tells you how many were skipped. Some `.CT` files are zipped: extract them first.

### Address Syntax

You can type these anywhere an address is asked for:

| You type | Meaning |
|---|---|
| `1F2A3B4C5D0` or `0x1F2A3B4C5D0` | A plain address |
| `Game.exe+1A2B3C` | 1A2B3C bytes into the module `Game.exe`. Survives restarts, but not always game updates. |
| `"My Game.exe"+10` | Use quotes for module names with spaces |
| `[Game.exe+1A2B3C]+18` | Read the pointer stored at `Game.exe+1A2B3C`, then add 18 |
| `[[Game.exe+1A2B3C]+40]+18` | Two steps; the same as address `Game.exe+1A2B3C` with offsets `40`, `18` |
| `PlayerPtr+80` | A name registered by an extension (see `register_symbol`) |

All numbers in addresses and offsets are hexadecimal. You can use `+`, `-` and parentheses.

## The table file format

A table is a [TOML](https://toml.io) file. Here is every option (see `examples/example-table.toml` for a complete file):

```toml
format = 1                      # always 1 for now
name = "My game"
version = 3                     # optional: the table's own version, a whole number from 1 up.
                                # Raise it when you hand out a changed table
process = "Game.exe"            # optional: the program this table is for
notes = "Anything you like"     # optional
readme = "my-game.md"           # optional: the table's readme, a Markdown file in the table's
                                # folder that says how the table is used. See "Readmes"

[[entry]]                       # one block per entry
name = "Silver"
type = "u32"                    # u8 i8 u16 i16 u32 i32 u64 i64 f32 f64 string utf16 bytes
address = "Game.exe+5A1F20"     # see "Address syntax"
offsets = ["0x40", "0x18"]      # optional pointer chain, applied in this order
copies = ["4E3099541A0", "[Game.exe+5A2000]+18"]  # optional: other places with the same value, written together
group = "Player / Stats"        # optional. A "/" puts a group inside another one: this is the
                                # group "Stats" inside the group "Player". Plain "Player" works too
hex = false                     # optional: show the value in hexadecimal
multiplier = 100                # optional, numbers only: how many times larger the number in memory
                                # is than the game's. With 100, an entry whose memory holds 50000
                                # shows 500, and typing 500 writes 50000. Any number above 0, with
                                # at most 15 digits. Step, hotkey values and names are then the
                                # game's numbers too. Never together with hex = true
step = "1000"                   # optional: amount for increase/decrease hotkeys
freeze = "no_drop"              # optional: what freezing does to a number. "hold" (keep it at one
                                # value, the default), "no_drop" (it may rise, and is put back when
                                # it falls) or "no_rise" (it may fall, and is put back when it rises)
length = 32                     # only for string / utf16 / bytes: size in bytes
notes = "..."                   # optional: shown in the table's Notes column; can be long
list = "Weather"                # optional: the name of a list of names for values, one of the
                                # [[list]] blocks below. Several entries can name the same list

[[entry.hotkey]]                # optional, any number
keys = "Ctrl+F1"
action = "increase"             # toggle_freeze freeze unfreeze set increase decrease
value = "500"                   # for set; amount for increase/decrease

[entry.values]                  # optional: names for this entry's values that are its own,
0 = "Off"                       # written number = "name". The table shows the name where the
1 = "On"                        # number was. (An entry needs only one of "list" and these;
"0.5" = "Half"                  # with both, its own names are used.) A number with a point in
                                # it goes in quotes

[[entry]]                       # an entry found with a byte pattern instead of an address
name = "Health"
type = "f32"
offsets = ["0x40", "0x1C"]

[entry.pattern]
bytes = "48 8B 05 ?? ?? ?? ?? 48 85 C0"
module = "Game.exe"             # where to search (recommended)
rip_disp = 3                    # optional: read a 4-byte distance at this byte of the match...
rip_end = 7                     # ...measured from the end of the instruction (default rip_disp + 4)
add = "0x10"                    # optional: added at the end

[[list]]                        # optional, any number: names for values that entries can share
name = "Weather"                # what entries call it: list = "Weather"

[list.values]                   # number = "name", as in an entry's own names
0 = "Clear"
1 = "Rain"

[[extension]]                   # optional, any number: a script that belongs to this table
file = "my-game.rhai"           # relative to the table's folder
name = "My game"                # optional: what CaelBit calls the extension (otherwise it is the
                                # file's name without its ending)
about = "Finds the player."     # optional: one line that says what it does
readme = "my-game-script.md"    # optional: this extension's readme, like the table's
needed = true                   # optional: the table's entries can't work without this one

[[extension]]
file = "my-game-extras.rhai"
```

Value types: `u` = whole number (unsigned, zero or more), `i` = can be negative, followed by the size in bits; `f32` = float, `f64` = double; `string` = text; `utf16` = "wide" text (2 bytes per letter); `bytes` = raw bytes shown in hex.

Names for values are for numbers only. A number is written the way numbers are written anywhere in a table file: `16`, or `0x10` for hexadecimal, whether or not the entry is shown in hex. The names may be written in any order: CaelBit lists them in the order of their numbers, and writes them that way when it saves. A `[[list]]` that no entry names is left out when the table is saved.

### Extensions

An extension is a script written in [Rhai](https://rhai.rs/book/), a small scripting language with a JavaScript-like look. Start from `examples/example-extension.rhai`.

**Turning one on:** in the **Extensions** tab, click **+ Add extension…**, pick the `.rhai` file, then click **Turn on**. CaelBit asks you to confirm the first time in each session. **Reload** reads the script again after you edit it. An extension can come with a readme that says how it is used; its card then has a **Readme** button (see [Readmes](#readmes)).

**When a table comes with extensions.** A table file can list the extensions that belong to it, and say for each one what it is called, what it does, and whether the table's entries need it. The first time you open such a table, CaelBit asks which of them to turn on. The question lists the extensions, each with a tick box that is ticked to begin with: untick the ones you don't want. An extension the table needs can't be unticked there. The buttons are **Turn on** and **Not now**. You stay on the Table tab either way, and the Log says which extensions were turned on and which couldn't be. If no program is chosen yet, an extension is simply switched on, and it finds the game as soon as you choose it.

- **CaelBit remembers what you chose**, for each table: which of its extensions are on and which are off. The next time you open the table they are put back that way, with no question. Turning an extension on or off with the button on its card in the Extensions tab is remembered the same way. **Reload** is not a choice and changes nothing that is remembered. **Not now** chooses nothing, so the question comes again the next time.
- **It goes by the table, not by the file.** CaelBit knows a table by its name and the program it is for. A copy in another folder, the table as a folder and as a one-file table, and the next version of the table in a new file all share what you chose. A new version asks only about an extension that is new in it, or whose script has changed, and says that the others stay as you left them.
- **A script that has changed is asked about again.** CaelBit keeps a fingerprint of each script's text with your choice. An extension you turned on comes on by itself only while its script is still the same text. When it isn't, the question lists it again and says that the script has changed. An extension you turned off stays off, whatever its script says now.
- Tick **Always turn extensions on when I open a table** before you click **Turn on**, and CaelBit stops asking: from then on it turns on every extension of a table you open, except one you turned off for that table.
- Settings (**⚙**) has the same choice, under *When you open a table that comes with extensions*: **Ask whether to turn them on** (what CaelBit does unless you change it), **Turn them on**, or **Leave them off**. With **Leave them off** nothing is turned on when a table is opened, whatever you chose before, and you turn each one on in the Extensions tab yourself.
- This happens only at the moment you open a table: with **Open…**, or when CaelBit offers a table for a game and you accept. Nothing is turned on when CaelBit starts or when you choose a program.
- Extensions are turned on in the order the table lists them. One that others build on goes first in the table.
- **A script on another computer is not read.** A table can come from anyone, and one that lists a script at a network address (`\\server\folder\script.rhai`) would make Windows sign in to that computer. CaelBit refuses UNC, device, reserved-name, NTFS Alternate Data Stream, and symlink paths before opening them. Copy the script into the table's folder and add it from there.
- **An extension the table needs** can still be turned off in the Extensions tab, where its card says that the table needs it.
- **When an extension is turned off, the names it gave go with it.** An entry whose address starts from a name an extension registered (`register_symbol`) shows no value and can't be changed until that extension is on again.

**What extensions can and can't do.** They can read and change the attached program's memory, search for byte patterns, follow pointers, add controls to the Extensions tab (buttons, switches, text boxes, lines of text, and lists to pick from), bind hotkeys and write to the log. They **can't** open files, use the internet or start programs: Rhai has no functions for that, `import` and `eval` are switched off, and every call is limited so a mistake can't freeze CaelBit: to 2 million steps, and to 10 seconds. What CaelBit calls by itself over and over (`on_tick`, and the functions behind a `ui_label` and a picker's button) has 2 seconds. Freezing goes on while a script is busy. Even so, a bad script can crash a game or ruin a save, so only turn on scripts from people you trust.

**How a script runs:**

- The top level of the file runs once when you turn the extension on. Create your controls there. They are shown in the order you add them, one after another; a line of text (`ui_label`) has a row of its own. When an extension has controls for different things, call `ui_section("Party")` before the ones that belong together: they get a block of their own under that title, so a line of text about items doesn't end up next to the buttons for health. Controls added before the first `ui_section` stay on top, without a title.
- `on_attach()` runs when CaelBit attaches to a program (and right away if it already is).
- `on_detach()` runs before CaelBit detaches, or when the program closes.
- `on_tick()` runs every 100 ms while the extension is on and a program is attached.
- `this` is an object map for keeping values between calls (`this.count = 1`). **A helper function that uses `this` must be called as `this.helper()`**, not `helper()`, or it won't get `this`.
- If a function raises an error, the message goes to the **Log** tab. An error in `on_tick` turns the extension off, and so does an `on_tick` that takes longer than 2 seconds. A function behind a `ui_label` or a picker's button that takes that long isn't called again until you click **Reload**.
- A name given with `register_symbol` belongs to the extension that gave it, and is gone again when that extension is turned off. Another extension of the same table can build on it with `resolve("PlayerPtr")`, which raises an error while nothing has given the name: catch that with `try { … } catch { … }` and say what is missing. If two extensions that are on give the same name, the one given last is used, and the Log says so.
- Rhai reserves some words you can't use as function names, such as `new`, `match`, `default`, `call`, `print`, `go`, `spawn` and `thread`.

**A list to pick from.** When the user has to choose one thing out of many (an item, a place, a character), give them a *picker* instead of a box to type a name into. A picker is a button that shows the current choice. Clicking it opens a list with a search box: typing narrows the list to the rows that have every word typed, in any order, and a click or Enter picks a row.

```
ui_picker("Item to get", "item_rows", "item_picked");

// CaelBit calls this every time the list is opened, so the list is always up to date.
fn item_rows() {
    [
        "Rope",                                          // a row can be a text...
        ["Scroll of Light", "scroll-light"],             // ...or a text and a key...
        ["Potion of Healing", 0x1F2A3B4C5D0, "potion"],  // ...or a text, a key and a note
    ]
}

// Called with the key of the row that was picked.
fn item_picked(key) { log(`picked ${key}`); }
```

- **A row** is a text, or `[text, key]`, or `[text, key, note]`. The text is what the row shows. The note is a short second piece shown dimmer beside it, such as `"potion"`; the search looks through it too. The key is what your function is called with when the row is picked: a whole number, a decimal number or a text. A number comes back exactly as you gave it, however large, so an address is a fine key. A row that is only a text is its own key.
- **A second line.** A fourth part, as in `[text, key, note, "second line"]`, is shown under the row's text, smaller and dimmer: use it to say what a choice does. The search looks through it too, and pointing at a row shows all of a line that is cut off. When one row of a list has a second line, every row gets the height for one. Leave the note as `""` when you only want the second line. (Version 0.15.0 or newer.)
- **A row that can't be picked.** Give it `false` as its key, as in `[text, false, "why not"]`: CaelBit shows it greyed out and doesn't let it be picked. It is still found by the search, so people can see that it is there and why they can't have it now. (Version 0.15.0 or newer.)
- **What the button shows.** With three arguments, as above: the text of the row that was picked last, and **Choose…** until something is picked. With a fourth, `ui_picker(label, "rows_fn", "pick_fn", "text_fn")`, the button shows what `text_fn()` returns, and `""` shows **Choose…**. Use that when the choice has a starting value, or can change without the picker (after a button replaced an item, say). CaelBit calls `text_fn()` when the extension is turned on, after any of its controls was used, and twice a second while a program is attached, like the function of a `ui_label`. It also runs while no program is attached, so check `is_attached()` in it before reading memory.
- **Labels read on from one control to the next.** `ui_picker("Replace", …)`, then `ui_picker("with", …)`, then a button say *Replace … with …* on one line. The label can be `""`.
- **Long lists.** Thousands of rows open and narrow without a wait. A list shows 20,000 rows at most: a longer one is cut there, and both the list and the Log say so. Make a long list in one go with `map`, as in `items.map(|it| [it.name, it.address, it.kind])`. Adding the rows one at a time with `push` takes about a second for 20,000 of them, because the script engine measures the whole list after every `push`. One list in a script can hold 100,000 items, where a row counts as one item plus one for each of its parts, and its texts can add up to about a million letters.
- If one of the picker's functions raises an error, or gives a row of another shape, the message goes to the **Log** tab and nothing is picked.
- A script that calls `ui_picker` needs version 0.9.0 or newer. An older version doesn't know the function, and the script doesn't load there. If it should load in both, put the call in `try { … } catch { … }` and add a text box with `ui_number` in the `catch` part.

**Functions you can call:**

| Function | What it does |
|---|---|
| `log(text)`, `warn(text)` | Write a line to the Log tab |
| `read_u8/i8/u16/i16/u32/i32/u64/i64(addr)` | Read a whole number |
| `read_f32(addr)`, `read_f64(addr)` | Read a decimal number |
| `read_ptr(addr)` | Read a pointer (4 or 8 bytes, matching the program) |
| `read_bytes(addr, len)` | Read raw bytes (a blob) |
| `read_string(addr, max)` | Read text up to the first zero byte (at most `max` bytes) |
| `write_u8/i8/u16/i16/u32/i32/u64/i64(addr, n)` | Write a whole number |
| `write_f32(addr, x)`, `write_f64(addr, x)` | Write a decimal number |
| `write_bytes(addr, blob)`, `write_string(addr, text)` | Write raw bytes or text (no zero byte added) |
| `is_attached()` | `true` while a program is attached |
| `pointer_size()` | 8 for 64-bit programs, 4 for 32-bit ones |
| `module_base(name)`, `module_size(name)` | Where a module starts and how big it is |
| `resolve(expr)` | Work out an address written in the address syntax, like `"[Game.exe+10]+8"` |
| `follow(base, [offsets])` | Follow a pointer chain: at each offset, read the pointer at the current address, then add the offset |
| `find_pattern(module, pattern)` | First match of a byte pattern in a module (`""` = all modules); 0 if not found |
| `find_pattern_all(module, pattern)` | All matches (up to 10,000), as an array |
| `rip_target(addr, disp, end)` | For x64 code like `mov rax,[rip+…]`: reads the 4-byte distance at `addr+disp` and returns `addr+end+distance` |
| `register_symbol(name, addr)` | Make `name` usable in table addresses, like `[PlayerPtr]+80`, and in `resolve`. The name stays while the extension is on. |
| `hex(n)` | `"0x1A2B"`-style text |
| `ui_button(label, "func")` | A button that calls `func()` |
| `ui_toggle(label, "func")` | A switch that calls `func(on)` with `true` or `false` |
| `ui_number(label, "func")` | A text box with a Set button that calls `func(text)` |
| `ui_label(label, "func")` | A line of text showing what `func()` returns, refreshed twice a second |
| `ui_section(title)` | Starts a *section* in the Extensions tab with `title` above it |
| `ui_picker(label, "rows_fn", "pick_fn")` | A *picker* button opening a searchable list (`rows_fn()` -> `pick_fn(key)`) |
| `ui_picker(label, "rows_fn", "pick_fn", "text_fn")` | The same, with the button showing what `text_fn()` returns |
| `bind_key("Ctrl+F1", "func")` | A hotkey that calls `func()` |

Rhai's own functions are available too, such as `parse_int`, `parse_float`, `to_string`, string and array functions, and maths. See the Rhai book: <https://rhai.rs/book/>

### Readmes

A table can take some explaining, and so can an extension. Whoever makes one can write down how it is used in a *readme*: a text file that comes with the table. CaelBit shows it in a window of its own, so nobody has to go looking for it.

- **Reading one.** A table that has a readme has a **Readme** button next to its name at the top. An extension that has one has a **Readme** button on its card in the **Extensions** tab. Both are in the right-click menus too: of an extension's card, and of the empty part of the table. When you open a table and CaelBit asks about its extensions, the question offers the readmes as well, so you can read what an extension does before you turn it on. A table or an extension without a readme has no button.
- **Nothing opens by itself,** and reading a readme changes nothing. **Close** or **Esc** shuts the window. Its text can be selected and copied.
- **Links.** A link in a readme is shown as its text, followed by the address it leads to, written out. CaelBit opens nothing. To follow a link, click **Copy address** and paste the address into your browser, if you trust it.
- **Writing one.** A readme is a Markdown file (its name ends in `.md`) in the table's folder, or in a folder inside it. The table file says which file it is: a line `readme = "my-game.md"` among the table's own lines names the table's readme, and the same kind of line in an `[[extension]]` block names that extension's (see [The table file format](#the-table-file-format)). Several of them can name the same file. You write these lines in the table file with a text editor, and CaelBit keeps them when it saves the table.
  - **While you write,** click **Readme** again to see the file as it is now: for a table in a folder, CaelBit reads it from the disk every time.
  - **What CaelBit draws:** headings (`#` to `######`), paragraphs, **bold**, *italic*, `code` inside a line and in blocks, lists with bullets and with numbers (one inside another too), quotes (`>`) and lines across (`---`). Nothing else is drawn: a picture and HTML are shown as the text you typed, and so is a table, its rows one under the other. Nothing in a readme is ever loaded from anywhere, and nothing in it can run.
  - **When something is wrong with the line,** the button is still there and the window says what it is: the file isn't there, it is outside the table's folder, it isn't a `.md` file, or it is bigger than a readme can be (512 KB).
  - **Saving the table somewhere else.** When **Save as…** writes a table file into another folder, CaelBit copies the readmes the table lists into that folder as well, so the buttons keep working there. It never writes over a file that is already there. A table's scripts are not copied: they stay where they are, as before.
- **In a one-file table,** the readmes the table lists are packed with it, and CaelBit reads them out of the zip (see [Tables](#tables)).

### Letting Claude Use CaelBit

Claude is an AI assistant made by Anthropic. CaelBit can let Claude work in the CaelBit you have open: choose the game, scan for values, add them to the table, change and freeze them, and run pointer scans. Claude does this in the background, so you keep your mouse and keyboard. It can also open a table for you and turn its extensions on. You see what it does as it happens: the scan results and the table update in the window, and every action is written to the **Log** tab with "Claude" in the source column.

It is **off** until you switch it on.

#### Switch it on

1. Click **⚙** (Settings).
2. Under **Let Claude use CaelBit**, click **Turn on**. It works at once; you don't need to click Save. CaelBit remembers the switch, so it is still on the next time you start CaelBit.

#### Connect the Claude desktop app (once)

1. In the Claude desktop app, open **Settings** and go to **Extensions**. In newer versions it is under **Desktop app**, with a **Manage** button next to Extensions.
2. Click **Advanced settings**, then **Install Extension…**
3. Pick **`CaelBit-for-Claude.mcpb`** from CaelBit's folder. An `.mcpb` file is an *extension* for the Claude desktop app: an add-on that gives Claude a new set of actions. Claude shows what the extension is; click **Install**.
4. Quit and reopen Claude, then ask it something like "check CaelBit's status".

Double-clicking the file does the same on PCs where Windows knows which program the file belongs to; if Windows asks what to open it with, use the steps above. Dropping the file onto a chat doesn't install it: that attaches it to the chat. (Anthropic's steps are at <https://support.claude.com/en/articles/10949351-getting-started-with-local-mcp-servers-on-claude-desktop>.)

The extension holds one small program, `caelbit-claude.exe` (`caelbit-claude` on Linux). Claude starts it when it needs CaelBit. It has no window, it passes Claude's requests to the CaelBit that is open, and it finds that CaelBit by itself, so there is nothing to type in.

#### Connect Claude Code (once)

Claude Code is Anthropic's coding tool that runs in a terminal. In CaelBit's Settings, click **Copy the setup command**, paste it into a terminal and press Enter. The command contains the key (see below), so treat it like a password.

#### What Claude can do, and what it can't

Claude can:

- see which programs are running, choose one, and let go of it
- do a first scan and next scans, undo the last scan, clear the scan, and read the results
- add entries to the table, rename and group them, remove them
- set values and freeze or unfreeze entries, including the one-way freezes
- see the names an entry has for its values, and set a value by its name
- see an entry's multiplier, set one or take it away
- read memory at an address, write a value to an address, and undo its own changes
- run a pointer scan, filter the chains after a restart, and add a chain to the table
- open a table from a file on this PC, a table file or a one-file table
- see the table's extensions and the lines of text they show, turn one on or off, and have CaelBit read its script again after the file was changed
- read the Log

Claude can't save a table, import `.CT` files, add an extension to a table or remove one, use an extension's buttons, switches and lists, set hotkeys or change Settings. You do those in the window.

When Claude opens a table or turns an extension on:

- **Your unsaved changes are safe.** With unsaved changes in the table that is open, CaelBit refuses to open another one and tells Claude to ask you. It also refuses while you have a dialog open in CaelBit or are typing a value.
- **Your choice about extensions counts.** CaelBit does what your Settings say, and puts back what you chose for that table before. Where it would ask you, it turns nothing on, and Claude has to ask you in the chat.
- **What Claude turns on or off isn't remembered as your choice.** The next time the table is opened, it goes by what you chose yourself. CaelBit also keeps offering the table that you opened last for a game, not one that Claude opened.

Changes Claude makes can be put back the same way as your own: right-click the entry and choose **Restore previous value**.

#### Staying safe

- **Only this PC.** CaelBit listens on `127.0.0.1`, so nothing on your network or the internet can reach it.
- **A key.** Every request needs a long random bearer password stored in CaelBit's settings file. **New key** replaces it.
- **Not from web pages.** Requests with a browser `Origin` header are refused.
- **Everything is logged.** The Log tab shows each action Claude took.
- **To shut it,** click **Turn off** in Settings, or close CaelBit.

#### If you can't use the extension

`caelbit-claude.exe` (`caelbit-claude` on Linux) is also in CaelBit's folder, so it can be added by hand in `claude_desktop_config.json` (Settings → Developer → Edit Config), pointing `"command"` to `<install-dir>\caelbit-claude.exe` (for example `D:\\Apps\\CaelBit\\caelbit-claude.exe` with doubled backslashes):

```json
{
  "mcpServers": {
    "caelbit": {
      "command": "D:\\Apps\\CaelBit\\caelbit-claude.exe"
    }
  }
}
```

Save the file, then quit and reopen the Claude desktop app. Other MCP clients can connect using the address and key under **Address, key and port** in Settings.

### Troubleshooting

- **"Access denied" or "Windows refused access"** when choosing a game: run CaelBit as administrator. Games protected by anti-cheat can't be opened, and shouldn't be.
- **Undo scan isn't there:** it only appears after a Next scan, and only the last one can be undone.
- **A frozen entry isn't frozen any more:** the game closed, or another program was chosen. See [Freezing a Value](#freezing-a-value).
- **Undo says that a value has moved in memory:** a save was loaded, or you went to another part of the game. See [Undoing Things](#undoing-things).
- **The Log says the settings file is damaged:** CaelBit starts with the usual settings and keeps the damaged file next to the new one, as `settings.json.damaged`.
- **An entry is grey and shows `??`:** its address can't be read right now, so it can't be changed or frozen. Point at the `??` to see what is wrong.
- **The game crashed after a change:** the address probably wasn't the right one, or the value type was wrong. Restore your save backup and test entries one at a time.
- **A change doesn't stick, or the game puts the old number back:** the game probably keeps copies of the value, or the address you found is only a copy for the screen.
- **Hotkeys don't work:** make sure a program is attached and the game window is in front. If the game runs as administrator, CaelBit has to as well.
- **Settings shows "Problem" next to Let Claude use CaelBit:** another program is using the same port. Open *Address, key and port*, type another port such as `47900`, and click **Use this port**.

### Localization

CaelBit embeds 66 built-in locales completely offline (gzip-compressed at build time): 59 full base catalogs plus 7 sparse regional deltas (excluding `ru` and `he`).

- **Americas & Western Europe:** `en-US` (base), `en-GB` (delta → `en-US`), `en-CA` (delta → `en-US`), `en-AU` (delta → `en-GB`), `es-ES`, `es-419` (delta → `es-ES`), `fr-FR`, `fr-CA` (delta → `fr-FR`), `de-DE`, `de-CH` (delta → `de-DE`, Swiss Orthography without `ß`), `pt-BR`, `pt-PT` (delta → `pt-BR`), `ht`, `nl`, `it`, `ca`, `eu`, `gl`
- **Nordics, Central & Eastern Europe:** `fi`, `sv`, `nb`, `da`, `is`, `uk` (4-form plurals), `pl` (4-form plurals), `cs` (4-form plurals), `sk` (4-form plurals), `hr` (3-form plurals), `sr` (3-form plurals), `sl` (4-form plurals), `ro` (3-form plurals), `lt` (4-form plurals), `lv` (3-form plurals), `hu`, `tr`, `el`, `bg`, `et`, `sq`
- **Middle East, Caucasus & Africa (RTL noted):** `ar` (RTL, 6-form plurals), `fa` (RTL), `ka`, `az`, `sw`, `af`, `am`, `ha`, `yo`
- **Asia (RTL noted):** `ja`, `ko`, `zh-CN`, `zh-TW`, `hi`, `bn`, `ur` (RTL), `ta`, `te`, `mr`, `gu`, `pa`, `kk`, `id`, `ms`, `fil`, `vi`, `th`

In RTL locales (`ar`, `fa`, `ur`), application chrome mirrors while technical tables, address/number/hotkey inputs, raw hex, the memory viewer, and the **Log** stay LTR-isolated.

Open **Preferences → Language** (`Ctrl+,`, identified by a globe icon; **Preferences** sidebar categories and Language/Color Theme/Font pickers are sorted alphabetically for the active locale via `Intl.Collator`) to:

- Switch languages immediately without restarting, or keep **System default** active to follow your OS locale (`language = "system"` in `settings.json`).
- Inspect any catalog load warnings, reload edited catalogs with **Reload Locales**, or open your user folder with **Open Locales Folder**.
- Export a full starter catalog (**Export Translation Template…**, suggested as `caelbit-en-US.json`) or the currently active merged catalog (**Export Current Locale…**) through a localized save dialog.

Place custom `<tag>.json` drop-in catalogs (named by canonical BCP 47 tag, e.g., `fr.json`) in either directory:

- **App-specific:** `%APPDATA%\Cael\CaelBit\locales\` (Windows) / `~/.config/cael/caelbit/locales/` (Linux)
- **Shared publisher (all CaelApps):** `%APPDATA%\Cael\locales\` (Windows) / `~/.config/cael/locales/` (Linux)

All non-English built-in catalogs were initially AI-translated — native-speaker corrections are welcome via issues, pull requests, or local drop-in overrides; see [`app/locales/README.md`](app/locales/README.md).

Built-in `Default` and `High Contrast` theme names are localized in Preferences and the Command Palette, while named palette themes and user `.css` themes keep their names. The **Log** stream, `caelbit-mcp` / `caelbit-claude` MCP tools, raw hex bytes/addresses, and native table/pointer/extension file dialogs remain English-only (only the locale and theme export save dialog titles are localized).

---

## Data Locations

- **Windows settings, locales, fonts & custom themes:** `%APPDATA%\Cael\CaelBit\settings.json`, `locales\*.json`, `fonts\` (`.woff2`, `.ttf`, `.otf`), `themes\*.css`, and `custom.css` (shared drop-in locales: `%APPDATA%\Cael\locales\*.json`; shared drop-in fonts: `%APPDATA%\Cael\fonts\`; shared drop-in themes: `%APPDATA%\Cael\themes\*.css`)
- **Windows WebView2 ephemeral profile base:** `%LOCALAPPDATA%\Cael\CaelBit\WebView2` (`ephemeral-sw-<pid>` / `ephemeral-gpu-<pid>`)
- **Linux settings, locales, fonts & custom themes:** `~/.config/cael/caelbit/settings.json`, `locales/*.json`, `fonts/` (`.woff2`, `.ttf`, `.otf`), `themes/*.css`, and `custom.css` (shared drop-in locales: `~/.config/cael/locales/*.json`; shared drop-in fonts: `~/.config/cael/fonts/`; shared drop-in themes: `~/.config/cael/themes/*.css`)
- **Linux WebKit data location:** `~/.local/share/cael/caelbit/WebKit` (CaelBit runs WebKitGTK in incognito/ephemeral in-memory mode by default)

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+,` | Open Preferences |
| `Ctrl+K` | Open Command Palette (`>` commands, `@` themes, `#` entries/groups) |
| `Ctrl+N` / `Ctrl+O` | New table / Open a table |
| `Ctrl+S` / `Ctrl+Shift+S` | Save / Save As… |
| `Ctrl+Shift+T` | Cycle Theme (`System` / `Light` / `Dark`) |
| `Ctrl+Shift+P` | Toggle Always on Top |
| `F11` | Toggle Fullscreen |
| `F6` / `Shift+F6` | Cycle focus between major panes |
| `Enter` in the scan value box | First scan, or Next scan |
| `Enter` in the table | Set one value for the selected entries |
| `Enter` while typing a value in the table | Set the value (clicking anywhere else does the same) |
| `Esc` while typing a value in the table | Leave the value as it was |
| `Space` in the table | Freeze or unfreeze the selected entries |
| `Ctrl+A` in the table | Select every entry |
| `F2` | Edit the selected entry |
| `Delete` | Delete the selected entries |
| `Shift+F10` or `Menu` | Open the right-click menu for the selected rows |
| **In an extension picker list:** | |
| `Enter` or `Space` on picker button | Open the list |
| Typing | Narrow the list to matching rows |
| `Up` / `Down`, `Page Up` / `Page Down` | Move row highlight |
| `Enter` | Pick the highlighted row |
| `Esc` | Close the list without picking |
| **In the memory viewer:** | |
| Arrow keys | Move selection (`Left`/`Right` step by byte in **Bytes**) |
| `Page Up` / `Page Down`, mouse wheel | Scroll |
| `Enter` or `F2` | Change the selected value |
| `Home` | Back to the opened address |
| `Backspace` or `Alt+Left` | Back to the previous address |
| `Ctrl+G` | Go to address |

---

## Building from Source

You need the latest stable [Rust](https://rustup.rs) toolchain (with `rustfmt` and `clippy`).

### Windows
**Requirements:** Windows 10/11 (`x86_64-pc-windows-msvc` or `aarch64-pc-windows-msvc`), Rust toolchain, Visual Studio 2022 C++ Build Tools (with `rc.exe` from the Windows SDK via `vcvars64.bat`), and optional standalone [Biome](https://biomejs.dev/) CLI (`2.6.12`) for frontend linting.

```powershell
Set-Location C:\path\to\caelbit
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build -p caelbit-core --bin testtarget
cargo test --workspace
cargo build -p caelbit --release
cargo build -p caelbit-mcp --bin caelbit-claude --release
biome lint app/ui/i18n.js app/ui/app.js app/ui/app.css app/ui/base-tokens.css app/ui/chrome.css app/ui/chrome.js app/ui/themes
```

The release binaries are output to `target\release\caelbit.exe` and `target\release\caelbit-claude.exe`. (When cross-compiling with `x86_64-pc-windows-gnu`, `WebView2Loader.dll` is placed alongside `caelbit.exe` and must stay next to it.)

### Linux
**Requirements:** Rust toolchain plus GTK 3, WebKitGTK 4.1, libsoup 3, pkg-config, Fontconfig, librsvg2, libayatana-appindicator3, and OpenSSL development packages:

```bash
# Debian / Ubuntu
sudo apt update && sudo apt install -y \
  libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev pkg-config \
  fontconfig librsvg2-dev libayatana-appindicator3-dev libssl-dev

cd /path/to/caelbit
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build -p caelbit-core --bin testtarget
cargo test --workspace
cargo build --workspace --release
```

Cross-compiling Windows binaries from Linux (`mingw-w64` + `x86_64-pc-windows-gnu`):

```bash
cd /path/to/caelbit
bash scripts/ci/release.sh build
```

### Project Layout

| Folder | What's in it |
|---|---|
| `crates/caelbit-core` | Memory access, scanning, pointer scanning, address syntax, table format, `.CT` import, Rhai extensions, hotkeys, engine detection, path/file hardening |
| `crates/caelbit-app` | Application state, attached process, scans, table, freezing, hotkeys, extensions, appearance settings |
| `crates/caelbit-mcp` | Localhost MCP server, tools, `caelbit-claude` helper binary, Claude `.mcpb` manifest (`bundle`), and interop tests (`interop`) |
| `app` | Tauri v2 desktop window shell, commands, contrast tests (`app/tests`), embedded seed catalogs (`app/locales`), and vanilla HTML/CSS/JS interface (`app/ui`) |
| `app/ui-test` | Browser UI test suite against a mock IPC backend |
| `app/e2e` | End-to-end test suite against `testtarget` |
| `examples` | Example table, readme, and Rhai extension |
| `scripts` | `package.py`, `setup-local.ps1`, `generate-icon.ps1`, and CI/release helper scripts (`scripts/ci`) |
| `CHANGELOG.md` | Version history |
| `THIRD_PARTY_LICENSES.md` | Third-party Rust crate and tooling license notices |

---

## Privacy Policy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

- **Zero telemetry:** CaelBit collects no analytics, usage metrics, crash reports, or personal data, and makes zero background or startup network requests.
- **User-authorized update & repository actions:** The **Check for Updates…** button inside the **About** modal runs only when you explicitly click it, queries GitHub Releases over HTTPS with a short timeout and strict 512 KB cap, and validates release links. External About links (**GitHub Repository**, **View Release on GitHub**, **MIT License**, **SIL OFL 1.1**) show hover URL tooltips and open a confirmation dialog offering **Open in Browser**, **Copy Link**, and **Cancel** (never auto-opening a browser).
- **Local-only state:** All settings, game/table associations, and logs remain locally on your device. WebView profiles default to ephemeral/incognito sessions.
- **Opt-in local MCP server:** When you explicitly switch on **Let Claude use CaelBit**, CaelBit listens only on loopback (`127.0.0.1`) and accepts only requests authenticated with your local bearer key.

---

## Code Signing Policy

Official release binaries are built exclusively via GitHub Actions from [https://github.com/cael-apps/caelbit](https://github.com/cael-apps/caelbit) with SLSA build-provenance attestations (`actions/attest-build-provenance`). Because CaelBit is an open-source, uncommercial project without a paid Authenticode certificate, Windows SmartScreen may display an unknown-publisher warning on first launch; verify the `.sha256` checksum and GitHub provenance attestation before running.

### Team Roles
- **Committers and Reviewers:** Repository administrators of `cael-apps/caelbit` (`@vrabant`). All external pull requests are reviewed by a maintainer before merging.
- **Approvers:** Repository administrators of `cael-apps/caelbit` (`@vrabant`), responsible for approving release builds for signing and provenance.

All accounts with commit, review, or signing-approval privileges enforce two-factor authentication (2FA).

---

## License

MIT License — see [LICENSE](LICENSE) and [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md). CaelBit is not affiliated with Cheat Engine.
