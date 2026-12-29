import os, re, shutil, subprocess, sys, tempfile, time, json
from playwright.sync_api import sync_playwright, expect

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.abspath(os.path.join(HERE, "..", "..", "scripts", "ci")))
import cael_ui_conformance as conf
UI = os.path.join(HERE, "..", "ui")
# /tmp where there is one (the pipeline keeps the screenshots from there); on Windows, the
# user's own temporary folder
TMP = tempfile.gettempdir() if os.name == "nt" else "/tmp"
SITE = os.path.join(TMP, "caelbit-ui-site")
SHOTS = os.path.join(TMP, "caelbit-ui-shots")
shutil.rmtree(SITE, ignore_errors=True)
shutil.copytree(UI, SITE)
shutil.copy(os.path.join(HERE, "mock.js"), SITE)
# The sample readmes the fake back end answers with: each with the pieces the real back end reads
# its Markdown into (readme-samples.json; a Rust test keeps the two the same).
README_SAMPLES = json.load(open(os.path.join(HERE, "readme-samples.json"), encoding="utf-8"))
open(os.path.join(SITE, "readme-samples.js"), "w", encoding="utf-8").write("window.__README_SAMPLES = " + json.dumps(README_SAMPLES) + ";\n")
MOCK_LOCALES = {}
MOCK_LOCALES_META = []
LOCALES_DIR = os.path.join(HERE, "..", "locales")
_locale_files = sorted(f for f in os.listdir(LOCALES_DIR) if f.endswith(".json"))
# Keep en-US first so mock fallback matches backend ordering
if "en-US.json" in _locale_files:
    _locale_files.remove("en-US.json")
    _locale_files.insert(0, "en-US.json")
for _fname in _locale_files:
    _loc_path = os.path.join(LOCALES_DIR, _fname)
    if os.path.isfile(_loc_path):
        _data = json.load(open(_loc_path, encoding="utf-8"))
        _meta = _data.get("_meta", {})
        _code = _meta.get("code") or _fname[:-5]
        MOCK_LOCALES[_code] = _data.get("strings", {})
        MOCK_LOCALES_META.append({
            "code": _code,
            "name": _meta.get("name", _code),
            "native_name": _meta.get("nativeName", _meta.get("name", _code)),
            "dir": _meta.get("dir", "ltr"),
            "fallback": _meta.get("fallback"),
            "source": "builtin",
        })
open(os.path.join(SITE, "mock-locales.js"), "w", encoding="utf-8").write(
    "window.__MOCK_LOCALES_META = " + json.dumps(MOCK_LOCALES_META, ensure_ascii=False) + ";\n"
    + "window.__MOCK_LOCALES = " + json.dumps(MOCK_LOCALES, ensure_ascii=False) + ";\n"
)
html = open(os.path.join(SITE, "index.html"), encoding="utf-8").read()
assert '<script src="app.js"></script>' in html
html = html.replace('<script src="app.js"></script>', '<script src="readme-samples.js"></script>\n<script src="mock-locales.js"></script>\n<script src="mock.js"></script>\n<script src="app.js"></script>')
open(os.path.join(SITE, "index.html"), "w", encoding="utf-8").write(html)
os.makedirs(SHOTS, exist_ok=True)

port = 8765
srv = subprocess.Popen([sys.executable, "-I", os.path.join(HERE, "serve.py"), SITE, str(port)])
time.sleep(0.6)

problems = []
step_no = [0]
def step(name):
    step_no[0] += 1
    print(f"[{step_no[0]:02d}] {name}", flush=True)

def wait_js(page, expr, timeout=5.0):
    # page.wait_for_function compiles strings with eval, which the app's security policy blocks
    end = time.time() + timeout
    while time.time() < end:
        if page.evaluate(expr):
            return
        time.sleep(0.05)
    raise AssertionError(f"timed out waiting for: {expr}")

def calls(page, cmd):
    return page.evaluate(f"window.__MOCK.calls.filter(c => c.cmd === {json.dumps(cmd)})")

def click_file_menu(page, item_id):
    page.click("#btn-menu-file")
    page.click(item_id)

def reload_extension(page, card):
    # Reload turns the extension off and on again, and in between its card is drawn with no
    # controls. The fake back end also shows a changed script at the window's next regular look,
    # which can come before Reload has done anything. So "the new controls are there" doesn't say
    # that Reload is through, and a reading that doesn't wait could land on the empty card (that
    # made one pipeline run in many fail). Wait for the call, and for the card drawn as on again.
    n = len(calls(page, "ext_reload"))
    card.locator("button:has-text('Reload')").click()
    wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'ext_reload').length >= {n + 1}")
    expect(card.locator("button:has-text('Reload')")).to_be_enabled()

try:
    with sync_playwright() as p:
        # Google Chrome where it is installed (CAELBIT_CHROME names another browser program);
        # otherwise the Chromium that Playwright downloads with "playwright install chromium"
        chrome = os.environ.get("CAELBIT_CHROME") or ("/usr/bin/google-chrome" if os.path.exists("/usr/bin/google-chrome") else None)
        browser = p.chromium.launch(executable_path=chrome, args=["--no-sandbox"])
        context = browser.new_context(viewport={"width": 1280, "height": 800}, permissions=["clipboard-read", "clipboard-write"])
        if os.name == "nt":
            # On Windows even a hidden browser uses the PC's real clipboard, which would overwrite
            # whatever the person at the PC had copied (and changes line ends). Give the page a
            # clipboard of its own instead.
            context.add_init_script("(() => { let kept = ''; Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async t => { kept = String(t); }, readText: async () => kept } }); })();")
        page = context.new_page()
        menu_item = lambda label: page.locator(f".ctx-menu .ctx-item:has(.lb:text-is({json.dumps(label, ensure_ascii=False)}))")
        clipboard = lambda: page.evaluate("navigator.clipboard.readText()")
        page.on("console", lambda m: problems.append(f"console.{m.type}: {m.text}") if m.type in ("error", "warning") else None)
        page.on("pageerror", lambda e: problems.append(f"pageerror: {e}"))
        page.on("response", lambda r: problems.append(f"HTTP {r.status} {r.url}") if r.status >= 400 else None)
        # everything the page asks for, anywhere: a readme must never make it ask for anything
        asked_for = []
        page.on("request", lambda r: asked_for.append(r.url))
        page.goto(f"http://127.0.0.1:{port}/index.html")
        expect(page.locator("#proc-label")).to_have_text("Choose a program…")
        page.wait_for_timeout(400)
        page.screenshot(path=f"{SHOTS}/01_start.png")

        step("canonical CaelKit toolbar menu bar, target program section, and always-on-top pin")
        pin = page.locator("#btn-pin")
        left_order = page.eval_on_selector_all("#toolbar .tb-group:first-child button", "els => els.filter(e => e.getBoundingClientRect().width > 0).map(e => e.id)")
        assert left_order == ["btn-menu-file", "btn-menu-edit", "btn-menu-view", "btn-menu-commands", "btn-menu-about"], left_order
        right_order = page.eval_on_selector_all("#toolbar .tb-group:last-child button", "els => els.filter(e => e.getBoundingClientRect().width > 0).map(e => e.id)")
        assert right_order[-2:] == ["btn-theme", "btn-pin"], right_order
        assert page.locator("#btn-brand").count() == 0
        assert page.locator("#btn-settings").count() == 0
        assert page.locator("#btn-quick-open").count() == 0
        assert page.locator("#btn-quick-refresh").count() == 0
        # refresh button sits immediately after + Add manually in the table header toolbar
        tbl_order = page.eval_on_selector_all("#tab-table .toolbar > button", "els => els.filter(e => e.getBoundingClientRect().width > 0).map(e => e.id)")
        assert tbl_order[:2] == ["btn-entry-add", "btn-entry-refresh"], tbl_order
        expect(page.locator("#btn-entry-refresh")).to_have_attribute("aria-label", "Refresh values")
        page.click("#btn-entry-refresh")
        # target program section sits inside #scanner directly above Find a value
        assert page.evaluate("(() => { const s = document.querySelector('#scanner'); const t = document.querySelector('#target-section'); const h = document.querySelector('#scanner .panel-head'); return s.contains(t) && t.contains(document.querySelector('#btn-proc')) && (t.compareDocumentPosition(h) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0; })()")
        # File -> ArrowRight -> Edit -> Escape popover keyboard navigation
        page.click("#btn-menu-file")
        expect(page.locator("#menu-file-prefs")).to_be_visible()
        page.keyboard.press("ArrowRight")
        expect(page.locator("#menu-edit-columns")).to_be_visible()
        page.keyboard.press("Escape")
        expect(page.locator("#popover-root .cael-menu-popover")).to_have_count(0)
        expect(page.locator("#btn-menu-edit")).to_be_focused()
        def pinned(on):
            expect(pin).to_have_attribute("aria-pressed", "true" if on else "false")
            expect(pin).to_have_attribute("title", "CaelBit stays on top of other windows. Click to let go." if on else re.compile("^Keep CaelBit on top of other windows"))
            # (it can be seen too: the pin has another colour while it is on)
            assert (pin.evaluate("e => getComputedStyle(e).color") != page.locator("#btn-theme").evaluate("e => getComputedStyle(e).color")) == on
        pinned(False)
        assert not calls(page, "window_on_top"), "nothing is sent at the start"
        pin.click()
        pinned(True)
        page.mouse.move(5, 400)
        page.screenshot(path=f"{SHOTS}/01b_pinned.png")
        # it is remembered for the next start
        page.reload()
        pinned(True)
        pin.click()
        pinned(False)
        assert calls(page, "window_on_top") == [{"cmd": "window_on_top", "on": False}], calls(page, "window_on_top")
        # when it doesn't work, that is said and the pin doesn't pretend
        page.evaluate("window.__MOCK.onTopFails = true")
        pin.click()
        expect(page.locator(".toast.error").last).to_contain_text("can't stay on top")
        pinned(False)
        page.evaluate("window.__MOCK.onTopFails = false; document.querySelector('#toasts').replaceChildren()")

        step("the tabs are in order: Table, Extensions, Pointer scan, Memory, Log")
        order = page.eval_on_selector_all("nav.tabs .tab", "els => els.map(e => [e.dataset.tab, e.firstChild.textContent.trim()])")
        assert order == [["table", "Table"], ["ext", "Extensions"], ["pointer", "Pointer scan"], ["mem", "Memory"], ["log", "Log"]], order
        expect(page.locator("nav.tabs .tab.active")).to_have_attribute("data-tab", "table")

        # ---- the columns of the table of entries
        ALL_COLS = ["Freeze", "Name", "Type", "Value", "Address", "Hotkeys", "Notes"]
        USUAL_COLS = ["Freeze", "Name", "Type", "Value", "Notes"]
        COL_KEYS = {"Freeze": "freeze", "Name": "name", "Value": "value", "Type": "type", "Address": "address", "Hotkeys": "hotkeys", "Notes": "notes"}
        RESET = "Back to the usual columns, order and widths"
        # the headings that can be seen, left to right
        col_heads = lambda: page.eval_on_selector_all("#entry-table thead th", "els => els.filter(e => e.getBoundingClientRect().width > 0).map(e => e.textContent.trim())")
        # the list of columns: [name, ticked, greyed out] for each line
        col_list = lambda: page.eval_on_selector_all(".ctx-menu .ctx-item", "els => els.map(e => [e.querySelector('.lb').textContent, e.querySelector('.ck').textContent === '✓', e.classList.contains('disabled')])")
        def want_list(shown, usual, at=None, order=None):
            # (at: the heading that was right-clicked, whose menu can also move that column)
            move = [[f"Move {at} to the left", False, shown[0] == at], [f"Move {at} to the right", False, shown[-1] == at]] if at else []
            return [[c, c in shown, c == "Name"] for c in order or ALL_COLS] + move + [[RESET, False, usual]]
        def columns_saved(shown, widths=None, n=None, order=None):
            # the choice the window last sent to the back end, to be kept in the settings file
            want = json.dumps({"order": [COL_KEYS[c] for c in order or ALL_COLS], "shown": [COL_KEYS[c] for c in shown], "widths": widths or {}}, sort_keys=True, separators=(",", ":"))
            wait_js(page, "(() => { const c = window.__MOCK.calls.filter(c => c.cmd === 'settings_set_columns').pop(); if (!c) return false; const w = {}; Object.keys(c.widths).sort().forEach(k => { w[k] = c.widths[k]; }); return JSON.stringify({ order: c.order, shown: c.shown, widths: w }) === " + json.dumps(want) + "; })()")
            if n is not None:
                assert len(calls(page, "settings_set_columns")) == n, calls(page, "settings_set_columns")

        # ---- the arrow in the Name heading that folds every group at once, or unfolds them
        fa = page.locator("#btn-fold-all")
        # which way its arrow points, and what its hint says a click will do
        fa_says = lambda: fa.evaluate("b => [b.getAttribute('aria-expanded'), b.title]")
        FOLD_ALL, UNFOLD_ALL = ["true", "Collapse all groups"], ["false", "Expand all groups"]
        # which groups are folded right now, the ones out of sight inside a folded group included
        # (the window writes the list on the table, so that a test can read it)
        folded = lambda: sorted(json.loads(page.get_attribute("#entry-table", "data-folded") or "[]"))
        def folded_now(want):
            want = json.dumps(sorted(want), separators=(",", ":"), ensure_ascii=False)
            wait_js(page, "JSON.stringify(JSON.parse(document.querySelector('#entry-table').dataset.folded || '[]').sort()) === " + json.dumps(want, ensure_ascii=False))
        def unfold_all():
            # A table opens with every group folded. A step that works with its entries opens them
            # first, with the arrow in the Name heading (it says "Expand" while no group is open).
            expect(fa).to_have_attribute("title", "Expand all groups")
            fa.click()
            expect(fa).to_have_attribute("title", "Collapse all groups")

        step("the table starts with its usual columns: Freeze, Name, Type, Value and Notes")
        assert col_heads() == USUAL_COLS, col_heads()
        expect(fa).to_be_hidden()  # an empty table has no groups to fold
        for hidden in ("addr", "keys"):
            expect(page.locator(f"#entry-table thead th.c-{hidden}")).to_be_hidden()
        assert not calls(page, "settings_set_columns"), "nothing is saved until something is chosen"

        step("columns: the Columns button shows the list, with a tick for each column shown")
        expect(page.locator("#btn-columns")).to_be_visible()
        expect(page.locator("#btn-columns")).to_have_attribute("title", re.compile("columns"))
        page.click("#btn-columns")
        expect(page.locator(".ctx-menu")).to_have_count(1)
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Columns")
        assert col_list() == want_list(USUAL_COLS, True), col_list()
        # Name can't be switched off, and its line says why
        expect(menu_item("Name")).to_have_attribute("title", re.compile("group headings"))
        box = menu_item("Name").bounding_box()
        page.mouse.click(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)  # a click on it does nothing
        page.wait_for_timeout(150)
        expect(page.locator(".ctx-menu")).to_have_count(1)
        assert col_heads() == USUAL_COLS and not calls(page, "settings_set_columns")
        page.screenshot(path=f"{SHOTS}/01a_columns.png")
        # the list opens under the button, inside the window
        btn, menu = page.locator("#btn-columns").bounding_box(), page.locator(".ctx-menu").bounding_box()
        assert menu["y"] >= btn["y"] + btn["height"] - 1 and menu["x"] + menu["width"] <= 1280, (btn, menu)
        # ticking a column shows it at once, and the list stays open for the next one
        with_keys = ["Freeze", "Name", "Type", "Value", "Hotkeys", "Notes"]
        menu_item("Hotkeys").click()
        assert col_heads() == with_keys, col_heads()
        expect(page.locator(".ctx-menu")).to_have_count(1)
        assert col_list() == want_list(with_keys, False), col_list()
        columns_saved(with_keys, n=1)
        # unticking hides it again
        menu_item("Hotkeys").click()
        assert col_heads() == USUAL_COLS, col_heads()
        assert col_list() == want_list(USUAL_COLS, True), col_list()
        columns_saved(USUAL_COLS, n=2)
        page.keyboard.press("Escape")
        expect(page.locator(".ctx-menu")).to_have_count(0)

        step("columns: a right-click on the headings shows the same list, and can move that column")
        page.locator("#entry-table thead th.c-name").click(button="right")
        expect(page.locator(".ctx-menu")).to_have_count(1)
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Columns")
        assert col_list() == want_list(USUAL_COLS, True, "Name"), col_list()
        # every column switched on, which is how the steps that follow look at the table
        for c in ("Address", "Hotkeys"):
            menu_item(c).click()
        assert col_heads() == ALL_COLS, col_heads()
        assert col_list() == want_list(ALL_COLS, False, "Name"), col_list()
        columns_saved(ALL_COLS, n=4)
        page.mouse.click(5, 5)  # a click somewhere else closes the list
        expect(page.locator(".ctx-menu")).to_have_count(0)
        # the list is the headings' own: the empty part of the table keeps its menu
        page.locator("#tab-table .tbl-wrap").click(button="right", position={"x": 300, "y": 300})
        expect(menu_item("Add address manually…")).to_have_count(1)
        expect(menu_item("Type")).to_have_count(0)
        page.keyboard.press("Escape")

        step("scan without a program shows a hint")
        page.fill("#scan-value", "100")
        page.click("#btn-first")
        expect(page.locator(".toast").last).to_contain_text("Choose a program first")

        step("attach error path (explorer.exe)")
        page.click("#btn-proc")
        expect(page.locator(".modal h3")).to_have_text("Choose a program")
        page.locator(".proc-item", has_text="explorer.exe").dblclick()
        expect(page.locator(".toast.error").last).to_contain_text("administrator")
        expect(page.locator(".modal")).to_be_visible()

        step("attach via filter + Enter")
        page.fill(".modal input[type=text]", "crim")
        expect(page.locator(".proc-item")).to_have_count(1)
        page.screenshot(path=f"{SHOTS}/02_picker.png")
        page.keyboard.press("Enter")
        expect(page.locator(".modal")).to_have_count(0)
        expect(page.locator("#proc-label")).to_contain_text("CrimsonDesert.exe")

        step("the program's engine, when CaelBit recognises it, is in the label's tooltip and the Log")
        assert not page.locator("#proc-label").get_attribute("title"), "nothing is known about this program's engine"
        page.click("#btn-proc")
        page.fill(".modal input[type=text]", "wrath")
        expect(page.locator(".proc-item")).to_have_count(1)
        page.keyboard.press("Enter")
        expect(page.locator("#proc-label")).to_contain_text("Wrath.exe")
        expect(page.locator("#proc-label")).to_have_attribute("title", "Game engine: Unity (Mono)")
        page.click(".tab[data-tab=log]")
        expect(page.locator("#log-list .log-line").last).to_contain_text("Game engine: Unity (Mono)")
        page.click(".tab[data-tab=table]")
        page.click("#btn-proc")
        page.fill(".modal input[type=text]", "crim")
        expect(page.locator(".proc-item")).to_have_count(1)
        page.keyboard.press("Enter")
        expect(page.locator("#proc-label")).to_contain_text("CrimsonDesert.exe")
        assert not page.locator("#proc-label").get_attribute("title")

        step("first scan")
        page.fill("#scan-value", "100")
        page.press("#scan-value", "Enter")
        expect(page.locator("#scan-progress")).to_be_visible()
        expect(page.locator("#btn-cancel")).to_be_visible()
        page.wait_for_timeout(300)
        page.screenshot(path=f"{SHOTS}/03_scanning.png")
        expect(page.locator("#res-count")).to_have_text("Found: 1,532", timeout=5000)
        expect(page.locator("#btn-next")).to_be_visible()
        expect(page.locator("#btn-reset")).to_be_visible()
        opts = page.eval_on_selector_all("#scan-type option", "els => els.map(e => e.textContent)")
        assert "Increased" in opts and "Unknown starting value" not in opts, opts
        assert page.is_disabled("#scan-vtype")
        rows = page.locator("#res-table tbody tr")
        expect(rows).to_have_count(200)
        assert page.locator("#res-pager").is_visible()
        expect(page.locator("#res-range")).to_have_text("1–200 of 1,532")
        sc = calls(page, "scan_start")[-1]
        assert sc["first"] is True and sc["options"]["value_type"] == "u32" and sc["kind"] == {"kind": "exact", "value": "100"}, sc
        page.screenshot(path=f"{SHOTS}/04_results.png")

        step("paging")
        page.click("#res-next")
        expect(page.locator("#res-range")).to_have_text("201–400 of 1,532")
        page.click("#res-prev")
        expect(page.locator("#res-range")).to_have_text("1–200 of 1,532")

        step("add a result to the table")
        rows.nth(0).click()
        assert page.is_enabled("#btn-res-add")
        page.click("#btn-res-add")
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(1)
        expect(page.locator("#dirty-dot")).to_be_visible()
        expect(page.locator("#entry-table tbody tr[data-id] td.addr .expr").first).to_have_text("CrimsonDesert.exe+0x1234")
        expect(fa).to_be_hidden()  # an entry, but no group: nothing to fold

        step("next scan (increased by)")
        page.select_option("#scan-type", "increased_by")
        page.fill("#scan-value", "1")
        page.click("#btn-next")
        expect(page.locator("#res-count")).to_have_text("Found: 38", timeout=5000)
        sc = calls(page, "scan_start")[-1]
        assert sc["first"] is False and sc["kind"] == {"kind": "increased_by", "value": "1"}, sc
        expect(page.locator("#scan-pass")).to_contain_text("Scan 2")

        step("undo the last scan, then scan again")
        expect(page.locator("#btn-undo-scan")).to_be_visible()
        page.click("#btn-undo-scan")
        expect(page.locator("#res-count")).to_have_text("Found: 1,532", timeout=3000)
        expect(page.locator("#scan-pass")).to_contain_text("Scan 1")
        expect(page.locator("#btn-undo-scan")).to_be_hidden()
        expect(page.locator(".toast.ok").last).to_contain_text("Back to the results from before the last scan")
        page.select_option("#scan-type", "increased_by")
        page.fill("#scan-value", "1")
        page.click("#btn-next")
        expect(page.locator("#res-count")).to_have_text("Found: 38", timeout=5000)
        expect(page.locator("#btn-undo-scan")).to_be_visible()

        step("shift-select several and add")
        rows.nth(1).click()
        rows.nth(3).click(modifiers=["Shift"])
        expect(page.locator("#res-sel")).to_have_text("3 selected")
        page.click("#btn-res-add")
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(4)

        step("double-click adds too")
        rows.nth(5).dblclick()
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(5)

        step("edit a value inline")
        first = page.locator("#entry-table tbody tr[data-id]").first
        expect(first.locator("td.val")).to_have_text("734551")
        first.locator("td.val").click()
        inp = first.locator("td.val input")
        expect(inp).to_be_visible()
        inp.fill("abc")
        inp.press("Enter")
        expect(page.locator(".toast.error").last).to_contain_text("isn't a whole number")
        inp.fill("5000")
        inp.press("Enter")
        expect(first.locator("td.val")).to_have_text("5000")
        sv = calls(page, "entries_set_value")[-1]
        assert sv["text"] == "5000" and len(sv["ids"]) == 1, sv

        step("clicking away sets the value too; Esc cancels; unchanged text writes nothing")
        away = lambda: page.click("#status-text")
        n_set = lambda: len(calls(page, "entries_set_value"))
        fid = int(first.get_attribute("data-id"))
        n0 = n_set()
        # nothing typed: clicking away closes the box and writes nothing
        first.locator("td.val").click()
        expect(inp).to_be_visible()
        away()
        expect(inp).to_have_count(0)
        expect(first.locator("td.val")).to_have_text("5000")
        page.wait_for_timeout(250)
        assert n_set() == n0, "nothing was typed, so nothing is written"
        # a new number: clicking away sets it, once
        first.locator("td.val").click()
        inp.fill("6000")
        away()
        expect(first.locator("td.val")).to_have_text("6000")
        expect(inp).to_have_count(0)
        page.wait_for_timeout(250)
        assert n_set() == n0 + 1, calls(page, "entries_set_value")[n0:]
        assert calls(page, "entries_set_value")[-1] == {"cmd": "entries_set_value", "ids": [fid], "text": "6000"}, calls(page, "entries_set_value")[-1]
        # Esc still throws the edit away
        first.locator("td.val").click()
        inp.fill("7000")
        inp.press("Escape")
        expect(inp).to_have_count(0)
        expect(first.locator("td.val")).to_have_text("6000")
        away()
        page.wait_for_timeout(250)
        assert n_set() == n0 + 1, "Esc cancels"
        # Enter still sets it, and the box going away afterwards doesn't write a second time
        first.locator("td.val").click()
        inp.fill("5000")
        inp.press("Enter")
        expect(first.locator("td.val")).to_have_text("5000")
        expect(inp).to_have_count(0)
        away()
        page.wait_for_timeout(250)
        assert n_set() == n0 + 2, calls(page, "entries_set_value")[n0:]
        # Enter is asking for it: the number in the box is written even when it wasn't changed, as before
        first.locator("td.val").click()
        inp.press("Enter")
        expect(inp).to_have_count(0)
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'entries_set_value').length === {n0 + 3}")
        # text that can't be used: clicking away says why, closes the box and leaves the old value
        first.locator("td.val").click()
        inp.fill("abc")
        away()
        expect(page.locator(".toast.error").last).to_contain_text("isn't a whole number")
        expect(inp).to_have_count(0)
        expect(first.locator("td.val")).to_have_text("5000")
        # clicking another entry's value sets this one and opens the other
        second = page.locator("#entry-table tbody tr[data-id]").nth(1)
        first.locator("td.val").click()
        inp.fill("5001")
        second.locator("td.val").click()
        expect(first.locator("td.val")).to_have_text("5001")
        expect(second.locator("td.val input")).to_be_visible()
        expect(page.locator("#entry-table td.val input")).to_have_count(1)
        second.locator("td.val input").press("Escape")
        expect(page.locator("#entry-table td.val input")).to_have_count(0)
        assert calls(page, "entries_set_value")[-1] == {"cmd": "entries_set_value", "ids": [fid], "text": "5001"}, calls(page, "entries_set_value")[-1]
        first.locator("td.val").click()
        inp.fill("5000")
        inp.press("Enter")
        expect(first.locator("td.val")).to_have_text("5000")

        step("freeze")
        first.locator("td.c-frz input").check()
        expect(first).to_have_class(re.compile(r"\bfrozen\b"))
        # (the row can be drawn as frozen a moment before the fake back end has it)
        wait_js(page, "window.__MOCK.table.entries[0].frozen === true")

        step("edit entry: rename, offset, recorded hotkey")
        first.locator("td.name").click()
        page.click("#btn-entry-edit")
        expect(page.locator(".modal h3")).to_have_text("Edit entry")
        page.screenshot(path=f"{SHOTS}/05_editor.png")
        name = page.locator(".modal .ed-grid label.field.wide input").first
        name.fill("Gold")
        page.click(".modal button:has-text('+ Add offset')")
        page.keyboard.type("18")
        page.click(".modal button:has-text('+ Add hotkey')")
        page.click(".modal .hk-row .rec")
        expect(page.locator(".modal .hk-row .rec")).to_have_text("Press keys…")
        page.keyboard.press("Control+Shift+F5")
        expect(page.locator(".modal .hk-row input.keys")).to_have_value("Ctrl+Shift+F5")
        expect(page.locator(".modal")).to_be_visible()  # recording didn't close anything
        page.wait_for_timeout(500)
        expect(page.locator(".modal .preview")).to_contain_text("Points to")
        page.click(".modal button:has-text('Save changes')")
        expect(page.locator(".modal")).to_have_count(0)
        up = calls(page, "entry_update")[-1]["entry"]
        assert up["name"] == "Gold" and up["offsets"] == ["18"] and up["hotkey"] == [{"keys": "Ctrl+Shift+F5", "action": "toggle_freeze", "value": None}], up
        assert up["address"] == "CrimsonDesert.exe+0x1234" and up["pattern"] is None and up["type"] == "u32", up
        expect(first.locator("td.name")).to_have_text("Gold")
        expect(first.locator("td.addr .expr")).to_have_text("CrimsonDesert.exe+0x1234 → 18")
        expect(first.locator("td.keys .chip")).to_have_text("Ctrl+Shift+F5")
        # a three-key hotkey still fits in its column at the size CaelBit starts at, next to the Notes column
        gap = first.locator("td.keys").evaluate("e => e.getBoundingClientRect().right - parseFloat(getComputedStyle(e).paddingRight) - e.querySelector('.chip').getBoundingClientRect().right")
        assert gap >= -0.5, f"Ctrl+Shift+F5 is cut off in the Hotkeys column by {-gap} px"

        step("add manually with a byte pattern; offset validation")
        page.click("#btn-entry-add")
        page.locator(".modal .ed-grid label.field.wide input").first.fill("Health")
        page.select_option(".modal select", "f32")
        page.click(".modal .seg button:has-text('Byte pattern')")
        page.fill(".modal input[placeholder^='e.g. 48 8B 05']", "F3 0F 10 05 ?? ?? ?? ??")
        page.locator(".modal label.check:has-text('Read the address') input").check()
        page.click(".modal button:has-text('+ Add offset')")
        page.keyboard.type("zz")
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".toast").last).to_contain_text('Offset "zz" isn\'t a hex number')
        expect(page.locator(".modal")).to_be_visible()
        page.locator(".modal .offsets input").fill("-8")
        page.fill(".modal input[list=grp-list]", "Player")
        page.screenshot(path=f"{SHOTS}/06_editor_pattern.png")
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".modal")).to_have_count(0)
        add = calls(page, "entry_add")[-1]["entry"]
        assert add["pattern"] == {"bytes": "F3 0F 10 05 ?? ?? ?? ??", "module": None, "rip_disp": 3}, add
        assert add["offsets"] == ["-8"] and add["group"] == "Player" and add["type"] == "f32" and add["address"] is None, add
        expect(page.locator("#entry-table tr.group")).to_have_count(1)

        step("move and delete")
        page.locator("#entry-table tbody tr[data-id]").nth(1).locator("td.name").click()
        page.click("#btn-entry-up")
        expect(page.locator("#entry-table tbody tr[data-id]").first.locator("td.name")).not_to_have_text("Gold")
        page.keyboard.press("Delete")
        expect(page.locator(".modal h3")).to_have_text("Delete entries")
        page.click(".modal button:has-text('Delete')")
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(5)

        step("results: add several as one linked entry")
        n_before = page.locator("#entry-table tbody tr[data-id]").count()
        rows.nth(0).click()
        rows.nth(2).click(modifiers=["Control"])
        assert page.is_enabled("#btn-res-link")
        page.click("#btn-res-link")
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(n_before + 1)
        linked = page.locator("#entry-table tbody tr[data-id]").last
        expect(linked.locator(".copies-chip")).to_have_text("+1 copy")
        expect(page.locator("#entry-table tr.copy-row")).to_have_count(1)
        al = calls(page, "entry_add_linked")[-1]
        assert len(al["addrs"]) == 2 and al["value_type"] == "u32", al
        linked.locator(".copies-chip").click()
        expect(page.locator("#entry-table tr.copy-row")).to_have_count(0)
        linked.locator(".copies-chip").click()
        expect(page.locator("#entry-table tr.copy-row")).to_have_count(1)
        page.evaluate("window.__MOCK.copyDiffer = true")
        expect(linked.locator("td.val .diff")).to_have_text("≠ 1")
        expect(page.locator("#entry-table tr.copy-row td.val")).to_have_class(re.compile("err-val"))
        page.screenshot(path=f"{SHOTS}/06b_copies.png")
        page.evaluate("window.__MOCK.copyDiffer = false")
        expect(linked.locator("td.val .diff")).to_be_hidden()

        step("change several selected entries at once")
        ents = page.locator("#entry-table tbody tr[data-id]")
        ents.nth(0).locator("td.name").click()
        ents.nth(1).locator("td.name").click(modifiers=["Control"])
        expect(page.locator("#entry-sel")).to_contain_text("2 selected")
        ids01 = sorted([int(ents.nth(0).get_attribute("data-id")), int(ents.nth(1).get_attribute("data-id"))])
        ents.nth(1).locator("td.val").click()
        expect(ents.nth(0).locator("td.val")).to_have_class(re.compile("multi-target"))
        ents.nth(1).locator("td.val input").fill("777")
        ents.nth(1).locator("td.val input").press("Enter")
        expect(ents.nth(0).locator("td.val")).to_have_text("777")
        expect(ents.nth(1).locator("td.val")).to_have_text("777")
        sv = calls(page, "entries_set_value")[-1]
        assert sorted(sv["ids"]) == ids01 and sv["text"] == "777", sv
        expect(ents.nth(0).locator("td.val")).not_to_have_class(re.compile("multi-target"))
        # clicking away works for a selection too, but writes nothing when nothing was typed
        n = len(calls(page, "entries_set_value"))
        ents.nth(1).locator("td.val").click()
        expect(ents.nth(1).locator("td.val input")).to_be_visible()
        expect(page.locator("#status-text")).to_contain_text("press Enter or click somewhere else to change all 2 selected entries")
        page.click("#status-text")
        expect(page.locator("#entry-table td.val input")).to_have_count(0)
        expect(ents.nth(0).locator("td.val")).not_to_have_class(re.compile("multi-target"))
        expect(page.locator("#status-text")).not_to_contain_text("press Enter")
        page.wait_for_timeout(250)
        assert len(calls(page, "entries_set_value")) == n, "nothing was typed, so neither entry is written"
        ents.nth(1).locator("td.val").click()
        ents.nth(1).locator("td.val input").fill("778")
        page.click("#status-text")
        expect(ents.nth(0).locator("td.val")).to_have_text("778")
        expect(ents.nth(1).locator("td.val")).to_have_text("778")
        sv = calls(page, "entries_set_value")[-1]
        assert sorted(sv["ids"]) == ids01 and sv["text"] == "778" and len(calls(page, "entries_set_value")) == n + 1, sv
        expect(page.locator(".toast.ok .toast-act", has_text="Undo").last).to_be_visible()
        expect(page.locator("#entry-sel")).to_contain_text("2 selected")

        step("freeze several selected entries at once")
        ents.nth(1).locator("td.c-frz input").check()
        expect(ents.nth(0)).to_have_class(re.compile(r"\bfrozen\b"))
        expect(ents.nth(1)).to_have_class(re.compile(r"\bfrozen\b"))
        fz = calls(page, "entries_freeze")[-1]
        assert sorted(fz["ids"]) == ids01 and fz["on"] is True, fz
        page.evaluate("document.activeElement.blur()")
        page.keyboard.press("Space")
        expect(ents.nth(0)).not_to_have_class(re.compile(r"\bfrozen\b"))
        expect(ents.nth(1)).not_to_have_class(re.compile(r"\bfrozen\b"))
        fz = calls(page, "entries_freeze")[-1]
        assert fz["on"] is False and sorted(fz["ids"]) == ids01, fz

        step("Set value dialog: Enter key and toolbar button")
        page.keyboard.press("Enter")
        expect(page.locator(".modal h3")).to_have_text("Set value")
        expect(page.locator(".modal-body p").first).to_contain_text("2 entries")
        page.locator(".modal input").fill("55")
        page.click(".modal button:has-text('Set')")
        expect(page.locator(".modal")).to_have_count(0)
        expect(ents.nth(0).locator("td.val")).to_have_text("55")
        page.click("#btn-entry-set")
        expect(page.locator(".modal h3")).to_have_text("Set value")
        page.locator(".modal input").fill("56")
        page.locator(".modal input").press("Enter")
        expect(page.locator(".modal")).to_have_count(0)
        expect(ents.nth(1).locator("td.val")).to_have_text("56")

        step("undo a change from its notice")
        page.click("#btn-entry-set")
        page.locator(".modal input").fill("99")
        page.locator(".modal input").press("Enter")
        expect(ents.nth(0).locator("td.val")).to_have_text("99")
        undo_btn = page.locator(".toast.ok .toast-act", has_text="Undo").last
        expect(undo_btn).to_be_visible()
        page.screenshot(path=f"{SHOTS}/06a_undo_toast.png")
        undo_btn.click()
        expect(ents.nth(0).locator("td.val")).to_have_text("56")
        expect(ents.nth(1).locator("td.val")).to_have_text("56")
        assert calls(page, "undo_change"), "undo_change not called"

        step("restore the previous value from the menu")
        ents.nth(0).locator("td.name").click()
        ents.nth(0).locator("td.name").click(button="right")
        expect(menu_item("Restore previous value")).not_to_have_class(re.compile("disabled"))
        menu_item("Restore previous value").click()
        expect(ents.nth(0).locator("td.val")).to_have_text("55")
        expect(ents.nth(1).locator("td.val")).to_have_text("56")
        rid = calls(page, "entry_restore")[-1]["id"]
        assert rid == int(ents.nth(0).get_attribute("data-id")), rid
        # an entry CaelBit never changed has nothing to restore
        ents.nth(2).locator("td.name").click()
        ents.nth(2).locator("td.name").click(button="right")
        expect(menu_item("Restore previous value")).to_have_class(re.compile("disabled"))
        page.keyboard.press("Escape")
        ents.nth(0).locator("td.name").click()
        ents.nth(1).locator("td.name").click(modifiers=["Control"])

        step("link and unlink copies")
        expect(page.locator("#btn-entry-link")).to_have_text("Link copies")
        page.click("#btn-entry-link")
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(n_before)
        main = page.locator("#entry-table tbody tr.sel[data-id]")
        expect(main).to_have_count(1)
        expect(main.locator(".copies-chip")).to_have_text("+1 copy")
        assert calls(page, "entries_link")[-1]["ids"], "link not called"
        expect(page.locator("#btn-entry-link")).to_have_text("Unlink copies")
        page.click("#btn-entry-link")
        expect(page.locator(".modal h3")).to_have_text("Unlink copies")
        page.click(".modal button:has-text('Unlink')")
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(n_before + 1)
        expect(page.locator("#entry-table tbody tr[data-id]", has_text="(copy 1)")).to_have_count(1)

        step("editor: linked copies list")
        page.locator("#entry-table tbody tr[data-id]").first.locator("td.name").click()
        page.click("#btn-entry-edit")
        page.click(".modal button:has-text('+ Add copy')")
        page.keyboard.type("4E3099541A0")
        expect(page.locator(".modal .preview")).to_contain_text("Copies:", timeout=4000)
        page.screenshot(path=f"{SHOTS}/06c_editor_copies.png")
        page.click(".modal button:has-text('Save changes')")
        expect(page.locator(".modal")).to_have_count(0)
        up = calls(page, "entry_update")[-1]["entry"]
        assert up["copies"] == ["4E3099541A0"], up
        expect(page.locator("#entry-table tbody tr[data-id]").first.locator(".copies-chip")).to_have_text("+1 copy")

        step("Ctrl+A selects every entry")
        page.evaluate("document.activeElement.blur()")
        page.keyboard.press("Control+a")
        expect(page.locator("#entry-sel")).to_contain_text(f"{n_before + 1} selected")

        step("right-click menus: scan results")
        ents = page.locator("#entry-table tbody tr[data-id]")
        n0 = ents.count()
        r4 = rows.nth(4)
        r4.click(button="right")
        expect(page.locator(".ctx-menu")).to_have_count(1)
        expect(page.locator("#res-sel")).to_have_text("1 selected")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text(format(int(r4.get_attribute("data-addr")), "X"))
        expect(menu_item("Add as copies (one entry)")).to_have_class(re.compile("disabled"))
        menu_item("Add to table").click()
        expect(page.locator(".ctx-menu")).to_have_count(0)
        expect(ents).to_have_count(n0 + 1)
        rows.nth(5).click()
        rows.nth(6).click(modifiers=["Control"])
        rows.nth(6).click(button="right")
        expect(page.locator("#res-sel")).to_have_text("2 selected")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("2 results")
        menu_item("Change value of 2 addresses…").click()
        expect(page.locator(".modal h3")).to_have_text("Change value")
        page.locator(".modal input").fill("9")
        page.locator(".modal input").press("Enter")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.calls.some(c => c.cmd === 'write_addresses')")
        wa = calls(page, "write_addresses")[-1]
        assert len(wa["addrs"]) == 2 and wa["text"] == "9" and wa["value_type"] == "u32", wa
        # keyboard: down to "Copy", right into the submenu, Enter on "Addresses"
        rows.nth(5).click(button="right")
        for _ in range(4):
            page.keyboard.press("ArrowDown")
        expect(page.locator(".ctx-menu .ctx-item.active .lb")).to_have_text("Copy")
        page.keyboard.press("ArrowRight")
        expect(page.locator(".ctx-menu")).to_have_count(2)
        expect(page.locator(".ctx-menu").nth(1).locator(".ctx-item.active .lb")).to_have_text("Addresses")
        page.keyboard.press("Enter")
        expect(page.locator(".ctx-menu")).to_have_count(0)
        want = "\n".join(format(int(rows.nth(i).get_attribute("data-addr")), "X") for i in (5, 6))
        wait_js(page, "navigator.clipboard.readText().then(t => t.includes('\\n'))")
        assert clipboard() == want, (clipboard(), want)
        # Escape and clicking elsewhere close a menu
        rows.nth(5).click(button="right")
        page.keyboard.press("Escape")
        expect(page.locator(".ctx-menu")).to_have_count(0)
        rows.nth(5).click(button="right")
        page.mouse.click(5, 5)
        expect(page.locator(".ctx-menu")).to_have_count(0)

        step("right-click menus: table entries")
        target = ents.nth(1)
        tname = target.locator("td.name").inner_text()
        # right-clicking inside a multi-selection keeps it (all 6 are selected from Ctrl+A)
        target.locator("td.name").click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text(re.compile(r"^\d+ entries$"))
        page.keyboard.press("Escape")
        target.locator("td.name").click()
        target.locator("td.name").click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text(tname)
        page.screenshot(path=f"{SHOTS}/06d_menu.png")
        menu_item("Freeze").click()
        expect(target).to_have_class(re.compile(r"\bfrozen\b"))
        target.locator("td.name").click(button="right")
        expect(menu_item("Unfreeze")).to_have_count(1)
        menu_item("Unfreeze").click()
        expect(target).not_to_have_class(re.compile(r"\bfrozen\b"))
        # submenu: value type
        target.locator("td.name").click(button="right")
        menu_item("Value type").hover()
        expect(page.locator(".ctx-menu")).to_have_count(2)
        page.screenshot(path=f"{SHOTS}/06e_submenu.png")
        expect(menu_item("4-byte whole number (most common)").locator(".ck")).to_have_text("✓")
        menu_item("Decimal number (float)").click()
        expect(target.locator("td.type")).to_have_text("Float")
        pt = calls(page, "entries_patch")[-1]
        assert pt["patch"] == {"value_type": "f32"} and len(pt["ids"]) == 1, pt
        # floats can't be shown in hex
        target.locator("td.name").click(button="right")
        expect(menu_item("Show as hex")).to_have_class(re.compile("disabled"))
        # group: new, rename, ungroup
        menu_item("Group").hover()
        menu_item("New group…").click()
        expect(page.locator(".modal h3")).to_have_text("New group")
        page.locator(".modal input").fill("Camp")
        page.locator(".modal input").press("Enter")
        expect(page.locator("#entry-table tr.group", has_text="Camp")).to_have_count(1)
        assert calls(page, "entries_patch")[-1]["patch"] == {"group": "Camp"}, calls(page, "entries_patch")[-1]
        page.locator("#entry-table tr.group", has_text="Camp").click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Group: Camp")
        menu_item("Rename group…").click()
        page.locator(".modal input").fill("Camp resources")
        page.locator(".modal input").press("Enter")
        expect(page.locator("#entry-table tr.group", has_text="Camp resources")).to_have_count(1)
        page.locator("#entry-table tr.group", has_text="Camp resources").click(button="right")
        menu_item("Ungroup (keep the entries)").click()
        expect(page.locator("#entry-table tr.group", has_text="Camp resources")).to_have_count(0)
        # duplicate and delete
        n1 = ents.count()
        ents.nth(0).locator("td.name").click(button="right")
        menu_item("Duplicate").click()
        expect(ents).to_have_count(n1 + 1)
        expect(ents.nth(1).locator("td.name")).to_have_text(re.compile(r"\(2\)$"))
        ents.nth(1).locator("td.name").click(button="right")
        menu_item("Delete").click()
        expect(page.locator(".modal h3")).to_have_text("Delete entries")
        page.click(".modal button:has-text('Delete')")
        expect(ents).to_have_count(n1)
        # Shift+F10 opens the menu for the selected entry
        ents.nth(2).locator("td.name").click()
        page.keyboard.press("Shift+F10")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text(ents.nth(2).locator("td.name").inner_text())
        page.keyboard.press("Escape")
        # the empty part of the table has its own menu, and menus stay inside the window
        page.locator("#tab-table .tbl-wrap").click(button="right", position={"x": 600, "y": 470})
        expect(menu_item("Add address manually…")).to_have_count(1)
        box = page.locator(".ctx-menu").bounding_box()
        assert box["x"] + box["width"] <= 1280 and box["y"] + box["height"] <= 800, box
        page.keyboard.press("Escape")

        step("one-way freeze: chosen from the right-click menu, for several entries at once")
        way = lambda row: row.locator("td.c-frz .frz-way")
        a, b = ents.nth(1), ents.nth(2)
        ida, idb = int(a.get_attribute("data-id")), int(b.get_attribute("data-id"))
        expect(way(a)).to_have_text("")  # a plain freeze shows no mark, as before
        a.locator("td.name").click()
        b.locator("td.name").click(modifiers=["Control"])
        b.locator("td.name").click(button="right")
        menu_item("When frozen").hover()
        expect(page.locator(".ctx-menu")).to_have_count(2)
        expect(menu_item("Hold at one value").locator(".ck")).to_have_text("✓")
        page.screenshot(path=f"{SHOTS}/06f_when_frozen.png")
        menu_item("Don't let it drop").click()
        for row in (a, b):
            expect(way(row)).to_have_text("↑")
            expect(way(row)).to_have_attribute("title", re.compile("may rise"))
        pt = calls(page, "entries_patch")[-1]
        assert pt["patch"] == {"freeze": "no_drop"} and sorted(pt["ids"]) == sorted([ida, idb]), pt
        # the menu shows the choice made; one entry the other way round
        b.locator("td.name").click()
        b.locator("td.name").click(button="right")
        menu_item("When frozen").hover()
        expect(menu_item("Don't let it drop").locator(".ck")).to_have_text("✓")
        expect(menu_item("Hold at one value").locator(".ck")).to_have_text("")
        menu_item("Don't let it rise").click()
        expect(way(b)).to_have_text("↓")
        expect(way(b)).to_have_attribute("title", re.compile("may fall"))
        expect(way(a)).to_have_text("↑")
        # the tick box freezes as before, and says which way
        expect(b.locator("td.c-frz input")).to_have_attribute("title", re.compile("put back when it rises"))
        b.locator("td.c-frz input").check()
        expect(b).to_have_class(re.compile(r"\bfrozen\b"))
        assert calls(page, "entries_freeze")[-1] == {"cmd": "entries_freeze", "ids": [idb], "on": True}, calls(page, "entries_freeze")[-1]
        b.locator("td.c-frz input").uncheck()
        expect(b).not_to_have_class(re.compile(r"\bfrozen\b"))
        page.screenshot(path=f"{SHOTS}/06g_one_way_rows.png")

        step("one-way freeze: the entry editor")
        a.locator("td.name").click()
        page.click("#btn-entry-edit")
        expect(page.locator(".modal h3")).to_have_text("Edit entry")
        frz = lambda w: page.locator(f".modal #ed-freeze button[data-way={w}]")
        expect(frz("no_drop")).to_have_class(re.compile(r"\bon\b"))
        expect(frz("hold")).not_to_have_class(re.compile(r"\bon\b"))
        expect(page.locator(".modal #ed-freeze-help")).to_contain_text("may rise")
        # text is neither higher nor lower: the choice is only offered for numbers
        vt = page.locator(".modal label.field:has-text('Value type') select")
        was_type = vt.input_value()
        vt.select_option("string")
        expect(page.locator(".modal #ed-freeze")).to_be_hidden()
        vt.select_option(was_type)
        expect(page.locator(".modal #ed-freeze")).to_be_visible()
        frz("no_rise").click()
        expect(frz("no_rise")).to_have_class(re.compile(r"\bon\b"))
        expect(frz("no_drop")).not_to_have_class(re.compile(r"\bon\b"))
        expect(page.locator(".modal #ed-freeze-help")).to_contain_text("may fall")
        page.screenshot(path=f"{SHOTS}/06h_editor_when_frozen.png")
        page.click(".modal button:has-text('Save changes')")
        expect(page.locator(".modal")).to_have_count(0)
        assert calls(page, "entry_update")[-1]["entry"]["freeze"] == "no_rise", calls(page, "entry_update")[-1]
        expect(way(a)).to_have_text("↓")
        # back to a plain freeze for both, so the table is as it was
        a.locator("td.name").click()
        b.locator("td.name").click(modifiers=["Control"])
        a.locator("td.name").click(button="right")
        menu_item("When frozen").hover()
        expect(menu_item("Don't let it rise").locator(".ck")).to_have_text("✓")
        menu_item("Hold at one value").click()
        expect(way(a)).to_have_text("")
        expect(way(b)).to_have_text("")
        a.locator("td.name").click()

        step("right-click menus: linked copy rows")
        gold_row = ents.nth(0)
        gid = gold_row.get_attribute("data-id")
        crow = page.locator(f'#entry-table tr.copy-row[data-parent="{gid}"]').first
        if not crow.count():
            gold_row.locator(".copies-chip").click()
        expect(crow).to_be_visible()
        crow.click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Copy 1")
        menu_item("Make this the main copy").click()
        wait_js(page, "window.__MOCK.calls.some(c => c.cmd === 'entry_copy_action')")
        assert calls(page, "entry_copy_action")[-1]["action"] == "make_main"
        expect(gold_row.locator("td.addr .expr")).to_have_text("4E3099541A0")
        page.locator(f'#entry-table tr.copy-row[data-parent="{gid}"]').first.click(button="right")
        menu_item("Remove this copy").click()
        expect(gold_row.locator(".copies-chip")).to_have_count(0)

        step("pointer scan from a result")
        rows.nth(0).click()
        page.click("#btn-res-ptr")
        expect(page.locator("#tab-pointer")).to_be_visible()
        assert page.input_value("#ptr-target") == "7FF6A1001234"
        page.click("#btn-ptr-start")
        expect(page.locator("#ptr-progress")).to_be_visible()
        expect(page.locator("#ptr-count")).to_contain_text("345 pointer chains", timeout=5000)
        ps = calls(page, "pointer_scan_start")[-1]
        assert ps["target"] == 0x7FF6A1001234 and ps["options"] == {"max_depth": 4, "max_offset": 4096, "max_results": 20000, "modules": []} and ps["value_type"] == "u32", ps
        expect(page.locator("#ptr-table tbody tr")).to_have_count(200)
        page.screenshot(path=f"{SHOTS}/07_pointers.png")
        page.locator("#ptr-table tbody tr").first.locator("button").click()
        expect(page.locator(".toast.ok").last).to_contain_text("Added")
        page.locator("#ptr-table tbody tr").first.click(button="right")
        menu_item("Copy").hover()
        menu_item("Address as written").click()
        wait_js(page, "navigator.clipboard.readText().then(t => t.startsWith('[['))")
        assert clipboard() == "[[CrimsonDesert.exe+0x5A1F20]+40]+18", clipboard()
        page.click("#ptr-rescan summary")
        page.fill("#ptr-f-val", "734551")
        page.click("#btn-ptr-f-val")
        expect(page.locator(".toast").last).to_contain_text("Kept 276 of 345 chains")
        expect(page.locator("#ptr-count")).to_contain_text("276 pointer chains")

        step("save and open pointer scan results")
        expect(page.locator("#ptr-unsaved")).to_be_visible()
        page.click("#btn-ptr-save")
        expect(page.locator(".toast.ok").last).to_contain_text("Saved the pointer chains to")
        expect(page.locator("#ptr-unsaved")).to_be_hidden()
        page.click("#btn-ptr-clear")
        page.click(".modal button:has-text('Clear')")
        expect(page.locator("#ptr-count")).to_have_text("No pointer chains")
        page.click("#btn-ptr-open")
        expect(page.locator("#ptr-count")).to_contain_text("276 pointer chains")
        expect(page.locator(".modal")).to_have_count(0)
        # unsaved chains: opening asks first
        page.fill("#ptr-f-val", "734551")
        page.click("#btn-ptr-f-val")
        expect(page.locator("#ptr-count")).to_contain_text("220 pointer chains")
        expect(page.locator("#ptr-unsaved")).to_be_visible()
        page.click("#btn-ptr-open")
        expect(page.locator(".modal h3")).to_have_text("Replace the pointer chains?")
        page.click(".modal button:has-text('Cancel')")
        expect(page.locator("#ptr-count")).to_contain_text("220 pointer chains")
        page.click("#btn-ptr-open")
        page.click(".modal button:has-text('Replace them')")
        expect(page.locator("#ptr-count")).to_contain_text("276 pointer chains")
        expect(page.locator("#ptr-unsaved")).to_be_hidden()
        page.fill("#ptr-f-val", "734551")
        page.click("#btn-ptr-f-val")
        expect(page.locator("#ptr-unsaved")).to_be_visible()  # left unsaved, for the close prompt later

        step("open a table (with unsaved changes)")
        click_file_menu(page, "#menu-file-open")
        expect(page.locator(".modal h3")).to_have_text("Unsaved changes")
        page.click(".modal button:has-text('Continue without saving')")
        expect(page.locator("#table-name")).to_have_text("Crimson Desert")

        step("a table that comes with an extension asks, once, whether to turn it on")
        ext_on = lambda: page.evaluate("window.__MOCK.exts.map(x => x.enabled)")
        ext_setting = lambda: page.evaluate("window.__MOCK.settings.extensions_on_open")
        active_tab = lambda: page.locator("nav.tabs .tab.active").get_attribute("data-tab")
        tab_was = active_tab()
        ask = page.locator(".modal")
        expect(ask.locator("h3")).to_have_text("Turn on this table's extension?")
        expect(ask.locator(".modal-body p").first).to_contain_text('"Crimson Desert" comes with an extension')
        # a row for the extension: a tick box that is ticked, its name, and (the table says
        # nothing about it) where its file is
        expect(ask.locator(".ext-ask-list .ext-ask-row")).to_have_count(1)
        expect(ask.locator(".ext-ask-row b")).to_have_text("crimson_helpers")
        expect(ask.locator(".ext-ask-row input[type=checkbox]")).to_be_checked()
        expect(ask.locator(".ext-ask-row input[type=checkbox]")).to_be_enabled()
        expect(ask.locator(".ext-ask-row .path")).to_contain_text("crimson_helpers.rhai")
        expect(ask.locator(".ext-ask-kept")).to_have_count(0)
        # one sentence or two on what an extension is and can do
        for part in ("small script", "buttons, switches and hotkeys", "read and change the memory", "can't open your files", "people you trust"):
            expect(ask.locator(".warnbox")).to_contain_text(part)
        assert ask.locator(".modal-foot button").all_text_contents() == ["Not now", "Turn on"], ask.locator(".modal-foot button").all_text_contents()
        expect(ask.locator("#ext-always")).not_to_be_checked()
        expect(ask.locator("label.check", has=page.locator("#ext-always"))).to_contain_text("Always turn extensions on when I open a table")
        page.screenshot(path=f"{SHOTS}/07a_ext_question.png")
        assert ext_on() == [False], "nothing is turned on before the answer"
        page.click(".modal button:has-text('Not now')")
        expect(page.locator(".modal")).to_have_count(0)
        expect(page.locator(".toast").last).to_contain_text("Look at the Extensions tab")
        page.wait_for_timeout(400)
        expect(page.locator(".modal")).to_have_count(0)  # asked once for one open
        # ("Not now" is told to the back end, which has nothing to put back here; nothing is remembered)
        assert ext_on() == [False] and not calls(page, "ext_enable")
        assert calls(page, "ext_answer") == [{"cmd": "ext_answer", "on": None, "always": False}], calls(page, "ext_answer")
        assert page.evaluate("window.__MOCK.settings.table_extensions.length") == 0
        assert ext_setting() == "ask", "an answer for this once doesn't change the setting"
        assert active_tab() == tab_was, "the same tab stays in front"
        expect(page.locator("#tab-ext-n")).to_have_text("0/1")

        step("a table opens with every group folded; the arrow in the Name heading unfolds them")
        switch = page.locator(".tab[data-tab=table]")
        switch.click()
        # two groups, both closed: only their headings show, and the one entry that is in no group
        expect(page.locator("#entry-table tr.group")).to_have_count(2)
        assert page.eval_on_selector_all("#entry-table tr.group .caret", "els => els.map(e => e.getAttribute('aria-expanded'))") == ["false", "false"]
        assert page.locator("#entry-table tr.group .caret svg").count() == 2
        assert page.locator("#entry-table tbody tr[data-id] td.name").all_text_contents() == ["Name"]
        assert folded() == ["Money", "Player"], folded()
        assert fa_says() == UNFOLD_ALL, fa_says()
        # (this table names no readme, for itself or for its extension: the Readme button is out of sight)
        expect(page.locator("#btn-table-readme")).to_have_count(1)
        expect(page.locator("#btn-table-readme")).to_be_hidden()
        expect(page.locator(".ext-card .ext-readme")).to_have_count(0)
        # opening is not a change to save, and neither is unfolding
        expect(page.locator("#dirty-dot")).to_be_hidden()
        assert not calls(page, "table_set_folded"), "the back end is not told what is folded"
        page.screenshot(path=f"{SHOTS}/08_table_opens_folded.png")
        unfold_all()
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(5)
        assert folded() == [], folded()
        expect(page.locator("#dirty-dot")).to_be_hidden()
        page.wait_for_timeout(500)
        stam = page.locator("#entry-table tbody tr[data-id]", has_text="Stamina")
        expect(stam.locator("td.val")).to_have_text("??")
        assert "Unknown module" in stam.locator("td.val").get_attribute("title")
        health = page.locator("#entry-table tbody tr[data-id]", has_text="Health")
        expect(health.locator("td.addr .expr")).to_contain_text("pattern F3 0F 10 05")
        page.screenshot(path=f"{SHOTS}/08_table.png")

        step("collapse a group")
        # (this table has groups, so the arrow that folds them all is in the Name heading)
        expect(fa).to_be_visible()
        assert fa_says() == FOLD_ALL, fa_says()
        page.locator("#entry-table tr.group", has_text="Money").click()
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(3)
        assert fa_says() == FOLD_ALL, fa_says()  # the other group is still open
        page.locator("#entry-table tr.group", has_text="Money").click()
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(5)

        step("memory viewer: browse from an entry")
        silver = page.locator("#entry-table tbody tr[data-id]", has_text="Silver")
        silver_addr = page.evaluate("Number(document.querySelector('#entry-table tbody tr[data-id]').dataset.id)") * 8 + 0x1F2A3B4C5D0
        silver.locator("td.name").click(button="right")
        menu_item("Browse memory here").click()
        expect(page.locator("#tab-mem")).to_be_visible()
        expect(page.locator("#mem-table")).to_be_visible()
        assert page.input_value("#mem-mode") == "u32"
        anchor = page.locator("#mem-table td.v.anchor")
        expect(anchor).to_have_text("734551")
        expect(page.locator(f'#mem-table tr[data-a="{silver_addr}"] td.off')).to_have_text("0")
        expect(page.locator(f'#mem-table tr[data-a="{silver_addr + 8}"] td.off')).to_have_text("+8")
        expect(page.locator(f'#mem-table tr[data-a="{silver_addr}"] td.hx')).to_have_text("57 35 0B 00")
        expect(page.locator("#mem-inspect h4")).to_have_text("At " + format(silver_addr, "X"))
        expect(page.locator("#mem-inspect .insp-row", has_text="4 bytes").first.locator(".v")).to_have_text("734551")
        assert page.input_value("#mem-addr") == format(silver_addr, "X")
        # the rows fill the space without spilling over
        wrap = page.locator("#mem-wrap").bounding_box()
        table = page.locator("#mem-table").bounding_box()
        assert table["height"] <= wrap["height"] + 1 and table["height"] > wrap["height"] - 60, (table, wrap)
        page.screenshot(path=f"{SHOTS}/08a_memory.png")

        step("memory viewer: change a value in place, then undo")
        anchor.dblclick()
        inp = page.locator("#mem-table td.v input")
        expect(inp).to_be_visible()
        inp.fill("123")
        inp.press("Enter")
        expect(anchor).to_have_text("123")
        wa = calls(page, "write_addresses")[-1]
        assert wa == {"cmd": "write_addresses", "addrs": [silver_addr], "value_type": "u32", "text": "123"}, wa
        page.locator(".toast.ok .toast-act", has_text="Undo").last.click()
        expect(anchor).to_have_text("734551")

        step("memory viewer: bytes, keyboard, inspector")
        page.select_option("#mem-mode", "bytes")
        expect(page.locator("#mem-table thead th.b")).to_have_count(16)
        expect(page.locator("#mem-table td.b.anchor")).to_have_count(4)
        expect(page.locator("#mem-table td.b.anchor").first).to_have_text("57")
        expect(page.locator(f'#mem-table td.asc span[data-a="{silver_addr + 1}"]')).to_have_text("5")
        page.locator(f'#mem-table td.b[data-a="{silver_addr}"]').click()
        page.keyboard.press("ArrowRight")
        expect(page.locator("#mem-inspect h4")).to_have_text("At " + format(silver_addr + 1, "X"))
        expect(page.locator(f'#mem-table td.b.sel[data-a="{silver_addr + 1}"]')).to_have_count(1)
        expect(page.locator(f'#mem-table td.asc span.sel[data-a="{silver_addr + 1}"]')).to_have_count(1)
        page.keyboard.press("ArrowDown")
        expect(page.locator("#mem-inspect h4")).to_have_text("At " + format(silver_addr + 17, "X"))
        page.keyboard.press("Home")
        expect(page.locator("#mem-inspect h4")).to_have_text("At " + format(silver_addr, "X"))
        first_addr = page.locator("#mem-table tbody tr").first.locator("td.addr").inner_text()
        page.locator("#mem-wrap").hover()
        page.mouse.wheel(0, 300)
        expect(page.locator("#mem-table tbody tr").first.locator("td.addr")).not_to_have_text(first_addr)
        page.keyboard.press("PageUp")
        page.screenshot(path=f"{SHOTS}/08b_memory_bytes.png")

        step("memory viewer: go to an address, values that change flash")
        page.fill("#mem-addr", "1F2A3B4C700")
        page.press("#mem-addr", "Enter")
        expect(page.locator("#mem-table td.chg").first).to_be_visible(timeout=3000)
        expect(page.locator("#mem-back")).to_be_enabled()

        step("memory viewer: follow a pointer, go back")
        page.select_option("#mem-mode", "u64")
        page.fill("#mem-addr", "1F2A3B4C710")
        page.click("#mem-go")
        prow = page.locator("#mem-inspect .insp-row", has_text="Pointer")
        expect(prow.locator(".v")).to_have_text("7FF6A1001234 (CrimsonDesert.exe+0x1234)")
        expect(page.locator("#mem-inspect .insp-place")).to_have_text("")
        prow.locator("button:has-text('Follow')").click()
        expect(page.locator("#mem-addr")).to_have_value("7FF6A1001234")
        expect(page.locator("#mem-inspect .insp-place")).to_have_text("CrimsonDesert.exe+0x1234")
        page.click("#mem-back")
        expect(page.locator("#mem-addr")).to_have_value("1F2A3B4C710")
        page.fill("#mem-addr", "CrimsonDesert.exe+1234")
        page.press("#mem-addr", "Enter")
        expect(page.locator("#mem-addr")).to_have_value("7FF6A1001234")
        page.fill("#mem-addr", "nonsense!")
        page.press("#mem-addr", "Enter")
        expect(page.locator(".toast.error").last).to_contain_text("as an address")

        step("memory viewer: unreadable memory, right-click menu")
        page.fill("#mem-addr", "40")
        page.press("#mem-addr", "Enter")
        expect(page.locator("#mem-table td.v.anchor")).to_have_text("??")
        expect(page.locator("#mem-table td.v.anchor")).to_have_class(re.compile(r"\bbad\b"))
        page.click("#mem-back")
        page.locator("#mem-table td.v.anchor").click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("7FF6A1001234")
        page.screenshot(path=f"{SHOTS}/08c_memory_menu.png")
        n_add = len(calls(page, "entry_add_address"))
        menu_item("Add to table").click()
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'entry_add_address').length > {n_add}")
        ea = calls(page, "entry_add_address")[-1]
        assert ea["addr"] == 0x7FF6A1001234 and ea["value_type"] == "u64", ea
        expect(page.locator(".toast.ok").last).to_contain_text("Added to the table")
        page.locator("#mem-table td.v.anchor").click(button="right")
        menu_item("Copy").hover()
        menu_item("Address as game file + offset").click()
        wait_js(page, "navigator.clipboard.readText().then(t => t.startsWith('CrimsonDesert'))")
        assert clipboard() == "CrimsonDesert.exe+0x1234", clipboard()
        page.locator("#mem-wrap").focus()
        page.keyboard.press("Shift+F10")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("7FF6A1001234")
        page.keyboard.press("Escape")
        # the inspector's "+" adds as that type
        page.locator("#mem-inspect .insp-row", has_text="Double").locator("button").click()
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'entry_add_address').length > {n_add + 1}")
        assert calls(page, "entry_add_address")[-1]["value_type"] == "f64"
        page.click(".tab[data-tab=table]")
        added = page.locator("#entry-table tbody tr[data-id]", has_text="at 7FF6A1001234")
        expect(added).to_have_count(2)
        expect(added.first.locator("td.addr .expr")).to_have_text("CrimsonDesert.exe+0x1234")
        added.nth(0).locator("td.name").click()
        added.nth(1).locator("td.name").click(modifiers=["Control"])
        page.keyboard.press("Delete")
        page.click(".modal button:has-text('Delete')")
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(5)

        step("extensions: consent, controls, errors")
        page.click(".tab[data-tab=ext]")
        expect(page.locator(".ext-card")).to_have_count(1)
        page.click(".ext-card button:has-text('Turn on')")
        expect(page.locator(".modal h3")).to_have_text("Turn on this extension?")
        page.screenshot(path=f"{SHOTS}/09_consent.png")
        page.click(".modal button:has-text('Turn on')")
        expect(page.locator(".ext-card .pill.on")).to_be_visible()
        page.click(".ext-controls button:has-text('Max silver')")
        expect(page.locator(".ext-controls .ctl-label b")).to_have_text("1", timeout=3000)
        page.locator(".ext-controls label.check input").check()
        page.wait_for_timeout(300)
        assert page.evaluate("window.__MOCK.exts[0].on") is True
        num = page.locator(".ext-controls .ctl-num input")
        num.fill("lots")
        num.press("Enter")
        expect(page.locator(".toast.error").last).to_contain_text("not a number")
        page.click("#btn-ext-add")
        expect(page.locator(".ext-card")).to_have_count(2)
        page.locator(".ext-card").nth(1).locator("button:has-text('Turn on')").click()
        page.click(".modal button:has-text('Turn on')")
        expect(page.locator(".ext-card").nth(1).locator(".ext-err")).to_contain_text("Syntax error")
        expect(page.locator(".ext-card").nth(1).locator(".pill.bad")).to_be_visible()
        page.screenshot(path=f"{SHOTS}/10_extensions.png")
        # the card's right-click menu
        page.locator(".ext-card").nth(0).locator(".ext-head .name").click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("crimson_helpers")
        menu_item("Copy file path").click()
        wait_js(page, "navigator.clipboard.readText().then(t => t.endsWith('crimson_helpers.rhai'))")
        # second time: no consent prompt for the same file this session
        page.locator(".ext-card").nth(0).locator("button:has-text('Turn off')").click()
        expect(page.locator(".ext-card").nth(0).locator(".pill")).to_have_text("Off")
        page.locator(".ext-card").nth(0).locator("button:has-text('Turn on')").click()
        expect(page.locator(".ext-card").nth(0).locator(".pill.on")).to_be_visible()
        expect(page.locator(".modal")).to_have_count(0)

        step("extensions: a line of text has a row of its own")
        # (asked for on 2026-11-22: a short line used to sit on the same row as the button
        # and the switch that came after it)
        row = page.locator(".ext-card").nth(0).locator(".ext-controls")
        line = row.locator(".ctl-label").bounding_box()
        others = [c.bounding_box() for c in row.locator("> :not(.ctl-label)").all()]
        assert len(others) == 3, others
        for o in others:
            assert o["y"] + o["height"] <= line["y"] + 1 or o["y"] >= line["y"] + line["height"] - 1, ("a control shares the line's row", line, o)
        inner = row.evaluate("e => { const s = getComputedStyle(e); return e.clientWidth - parseFloat(s.paddingLeft) - parseFloat(s.paddingRight); }")
        assert abs(line["width"] - inner) < 1.5, ("the line must be as wide as the row", line, inner)

        step("extensions: a section is a block of its own, holding only its own controls")
        card = page.locator(".ext-card").nth(0)
        n_inv = lambda: len(calls(page, "ext_invoke"))
        # an extension that never calls ui_section looks as it always did: one row of controls
        expect(card.locator(".ext-section")).to_have_count(0)
        expect(card.locator(".ext-controls")).to_have_count(1)
        expect(card.locator(".ext-controls > *")).to_have_count(4)
        # the script is changed to use ui_section, and read again
        page.evaluate("window.__MOCK.exts[0].sections = true")
        reload_extension(page, card)
        sections = card.locator(".ext-section")
        expect(sections).to_have_count(2)
        expect(card.locator(".ext-section-title")).to_have_text(["Silver", "Stamina"])
        silver, stamina = sections.nth(0), sections.nth(1)
        # what the script added before its first section stays on top, without a title
        top = card.locator(":scope > .ext-controls")
        expect(top).to_have_count(1)
        expect(top.locator("> *")).to_have_count(1)
        expect(top.locator(".ctl-label")).to_contain_text("Presses")
        # each section holds its own controls and nothing else
        expect(silver.locator(".ext-controls > *")).to_have_count(2)
        expect(silver.locator("button", has_text="Max silver")).to_have_count(1)
        expect(silver.locator(".ctl-num")).to_have_count(1)
        expect(silver.locator("label.check")).to_have_count(0)
        expect(stamina.locator(".ext-controls > *")).to_have_count(1)
        expect(stamina.locator("label.check")).to_have_text("Infinite stamina")
        expect(stamina.locator("button")).to_have_count(0)
        # the blocks are under one another, each as wide as the card, with the title above the controls
        bt, b1, b2, bc = top.bounding_box(), silver.bounding_box(), stamina.bounding_box(), card.bounding_box()
        assert bt["y"] + bt["height"] <= b1["y"] + 1 and b1["y"] + b1["height"] <= b2["y"] + 1, (bt, b1, b2)
        assert abs(b1["x"] - b2["x"]) < 1 and abs(b1["width"] - b2["width"]) < 1 and b1["width"] >= bc["width"] - 4, (b1, b2, bc)
        title, row = silver.locator(".ext-section-title").bounding_box(), silver.locator(".ext-controls").bounding_box()
        assert title["y"] + title["height"] <= row["y"] + 1, (title, row)
        page.screenshot(path=f"{SHOTS}/10a_ext_sections.png")
        # the controls work as before, wherever they are
        n = n_inv()
        silver.locator("button", has_text="Max silver").click()
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'ext_invoke').length > {n}")
        assert calls(page, "ext_invoke")[-1] == {"cmd": "ext_invoke", "index": 0, "control": 2, "value": None}, calls(page, "ext_invoke")[-1]
        expect(top.locator(".ctl-label b")).to_have_text("2", timeout=3000)
        stamina.locator("label.check input").uncheck()
        wait_js(page, "window.__MOCK.exts[0].on === false")
        assert calls(page, "ext_invoke")[-1] == {"cmd": "ext_invoke", "index": 0, "control": 5, "value": "false"}, calls(page, "ext_invoke")[-1]
        # a switch moved from outside (the script itself, a hotkey) follows inside its section too
        page.evaluate("window.__MOCK.exts[0].on = true")
        expect(stamina.locator("label.check input")).to_be_checked(timeout=3000)
        # back to the script without sections, for the steps that follow
        page.evaluate("window.__MOCK.exts[0].sections = false")
        reload_extension(page, card)
        expect(card.locator(".ext-section")).to_have_count(0)
        expect(card.locator(".ext-controls > *")).to_have_count(4)

        # ---- pickers: a list to search and choose from (ui_picker)
        # The fake script has "Replace [an item of yours] with [an item to get]" and a Replace
        # button in one section: 300 items in the bags, 5,000 the game has. The first picker has a
        # text function; the second shows the row picked last. A third, small one is in another
        # section, next to a switch.
        step("extensions: a picker is a button that shows the choice, or Choose… when there is none")
        page.evaluate("window.__MOCK.exts[0].pickers = true")
        reload_extension(page, card)
        pk_sec = card.locator(".ext-section").nth(0)
        expect(pk_sec.locator(".ext-section-title")).to_have_text("Replace an item")
        pk_btn = lambda label: card.locator(f".ctl-pick:has(.pick-label:text-is({json.dumps(label)})) .pick-btn")
        pk_shown = lambda label: pk_btn(label).locator(".pick-text")
        pk_pop = page.locator(".pick-pop")
        pk_search = page.locator(".pick-pop input.pick-search")
        pk_count = page.locator(".pick-pop .pick-count")
        pk_rows = page.locator(".pick-pop .pick-row")
        pk_active = page.locator(".pick-pop .pick-row.active .t")
        pk_n = lambda cmd: len(calls(page, cmd))
        pk_inside = lambda b, w=1280, h=800: b["x"] >= 0 and b["y"] >= 0 and b["x"] + b["width"] <= w and b["y"] + b["height"] <= h
        pk_on_button = "document.activeElement && document.activeElement.classList.contains('pick-btn')"
        def pk_picked(n):
            # the choice the window sent to the back end, once there are n of them
            wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'ext_picker_pick').length >= {n}")
            assert pk_n("ext_picker_pick") == n, calls(page, "ext_picker_pick")
            return calls(page, "ext_picker_pick")[-1]
        # it is one of the section's controls, in the order the script added them: two pickers and a button
        expect(pk_sec.locator(".ext-controls > *")).to_have_count(3)
        assert pk_sec.locator(".ext-controls > *").evaluate_all("els => els.map(e => e.className.split(' ')[0])") == ["ctl-pick", "ctl-pick", "btn"]
        expect(card.locator(".ctl-pick .pick-label")).to_have_text(["Replace", "with", "Difficulty"])
        for pk_label in ("Replace", "with", "Difficulty"):
            expect(pk_shown(pk_label)).to_have_text("Choose…")
            expect(pk_btn(pk_label)).to_have_class(re.compile(r"\bunset\b"))
            expect(pk_btn(pk_label)).to_have_attribute("aria-expanded", "false")
        expect(pk_pop).to_have_count(0)
        assert pk_n("ext_picker_rows") == 0, "the script isn't asked for rows until a list is opened"
        page.screenshot(path=f"{SHOTS}/10b_ext_pickers.png")

        step("extensions: a click opens the picker's list, with the keyboard in its search box")
        pk_btn("with").click()
        expect(pk_pop).to_have_count(1)
        expect(pk_btn("with")).to_have_attribute("aria-expanded", "true")
        wait_js(page, "document.activeElement && document.activeElement.classList.contains('pick-search')")
        # the rows were asked for at this moment, for this picker (its control number)
        assert calls(page, "ext_picker_rows") == [{"cmd": "ext_picker_rows", "index": 0, "control": 3}], calls(page, "ext_picker_rows")
        expect(pk_count).to_have_text("5,000 to choose from")
        # a row shows its text, and its note dimmer beside it
        expect(pk_rows.first.locator(".t")).to_have_text("Potion of Greater Healing I")
        expect(pk_rows.first.locator(".n")).to_have_text("potion · common")
        expect(pk_rows.first).to_have_class(re.compile(r"\bactive\b"))
        dim = page.evaluate("(() => { const r = document.querySelector('.pick-pop .pick-row'); return [getComputedStyle(r.querySelector('.t')).color, getComputedStyle(r.querySelector('.n')).color]; })()")
        assert dim[0] != dim[1], dim
        # the list opens under its button, lined up with it, inside the window
        pk_b, pk_p = pk_btn("with").bounding_box(), pk_pop.bounding_box()
        assert pk_p["y"] >= pk_b["y"] + pk_b["height"] - 1 and abs(pk_p["x"] - pk_b["x"]) <= 2 and pk_inside(pk_p), (pk_b, pk_p)
        page.screenshot(path=f"{SHOTS}/10c_picker_open.png")

        step("extensions: typing narrows the picker's list, and it says how many rows match")
        page.keyboard.type("heal potion")
        expect(pk_count).to_have_text("200 of 5,000 match")
        pk_texts = pk_rows.locator(".t").all_text_contents()
        assert pk_texts and all("Potion" in t and "Healing" in t for t in pk_texts), pk_texts
        # the first match is ready for Enter
        expect(pk_active).to_have_text("Potion of Greater Healing I")
        # upper and lower case count the same, the words can come in any order, and a word may be in the note
        pk_search.fill("RARE Potion HEAL")
        expect(pk_count).to_have_text("50 of 5,000 match")
        pk_notes = pk_rows.locator(".n").all_text_contents()
        assert pk_notes and all(n == "potion · rare" for n in pk_notes), pk_notes
        page.screenshot(path=f"{SHOTS}/10d_picker_narrowed.png")
        # nothing matches: the list says so, and Enter picks nothing
        pk_search.fill("potion zzz")
        expect(pk_count).to_have_text("0 of 5,000 match")
        expect(pk_rows).to_have_count(0)
        expect(pk_pop.locator(".pick-none")).to_have_text("Nothing matches \"potion zzz\".")
        page.keyboard.press("Enter")
        page.wait_for_timeout(150)
        expect(pk_pop).to_have_count(1)
        assert pk_n("ext_picker_pick") == 0
        # one match
        pk_search.fill("elixir swift fire xx")
        expect(pk_count).to_have_text("1 of 5,000 match")
        # an empty box shows everything again
        pk_search.fill("")
        expect(pk_count).to_have_text("5,000 to choose from")

        step("extensions: a click on a row picks it and closes the list")
        pk_search.fill("greater healing iv potion")
        expect(pk_count).to_have_text("2 of 5,000 match")
        assert pk_rows.locator(".t").all_text_contents() == ["Potion of Greater Healing IV", "Potion of Greater Healing XIV"], pk_rows.locator(".t").all_text_contents()
        # the row under the pointer is the one marked, once the pointer has moved inside the list
        expect(pk_active).to_have_text("Potion of Greater Healing IV")
        pk_rows.nth(0).hover()
        pk_rows.nth(1).hover()
        expect(pk_active).to_have_text("Potion of Greater Healing XIV")
        # ...and the arrow keys carry on from there, with the pointer resting where it is
        page.keyboard.press("ArrowUp")
        expect(pk_active).to_have_text("Potion of Greater Healing IV")
        page.wait_for_timeout(150)
        expect(pk_active).to_have_text("Potion of Greater Healing IV")
        pk_rows.nth(1).click()
        expect(pk_pop).to_have_count(0)
        # the window sends which list it was and where the row is in it; the key never left the back end
        pk_call = pk_picked(1)
        assert set(pk_call) == {"cmd", "index", "control", "list", "row"} and pk_call["index"] == 0 and pk_call["control"] == 3 and pk_call["row"] == 13 and isinstance(pk_call["list"], int), pk_call
        assert page.evaluate("window.__MOCK.exts[0].want") == 13
        # a picker without a text function shows the row that was picked
        expect(pk_shown("with")).to_have_text("Potion of Greater Healing XIV")
        expect(pk_btn("with")).not_to_have_class(re.compile(r"\bunset\b"))
        expect(pk_btn("with")).to_have_attribute("aria-expanded", "false")

        step("extensions: a picker works from the keyboard: Enter or Space, Up and Down, Enter, Esc")
        pk_btn("Replace").focus()
        page.keyboard.press("Enter")
        expect(pk_pop).to_have_count(1)
        expect(pk_count).to_have_text("300 to choose from")
        expect(pk_rows.first.locator(".n")).to_have_text("x1")
        page.keyboard.type("scroll")
        expect(pk_count).to_have_text("62 of 300 match")
        expect(pk_active).to_have_text("Scroll of Greater Healing XII")
        page.keyboard.press("ArrowUp")  # already at the top: stays there
        expect(pk_active).to_have_text("Scroll of Greater Healing XII")
        page.keyboard.press("ArrowDown")
        page.keyboard.press("ArrowDown")
        expect(pk_active).to_have_text("Scroll of Greater Flight IV")
        page.keyboard.press("ArrowUp")
        expect(pk_active).to_have_text("Scroll of Greater Strength VIII")
        expect(pk_pop.locator(".pick-row.active")).to_have_count(1)
        pk_asked = pk_n("ext_picker_rows")
        page.keyboard.down("Enter")
        expect(pk_pop).to_have_count(0)
        pk_call = pk_picked(2)
        # Enter held down a moment longer repeats: that doesn't open the list again
        wait_js(page, pk_on_button)
        page.keyboard.down("Enter")
        page.keyboard.down("Enter")
        page.wait_for_timeout(200)
        page.keyboard.up("Enter")
        expect(pk_pop).to_have_count(0)
        assert pk_n("ext_picker_rows") == pk_asked, "the list was not asked for again"
        assert pk_call["control"] == 2 and pk_call["row"] == 64, pk_call
        assert page.evaluate("window.__MOCK.exts[0].have") == 64
        # this picker has a text function: it shows what the script says
        expect(pk_shown("Replace")).to_have_text("Scroll of Greater Strength VIII")
        # the keyboard is back on the picker's button, and Space opens the list as well
        wait_js(page, pk_on_button)
        page.keyboard.press("Space")
        expect(pk_pop).to_have_count(1)
        # the list opens at the row that is chosen
        expect(pk_active).to_have_text("Scroll of Greater Strength VIII")
        pk_box = pk_pop.locator(".pick-list").bounding_box()
        pk_row_box = pk_pop.locator(".pick-row.active").bounding_box()
        assert pk_row_box["y"] >= pk_box["y"] - 1 and pk_row_box["y"] + pk_row_box["height"] <= pk_box["y"] + pk_box["height"] + 1, (pk_box, pk_row_box)
        # Page Down moves a screenful, and the marked row stays in view
        for _ in range(4):
            page.keyboard.press("PageDown")
        pk_at = int(pk_pop.locator(".pick-row.active").get_attribute("data-row"))
        assert pk_at >= 64 + 4 * 8, pk_at
        pk_row_box = pk_pop.locator(".pick-row.active").bounding_box()
        assert pk_row_box["y"] >= pk_box["y"] - 1 and pk_row_box["y"] + pk_row_box["height"] <= pk_box["y"] + pk_box["height"] + 1, (pk_box, pk_row_box)
        page.keyboard.press("PageUp")
        assert int(pk_pop.locator(".pick-row.active").get_attribute("data-row")) < pk_at
        # Esc closes the list without picking, and the keyboard is on the button again
        page.keyboard.type("oil")
        page.keyboard.press("Escape")
        expect(pk_pop).to_have_count(0)
        page.wait_for_timeout(150)
        assert pk_n("ext_picker_pick") == 2
        expect(pk_shown("Replace")).to_have_text("Scroll of Greater Strength VIII")
        wait_js(page, pk_on_button)
        # so does a click somewhere else...
        pk_btn("Replace").click()
        expect(pk_pop).to_have_count(1)
        page.locator("#status-bar").click()
        expect(pk_pop).to_have_count(0)
        # ...and a second click on the button
        pk_btn("Replace").click()
        expect(pk_pop).to_have_count(1)
        pk_btn("Replace").click()
        expect(pk_pop).to_have_count(0)
        # while the list is open, a click inside it that isn't on a row puts the keyboard back in
        # the search box, wherever it had gone
        pk_btn("Replace").click()
        expect(pk_pop).to_have_count(1)
        pk_btn("Replace").evaluate("b => b.focus()")
        wait_js(page, pk_on_button)
        pk_count.click()
        wait_js(page, "document.activeElement && document.activeElement.classList.contains('pick-search')")
        expect(pk_pop).to_have_count(1)
        page.keyboard.press("Escape")
        expect(pk_pop).to_have_count(0)
        page.wait_for_timeout(150)
        assert pk_n("ext_picker_pick") == 2

        step("extensions: a picker with a text function follows the script, and its rows are asked for each time")
        # the Replace button turns the item of yours into the item to get: the first picker shows
        # that place's new name, though nothing was picked in it
        pk_sec.locator(".ext-controls > button.btn").click()
        expect(pk_shown("Replace")).to_have_text("Potion of Greater Healing XIV")
        expect(pk_btn("Replace")).to_have_attribute("title", "Potion of Greater Healing XIV")
        # the list is made again when it is opened: the new name is in it, at the same place
        pk_asked = pk_n("ext_picker_rows")
        pk_btn("Replace").click()
        expect(pk_pop).to_have_count(1)
        assert pk_n("ext_picker_rows") == pk_asked + 1
        expect(pk_active).to_have_text("Potion of Greater Healing XIV")
        assert pk_pop.locator(".pick-row.active").get_attribute("data-row") == "64"
        expect(pk_pop.locator(".pick-row.active .n")).to_have_text("x2")
        page.keyboard.press("Escape")
        expect(pk_pop).to_have_count(0)

        step("extensions: a small choice is a picker too, and a row that is only a text is its own key")
        pk_game = card.locator(".ext-section").nth(1)
        assert pk_game.locator(".ext-controls > *").evaluate_all("els => els.map(e => e.className.split(' ')[0])") == ["check", "ctl-pick"]
        pk_btn("Difficulty").click()
        expect(pk_count).to_have_text("3 to choose from")
        assert pk_rows.locator(".t").all_text_contents() == ["Story", "Normal", "Hard"], pk_rows.locator(".t").all_text_contents()
        expect(pk_rows.locator(".n")).to_have_count(0)  # no notes, so no room kept for them
        # a short list is only as tall as its rows
        pk_box = pk_pop.locator(".pick-list").bounding_box()
        assert pk_box["height"] < 100, pk_box
        page.keyboard.press("ArrowDown")
        page.keyboard.press("Enter")
        expect(pk_pop).to_have_count(0)
        pk_call = pk_picked(3)
        assert pk_call["control"] == 7 and pk_call["row"] == 1, pk_call
        assert page.evaluate("window.__MOCK.exts[0].level") == "Normal"
        expect(pk_shown("Difficulty")).to_have_text("Normal")
        # a list with nothing in it says so, and there is nothing to pick
        page.evaluate("window.__MOCK.exts[0].noLevels = true")
        pk_btn("Difficulty").click()
        expect(pk_count).to_have_text("This list is empty.")
        expect(pk_rows).to_have_count(0)
        expect(pk_pop.locator(".pick-none")).to_be_hidden()
        page.keyboard.press("Enter")
        page.wait_for_timeout(100)
        expect(pk_pop).to_have_count(1)
        page.keyboard.press("Escape")
        expect(pk_pop).to_have_count(0)
        assert pk_n("ext_picker_pick") == 3
        expect(pk_shown("Difficulty")).to_have_text("Normal")
        page.evaluate("window.__MOCK.exts[0].noLevels = false")
        # the switch beside it still works
        pk_game.locator("label.check input").uncheck()
        wait_js(page, "window.__MOCK.exts[0].on === false")
        pk_game.locator("label.check input").check()
        wait_js(page, "window.__MOCK.exts[0].on === true")

        step("extensions: a list of thousands of rows stays quick: only the rows in view are drawn")
        # the most rows put in the page in one go, from before the list is opened
        page.evaluate("""(() => {
            window.__pickMost = 0;
            window.__pickWatch = new MutationObserver(records => {
                for (const r of records) {
                    const n = [...r.addedNodes].filter(e => e.classList && e.classList.contains('pick-row')).length;
                    window.__pickMost = Math.max(window.__pickMost, n);
                }
            });
            window.__pickWatch.observe(document.body, { childList: true, subtree: true });
        })()""")
        pk_btn("with").click()
        expect(pk_count).to_have_text("5,000 to choose from")
        assert 5 <= pk_rows.count() <= 40, pk_rows.count()
        pk_most = page.evaluate("window.__pickMost")
        assert 5 <= pk_most <= 40, f"opening the list put {pk_most} rows in the page at once"
        # how long the window takes to narrow 5,000 rows and draw what is left, at its slowest
        pk_narrow = """(() => {
            const box = document.querySelector('.pick-pop .pick-search');
            let worst = 0;
            for (const q of QUERIES) {
                const t = performance.now();
                box.value = q;
                box.dispatchEvent(new Event('input', { bubbles: true }));
                worst = Math.max(worst, performance.now() - t);
            }
            return worst;
        })()"""
        pk_ms = page.evaluate(pk_narrow.replace("QUERIES", json.dumps(["p", "po", "pot", "potion s", "potion sw", "wand iron xx", ""])))
        assert pk_ms < 100, f"narrowing 5,000 rows took {pk_ms} ms"
        print(f"     narrowing 5,000 rows and drawing the result: {pk_ms:.1f} ms at the slowest", flush=True)
        expect(pk_count).to_have_text("5,000 to choose from")
        # scrolling to the far end: the last row is there, and still only a screenful is drawn
        pk_box = pk_pop.locator(".pick-list").bounding_box()
        page.mouse.move(pk_box["x"] + 60, pk_box["y"] + 60)
        page.mouse.wheel(0, 400000)
        expect(pk_rows.last.locator(".t")).to_have_text("Elixir of Swift Fire XX")
        assert 5 <= pk_rows.count() <= 40, pk_rows.count()
        pk_row_box = pk_rows.last.bounding_box()
        assert pk_row_box["y"] + pk_row_box["height"] <= pk_box["y"] + pk_box["height"] + 1, (pk_box, pk_row_box)
        page.screenshot(path=f"{SHOTS}/10e_picker_far_end.png")
        pk_ms = page.evaluate("""(() => {
            const list = document.querySelector('.pick-pop .pick-list');
            let worst = 0;
            for (let i = 0; i < 40; i++) {
                const t = performance.now();
                list.scrollTop = (i * 2731) % (list.scrollHeight - list.clientHeight);
                list.dispatchEvent(new Event('scroll'));
                void list.offsetHeight;
                worst = Math.max(worst, performance.now() - t);
            }
            return worst;
        })()""")
        assert pk_ms < 100, f"drawing after a scroll took {pk_ms} ms"
        print(f"     drawing the rows in view after a scroll: {pk_ms:.1f} ms at the slowest", flush=True)
        page.keyboard.press("Escape")
        # a script that gives more rows than a list shows: the list says so, and stays quick
        page.evaluate("window.__MOCK.exts[0].manyRows = true")
        pk_btn("with").click()
        expect(pk_count).to_have_text("20,000 to choose from")
        expect(pk_pop.locator(".pick-cut")).to_have_text("Only the first 20,000 of 20,003 rows are in this list.")
        assert 5 <= pk_rows.count() <= 40, pk_rows.count()
        pk_ms = page.evaluate(pk_narrow.replace("QUERIES", json.dumps(["t", "tr", "trinket 1", "trinket 19", "trinket 1999"])))
        assert pk_ms < 150, f"narrowing 20,000 rows took {pk_ms} ms"
        print(f"     narrowing 20,000 rows and drawing the result: {pk_ms:.1f} ms at the slowest", flush=True)
        expect(pk_count).to_have_text("12 of 20,000 match")  # Trinket 1999, 11999 and 19990 to 19999
        pk_most = page.evaluate("window.__pickMost")
        assert 5 <= pk_most <= 40, f"at some moment {pk_most} rows were put in the page at once"
        page.evaluate("window.__pickWatch.disconnect()")
        page.screenshot(path=f"{SHOTS}/10f_picker_cut.png")
        page.keyboard.press("Escape")
        page.evaluate("window.__MOCK.exts[0].manyRows = false")

        step("extensions: a picker's errors are shown, and the list is never left open")
        pk_before = pk_shown("with").text_content()
        # the script's function for the rows fails: nothing opens, and the next click works
        page.evaluate("window.__MOCK.exts[0].rowsFail = true")
        pk_btn("with").click()
        expect(page.locator(".toast.error").last).to_contain_text("Couldn't open the list for \"with\"")
        expect(pk_pop).to_have_count(0)
        expect(pk_btn("with")).to_be_enabled()
        page.evaluate("window.__MOCK.exts[0].rowsFail = false")
        pk_btn("with").click()
        expect(pk_pop).to_have_count(1)
        # the list is opened again behind the window's back: the choice from the older list isn't taken
        page.evaluate("window.__TAURI__.core.invoke('ext_picker_rows', { index: 0, control: 3 })")
        page.wait_for_timeout(100)
        pk_rows.nth(2).click()
        expect(pk_pop).to_have_count(0)
        expect(page.locator(".toast.error").last).to_contain_text("Nothing was picked from the list for \"with\"")
        pk_picked(4)
        assert page.evaluate("window.__MOCK.exts[0].want") == 13, "the script was not handed anything"
        expect(pk_shown("with")).to_have_text(pk_before)
        # the script's function for the choice fails
        page.evaluate("window.__MOCK.exts[0].pickFail = true")
        pk_btn("with").click()
        expect(pk_pop).to_have_count(1)
        page.keyboard.type("wand")
        page.keyboard.press("Enter")
        expect(pk_pop).to_have_count(0)
        expect(page.locator(".toast.error").last).to_contain_text("can't be replaced")
        pk_picked(5)
        expect(pk_shown("with")).to_have_text(pk_before)
        page.evaluate("window.__MOCK.exts[0].pickFail = false")
        # each of them is in the Log, under the extension's name
        page.click(".tab[data-tab=log]")
        wait_js(page, "[...document.querySelectorAll('#log-list .log-line.error .x')].some(x => x.textContent.includes(\"can't be replaced\"))")
        pk_log = page.eval_on_selector_all("#log-list .log-line.error", "els => els.filter(l => l.querySelector('.s').textContent === 'crimson_helpers').map(l => l.querySelector('.x').textContent)")
        for pk_part in ("Only the first 20000 rows of the list for \"with\" are shown", "Couldn't open the list for \"with\"", "Nothing was picked from the list for \"with\"", "can't be replaced"):
            assert any(pk_part in l for l in pk_log), (pk_part, pk_log)
        page.click(".tab[data-tab=ext]")
        # ...and the picker still works after all that
        pk_btn("with").click()
        expect(pk_pop).to_have_count(1)
        page.keyboard.type("oil of iron fire xx")
        expect(pk_count).to_have_text("1 of 5,000 match")
        page.keyboard.press("Enter")
        expect(pk_shown("with")).to_have_text("Oil of Iron Fire XX")
        pk_picked(6)

        step("extensions: rows that arrive late don't open a list nobody is waiting for")
        # the script takes a while over the first picker's rows. Meanwhile the second picker is
        # opened: its list is the one shown, and it stays when the first one's rows arrive
        page.evaluate("window.__MOCK.exts[0].slowYours = 400")
        pk_asked = pk_n("ext_picker_rows")
        pk_btn("Replace").click()
        pk_btn("with").click()
        expect(pk_count).to_have_text("5,000 to choose from")
        page.wait_for_timeout(700)
        assert pk_n("ext_picker_rows") == pk_asked + 2
        expect(pk_pop).to_have_count(1)
        expect(pk_count).to_have_text("5,000 to choose from")
        expect(pk_btn("with")).to_have_attribute("aria-expanded", "true")
        expect(pk_btn("Replace")).to_have_attribute("aria-expanded", "false")
        page.keyboard.press("Escape")
        expect(pk_pop).to_have_count(0)
        # the tab is left and come back to while the rows are being made: no list opens by itself
        pk_btn("Replace").click()
        page.click(".tab[data-tab=log]")
        page.click(".tab[data-tab=ext]")
        page.wait_for_timeout(700)
        expect(pk_pop).to_have_count(0)
        # a click on the same button while its rows are on their way doesn't ask twice
        pk_asked = pk_n("ext_picker_rows")
        pk_btn("Replace").click()
        pk_btn("Replace").click()
        expect(pk_count).to_have_text("300 to choose from", timeout=3000)
        assert pk_n("ext_picker_rows") == pk_asked + 1
        page.keyboard.press("Escape")
        expect(pk_pop).to_have_count(0)
        page.evaluate("window.__MOCK.exts[0].slowYours = 0")

        step("extensions: a row that can't be picked is greyed out, says why, and is passed over")
        page.evaluate("window.__MOCK.exts[0].someOff = true")
        pk_before = pk_n("ext_picker_pick")
        pk_btn("Difficulty").click()
        # it says how many can be chosen, and every row is there with its reason
        expect(pk_count).to_have_text("2 to choose from, 3 greyed out")
        assert pk_rows.locator(".t").all_text_contents() == ["Easy", "Story", "Normal", "Hard", "Unfair"]
        assert pk_rows.locator(".n").all_text_contents() == ["too late for that", "Story is on"]
        assert pk_rows.evaluate_all("els => els.map(e => e.getAttribute('aria-disabled'))") == ["true", None, "true", "true", None]
        pk_ink = pk_rows.evaluate_all("els => els.map(e => { const t = e.querySelector('.t'); return getComputedStyle(t).color + ' ' + getComputedStyle(e).opacity; })")
        assert pk_ink[0] == pk_ink[2] == pk_ink[3] != pk_ink[1] == pk_ink[4], pk_ink
        # "Normal" is chosen and can't be picked now, so the next one that can is marked; the arrow
        # keys go past the greyed ones, and stay where they are when nothing else is left that way
        expect(pk_shown("Difficulty")).to_have_text("Normal")
        expect(pk_active).to_have_text("Unfair")
        page.keyboard.press("ArrowUp")
        expect(pk_active).to_have_text("Story")
        page.keyboard.press("ArrowUp")
        expect(pk_active).to_have_text("Story")
        page.keyboard.press("ArrowDown")
        expect(pk_active).to_have_text("Unfair")
        page.keyboard.press("PageUp")
        expect(pk_active).to_have_text("Story")
        page.keyboard.press("PageDown")
        expect(pk_active).to_have_text("Unfair")
        page.screenshot(path=f"{SHOTS}/10h_picker_greyed.png")
        # the pointer doesn't mark one, and a click on one does nothing: the list stays open
        pk_rows.nth(1).hover()
        pk_rows.nth(4).hover()
        pk_rows.nth(2).hover()
        expect(pk_active).to_have_text("Unfair")
        pk_rows.nth(2).click(force=True)
        page.wait_for_timeout(150)
        expect(pk_pop).to_have_count(1)
        # the search finds them too, also by the reason, and Enter picks nothing when only they are left
        page.keyboard.type("too late")
        expect(pk_count).to_have_text("1 of 5 match")
        expect(pk_active).to_have_count(0)
        page.keyboard.press("ArrowDown")
        page.keyboard.press("Enter")
        page.wait_for_timeout(150)
        expect(pk_pop).to_have_count(1)
        assert pk_n("ext_picker_pick") == pk_before
        # with others left as well, Enter picks the first one that can be picked
        pk_search.fill("a")
        expect(pk_count).to_have_text("4 of 5 match")
        expect(pk_active).to_have_text("Unfair")
        page.keyboard.press("Enter")
        expect(pk_pop).to_have_count(0)
        pk_call = pk_picked(pk_before + 1)
        assert pk_call["row"] == 4, pk_call
        expect(pk_shown("Difficulty")).to_have_text("Unfair")
        page.evaluate("window.__MOCK.exts[0].someOff = false")

        step("extensions: a list's rows can have a second line, which the search looks through too")
        pk_btn("Difficulty").click()
        pk_plain = pk_rows.nth(0).bounding_box()["height"]
        pk_plain_width = pk_pop.bounding_box()["width"]
        assert pk_rows.locator(".m").count() == 0
        page.keyboard.press("Escape")
        page.evaluate("window.__MOCK.exts[0].twoLines = true")
        pk_before = pk_n("ext_picker_pick")
        pk_btn("Difficulty").click()
        expect(pk_count).to_have_text("34 to choose from, 1 greyed out")
        assert pk_rows.nth(0).locator(".m").text_content() == "Half the damage, no traps"
        assert pk_rows.nth(3).locator(".m").count() == 0
        # the rows are taller, all alike, and don't lie over each other; the list is wider
        pk_tall = pk_rows.evaluate_all("els => els.map(e => { const r = e.getBoundingClientRect(); return [Math.round(r.top), Math.round(r.height)]; })")
        assert all(h > pk_plain + 8 for _, h in pk_tall) and all(b[0] - a[0] == a[1] for a, b in zip(pk_tall, pk_tall[1:])), pk_tall
        assert pk_pop.bounding_box()["width"] > pk_plain_width + 60
        # the second line is under the text, starts where it starts, and is inside its row
        for pk_i in range(3):
            pk_t, pk_m, pk_r = (pk_rows.nth(pk_i).locator(".t").bounding_box(), pk_rows.nth(pk_i).locator(".m").bounding_box(), pk_rows.nth(pk_i).bounding_box())
            assert pk_m["y"] >= pk_t["y"] + pk_t["height"] - 1 and abs(pk_m["x"] - pk_t["x"]) < 1, (pk_t, pk_m)
            assert pk_t["y"] >= pk_r["y"] and pk_m["y"] + pk_m["height"] <= pk_r["y"] + pk_r["height"] + 0.5, (pk_t, pk_m, pk_r)
        # one that is too long is cut off, and pointing at the row says all of it
        pk_long = pk_rows.nth(4)
        assert pk_long.locator(".m").evaluate("e => e.scrollWidth > e.clientWidth")
        assert pk_long.get_attribute("title").startswith("Unfair  (hard)\nThree times the damage") and pk_long.get_attribute("title").endswith("ask double")
        page.screenshot(path=f"{SHOTS}/10i_picker_second_line.png")
        # going down keeps the marked row in view, whole
        for _ in range(3):
            page.keyboard.press("PageDown")
        for _ in range(4):
            page.keyboard.press("ArrowDown")
        pk_box = pk_pop.locator(".pick-list").bounding_box()
        pk_row_box = pk_active.bounding_box()
        assert pk_row_box["y"] >= pk_box["y"] - 1 and pk_row_box["y"] + pk_row_box["height"] <= pk_box["y"] + pk_box["height"] + 1, (pk_box, pk_row_box)
        # the search looks through the second lines, also together with the text
        page.keyboard.type("damage")
        expect(pk_count).to_have_text("3 of 35 match")
        assert pk_rows.locator(".t").all_text_contents() == ["Story", "Hard", "Unfair"]
        pk_search.fill("unfair traps")
        expect(pk_count).to_have_text("1 of 35 match")
        page.keyboard.press("Enter")
        expect(pk_pop).to_have_count(0)
        assert pk_picked(pk_before + 1)["row"] == 4
        expect(pk_shown("Difficulty")).to_have_text("Unfair")
        page.evaluate("window.__MOCK.exts[0].twoLines = false")

        step("extensions: two pickers and a button are on one line in the smallest window")
        page.set_viewport_size({"width": 1000, "height": 620})
        page.wait_for_timeout(300)
        expect(pk_shown("Replace")).to_have_text("Potion of Greater Healing XIV")
        expect(pk_shown("with")).to_have_text("Oil of Iron Fire XX")
        pk_line = pk_sec.locator(".ext-controls > *").evaluate_all("els => els.map(e => { const r = e.getBoundingClientRect(); return [Math.round(r.top + r.height / 2), Math.round(r.left), Math.round(r.right)]; })")
        pk_card = card.bounding_box()
        assert max(m[0] for m in pk_line) - min(m[0] for m in pk_line) <= 3, f"not on one line: {pk_line}"
        assert all(m[1] >= pk_card["x"] and m[2] <= pk_card["x"] + pk_card["width"] - 8 for m in pk_line), (pk_line, pk_card)
        assert not page.evaluate("document.documentElement.scrollWidth > window.innerWidth || document.querySelector('#ext-list').scrollWidth > document.querySelector('#ext-list').clientWidth"), "nothing scrolls sideways"
        # a name too long for the button is cut off there, and pointing at it shows all of it
        pk_cut = pk_btn("Replace").evaluate("b => { const t = b.querySelector('.pick-text'); return [t.scrollWidth > t.clientWidth, b.title, b.getBoundingClientRect().width]; }")
        assert pk_cut[0] and pk_cut[1] == "Potion of Greater Healing XIV" and pk_cut[2] <= 200, pk_cut
        # the words between the controls are whole: "Replace", "with"
        assert not card.locator(".ctl-pick .pick-label").evaluate_all("els => els.filter(e => e.scrollWidth > e.clientWidth).map(e => e.textContent)")
        page.screenshot(path=f"{SHOTS}/10g_pickers_small.png")
        # the list fits in the small window too, whichever picker it belongs to
        for pk_label in ("Replace", "with", "Difficulty"):
            pk_btn(pk_label).click()
            expect(pk_pop).to_have_count(1)
            assert pk_inside(pk_pop.bounding_box(), 1000, 620), (pk_label, pk_pop.bounding_box())
            if pk_label == "with":
                page.keyboard.type("iron")
                page.screenshot(path=f"{SHOTS}/10h_picker_small.png")
            page.keyboard.press("Escape")
            expect(pk_pop).to_have_count(0)
        page.set_viewport_size({"width": 1280, "height": 800})
        page.wait_for_timeout(200)
        # a list that is open when the window changes its size is closed, not left in the wrong place
        pk_btn("with").click()
        expect(pk_pop).to_have_count(1)
        page.set_viewport_size({"width": 1200, "height": 800})
        expect(pk_pop).to_have_count(0)
        page.set_viewport_size({"width": 1280, "height": 800})
        # reading the script again starts it from the top: nothing is chosen
        reload_extension(page, card)
        expect(pk_shown("Replace")).to_have_text("Choose…")
        expect(pk_shown("with")).to_have_text("Choose…")
        # back to the script without pickers, for the steps that follow
        page.evaluate("window.__MOCK.exts[0].pickers = false")
        reload_extension(page, card)
        expect(card.locator(".ctl-pick")).to_have_count(0)
        expect(card.locator(".ext-controls > *")).to_have_count(4)

        step("import a Cheat Engine table")
        click_file_menu(page, "#menu-file-import")
        expect(page.locator(".modal h3")).to_have_text("Cheat Engine table imported")
        expect(page.locator(".modal .report li")).to_have_count(5)
        page.screenshot(path=f"{SHOTS}/11_import.png")
        page.click(".modal button:has-text('Close')")
        page.click(".tab[data-tab=table]")
        # the group the import brought in starts folded, like a table that is opened; the groups
        # that were there stay as they were
        imported = page.locator("#entry-table tr.group[data-group=Imported]")
        expect(imported.locator(".caret")).to_have_attribute("aria-expanded", "false")
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(5)
        assert folded() == ["Imported"], folded()
        imported.locator(".gname").click()
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(7)

        step("table details + save shortcut")
        page.click("#btn-table-info")
        page.locator(".modal input").first.fill("My Crimson table")
        page.click(".modal button:has-text('Save')")
        expect(page.locator("#table-name")).to_have_text("My Crimson table")
        assert page.title() == "● CaelBit - My Crimson table", page.title()
        # (saving redraws the table. A number that is half typed at that moment is dropped, not written.)
        n = len(calls(page, "entries_set_value"))
        typing = page.locator("#entry-table tbody tr[data-id]").first.locator("td.val")
        was = typing.inner_text()
        assert was.isdigit() and was != "4321", was
        typing.click()
        typing.locator("input").fill("4321")
        page.keyboard.press("Control+s")
        expect(page.locator("#dirty-dot")).to_be_hidden()
        expect(page.locator(".toast.ok").last).to_contain_text("Saved to")
        expect(page.locator("#entry-table td.val input")).to_have_count(0)
        expect(typing).to_have_text(was)
        page.wait_for_timeout(250)
        assert len(calls(page, "entries_set_value")) == n, calls(page, "entries_set_value")[n:]
        # ...and its value can be changed again straight away
        typing.click()
        expect(typing.locator("input")).to_be_visible()
        typing.locator("input").press("Escape")

        step("log tab")
        page.click(".tab[data-tab=log]")
        expect(page.locator(".log-line").first).to_be_visible()
        n_lines = page.locator(".log-line").count()
        assert n_lines >= 5, n_lines
        # the errors so far: one from the number box, four from the picker (a list that was cut,
        # rows that couldn't be made, a choice that wasn't taken, a choice the script refused)
        expect(page.locator(".log-line.error")).to_have_count(5)
        # (the Log is longer than its place by now: scroll up first, because a menu closes when
        # what is behind it scrolls, and that is told a moment after it happened)
        page.locator(".log-line").first.scroll_into_view_if_needed()
        page.wait_for_timeout(200)
        page.locator(".log-line").first.click(button="right")
        menu_item("Copy all lines").click()
        wait_js(page, "navigator.clipboard.readText().then(t => t.includes('CaelBit started'))")
        page.screenshot(path=f"{SHOTS}/12_log.png")

        step("the number on the Log tab is yellow while only warnings are unseen, and red once there is an error")
        log_tab, log_n = page.locator(".tab[data-tab=log]"), page.locator("#tab-log-n")
        def new_line(level, text):
            # something happens in CaelBit: wait until the window has the line in its Log
            page.evaluate(f"window.__MOCK.log({json.dumps(level)}, {json.dumps(text)})")
            expect(page.locator("#log-list .log-line .x").last).to_have_text(text)
        # the colour the lines of one kind have in the Log: the number has to have the same
        line_colour = lambda level: page.eval_on_selector_all(f"#log-list .log-line.{level} .x", "els => getComputedStyle(els[els.length - 1]).color")
        def log_says(n, level, hint):
            expect(log_n).to_have_text(n)
            expect(log_n).to_have_css("color", line_colour(level))
            expect(log_tab).to_have_attribute("title", hint)
        def log_says_nothing():
            expect(log_n).to_have_text("")
            assert log_tab.get_attribute("title") is None, log_tab.get_attribute("title")
        log_says_nothing()  # (the Log is open: everything in it has been seen)
        page.click(".tab[data-tab=table]")
        new_line("info", "just so you know")
        log_says_nothing()
        new_line("warn", "first warning")
        log_says("1", "warn", "1 warning")
        new_line("warn", "second warning")
        assert line_colour("warn") != line_colour("error"), line_colour("warn")
        log_says("2", "warn", "2 warnings")
        page.screenshot(path=f"{SHOTS}/12a_log_warnings.png")
        new_line("error", "first error")
        log_says("3", "error", "2 warnings, 1 error")
        # a warning after the error doesn't turn it yellow again
        new_line("warn", "third warning")
        log_says("4", "error", "3 warnings, 1 error")
        page.screenshot(path=f"{SHOTS}/12b_log_error.png")
        # opening the Log clears it, and what comes in while it is open has been seen
        log_tab.click()
        log_says_nothing()
        new_line("error", "an error while the Log is open")
        log_says_nothing()
        # ...and the error from before doesn't colour the next warning
        page.click(".tab[data-tab=table]")
        new_line("warn", "a warning after that")
        log_says("1", "warn", "1 warning")
        log_tab.click()
        log_says_nothing()
        page.click(".tab[data-tab=table]")
        new_line("error", "one error")
        new_line("error", "another error")
        log_says("2", "error", "2 errors")
        log_tab.click()
        log_says_nothing()

        step("cancel a scan")
        page.click("#btn-reset")
        expect(page.locator("#res-count")).to_have_text("No scan yet")
        assert not page.is_disabled("#scan-vtype")
        page.select_option("#scan-vtype", "f32")
        page.select_option("#scan-type", "unknown")
        assert page.is_disabled("#scan-value")
        page.click("#btn-first")
        expect(page.locator("#btn-cancel")).to_be_visible()
        page.click("#btn-cancel")
        expect(page.locator(".toast").last).to_contain_text("cancelled", timeout=3000)
        expect(page.locator("#btn-first")).to_be_visible()

        step("text scans only offer exact")
        page.select_option("#scan-vtype", "string")
        opts = page.eval_on_selector_all("#scan-type option", "els => els.map(e => e.value)")
        assert opts == ["exact"], opts

        step("settings: a table's extensions can be left off when it is opened")
        def open_prefs(cat=None):
            click_file_menu(page, "#menu-file-prefs")
            expect(page.locator(".modal > h3")).to_have_text("Preferences")
            if cat:
                page.click(f".prefs-cat[data-cat='{cat}']")
        open_prefs("table")
        expect(page.locator("#set-ext-open")).to_have_value("ask")  # asking is what CaelBit starts with
        assert page.locator("#set-ext-open option").all_text_contents() == ["Ask whether to turn them on (normal)", "Turn them on", "Leave them off"], page.locator("#set-ext-open option").all_text_contents()
        expect(page.locator(".modal .settings-ext")).to_contain_text("When you open a table that comes with extensions")
        expect(page.locator(".modal .settings-ext")).to_contain_text("trust where your tables come from")
        page.select_option("#set-ext-open", "off")
        page.screenshot(path=f"{SHOTS}/12_settings_extensions.png")
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.calls.some(c => c.cmd === 'settings_set_extensions_on_open')")
        assert calls(page, "settings_set_extensions_on_open")[-1] == {"cmd": "settings_set_extensions_on_open", "choice": "off"}, calls(page, "settings_set_extensions_on_open")[-1]
        # the other settings were saved as they were
        ss = calls(page, "settings_set")[-1]
        assert ss["ask_attach_on_open"] is True and ss["ask_open_on_attach"] is True and ss["forget_tables"] is False, ss
        # opening the table now asks nothing and turns nothing on, as before 0.8.0
        n_en = len(calls(page, "ext_enable"))
        click_file_menu(page, "#menu-file-open")
        expect(page.locator(".toast").last).to_contain_text("Look at the Extensions tab")
        page.wait_for_timeout(400)
        expect(page.locator(".modal")).to_have_count(0)
        assert ext_on() == [False] and len(calls(page, "ext_answer")) == 1 and len(calls(page, "ext_enable")) == n_en
        expect(page.locator("#tab-ext-n")).to_have_text("0/1")

        step("settings: turn off the attach offer")
        open_prefs("table")
        expect(page.locator("#set-ext-open")).to_have_value("off")  # the choice made before is shown
        page.click(".prefs-cat[data-cat='behavior']")
        boxes = page.locator(".prefs-pane[data-pane='behavior'] input[type=checkbox]")
        expect(boxes).to_have_count(2)
        assert boxes.nth(0).is_checked() and boxes.nth(1).is_checked()
        page.click(".prefs-cat[data-cat='security']")
        expect(page.locator(".modal .settings-row")).to_contain_text("1 game")
        page.click(".prefs-cat[data-cat='behavior']")
        page.screenshot(path=f"{SHOTS}/12a_settings.png")
        boxes.nth(0).uncheck()
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.calls.some(c => c.cmd === 'settings_set')")
        ss = calls(page, "settings_set")[-1]
        assert ss["ask_attach_on_open"] is False and ss["ask_open_on_attach"] is True and ss["forget_tables"] is False, ss
        page.click("#btn-detach")
        expect(page.locator("#proc-label")).to_have_text("Choose a program…")
        click_file_menu(page, "#menu-file-open")
        expect(page.locator("#table-name")).to_have_text("Crimson Desert")
        page.wait_for_timeout(400)
        expect(page.locator(".modal")).to_have_count(0)
        expect(page.locator("#proc-label")).to_have_text("Choose a program…")

        step("opening a table offers to attach to its game")
        open_prefs("behavior")
        page.locator(".prefs-pane[data-pane='behavior'] input[type=checkbox]").nth(0).check()
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.settings.ask_attach_on_open === true")
        click_file_menu(page, "#menu-file-open")
        expect(page.locator(".modal h3")).to_have_text("Attach to the game?")
        expect(page.locator(".modal-body")).to_contain_text("CrimsonDesert.exe, which is running")
        page.screenshot(path=f"{SHOTS}/12b_attach_offer.png")
        page.click(".modal button:has-text('Attach')")
        expect(page.locator("#proc-label")).to_contain_text("CrimsonDesert.exe")
        page.wait_for_timeout(400)
        expect(page.locator(".modal")).to_have_count(0)  # it's already the game's last table: no second question

        step("attaching offers the table last used with the game")
        click_file_menu(page, "#menu-file-new")
        expect(page.locator("#table-name")).to_have_text("Untitled table")
        page.click("#btn-detach")
        page.click("#btn-proc")
        page.fill(".modal input[type=text]", "crim")
        expect(page.locator(".proc-item")).to_have_count(1)
        page.keyboard.press("Enter")
        expect(page.locator(".modal h3")).to_have_text("Open the table for this game?")
        expect(page.locator(".modal-body")).to_contain_text("Crimson Desert")
        page.screenshot(path=f"{SHOTS}/12c_table_offer.png")
        page.click(".modal button:has-text('Open table')")
        expect(page.locator("#table-name")).to_have_text("Crimson Desert")
        # (a table opened this way starts with its groups folded too: only the entry in no group shows)
        expect(page.locator("#entry-table tr.group")).to_have_count(2)
        expect(page.locator("#entry-table tbody tr[data-id]")).to_have_count(1)
        assert folded() == ["Money", "Player"], folded()
        assert calls(page, "table_open_latest"), "table_open_latest not called"
        assert ext_on() == [False], "the setting still says to leave extensions off"

        step("the table offered for a game asks about its extension too; Turn on turns it on")
        # (The extension was turned on by hand further up, which CaelBit remembers for the table.
        # This step is about a table nothing was chosen for yet, so that is forgotten here.)
        page.evaluate("window.__MOCK.settings.table_extensions = []")
        open_prefs("table")
        page.select_option("#set-ext-open", "ask")
        page.click(".modal button:has-text('Save')")
        wait_js(page, "window.__MOCK.settings.extensions_on_open === 'ask'")
        page.click(".tab[data-tab=table]")
        click_file_menu(page, "#menu-file-new")
        expect(page.locator("#table-name")).to_have_text("Untitled table")
        page.click("#btn-detach")
        page.click("#btn-proc")
        page.fill(".modal input[type=text]", "crim")
        expect(page.locator(".proc-item")).to_have_count(1)
        page.keyboard.press("Enter")
        expect(page.locator(".modal h3")).to_have_text("Open the table for this game?")
        page.click(".modal button:has-text('Open table')")
        expect(page.locator(".modal h3")).to_have_text("Turn on this table's extension?")
        assert ext_on() == [False]
        tab_was = active_tab()
        assert tab_was == "table", tab_was
        page.click(".modal button:has-text('Turn on')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.calls.filter(c => c.cmd === 'ext_answer').length === 2")
        assert calls(page, "ext_answer")[-1] == {"cmd": "ext_answer", "on": [0], "always": False}, calls(page, "ext_answer")
        expect(page.locator(".toast.ok").last).to_contain_text('Turned on "crimson_helpers"')
        assert ext_on() == [True]
        expect(page.locator("#tab-ext-n")).to_have_text("1/1")
        assert active_tab() == "table", "the Table tab stays in front"
        assert ext_setting() == "ask", "yes this once is not always"
        page.wait_for_timeout(400)
        expect(page.locator(".modal")).to_have_count(0)
        # the Log says which extensions were turned on
        log_texts = lambda: page.eval_on_selector_all("#log-list .log-line", "els => els.map(e => [e.className.replace('log-line', '').trim(), e.querySelector('.s').textContent, e.querySelector('.x').textContent])")
        wait_js(page, "[...document.querySelectorAll('#log-list .log-line .x')].some(e => e.textContent.includes('came with the table'))")
        assert ["info", "CaelBit", "Turned on the extension that came with the table: crimson_helpers"] in log_texts(), log_texts()[-4:]
        # saying yes covered it: turning it off and on again in the Extensions tab doesn't ask a second time
        page.click(".tab[data-tab=ext]")
        expect(page.locator(".ext-card .pill.on")).to_be_visible()
        expect(page.locator(".ext-controls > *")).to_have_count(4)  # its controls are there
        page.locator(".ext-card button:has-text('Turn off')").click()
        expect(page.locator(".ext-card .pill")).to_have_text("Off")
        page.locator(".ext-card button:has-text('Turn on')").click()
        expect(page.locator(".ext-card .pill.on")).to_be_visible()
        expect(page.locator(".modal")).to_have_count(0)
        page.click(".tab[data-tab=table]")

        step("ticking 'always' changes the setting: the next table's extension is on without a question")
        page.evaluate("window.__MOCK.settings.table_extensions = []")  # (again a table nothing was chosen for yet)
        click_file_menu(page, "#menu-file-open")
        expect(page.locator(".modal h3")).to_have_text("Turn on this table's extension?")
        page.locator("#ext-always").check()
        page.screenshot(path=f"{SHOTS}/12c2_ext_question_always.png")
        page.click(".modal button:has-text('Turn on')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.calls.filter(c => c.cmd === 'ext_answer').length === 3")
        assert calls(page, "ext_answer")[-1] == {"cmd": "ext_answer", "on": [0], "always": True}, calls(page, "ext_answer")[-1]
        wait_js(page, "window.__MOCK.settings.extensions_on_open === 'on'")
        assert ext_on() == [True]
        expect(page.locator("#toasts")).to_contain_text("From now on, extensions are turned on when you open a table")
        page.wait_for_timeout(400)
        # the next open: no question, the extension is on, and the window stays where it was
        click_file_menu(page, "#menu-file-open")
        expect(page.locator(".toast.ok").last).to_contain_text('Turned on "crimson_helpers"')
        page.wait_for_timeout(400)
        expect(page.locator(".modal")).to_have_count(0)
        assert len(calls(page, "ext_answer")) == 3, "the back end turned it on as part of opening the table"
        assert ext_on() == [True]
        expect(page.locator("#tab-ext-n")).to_have_text("1/1")
        assert active_tab() == "table"
        # Settings shows the choice the tick box made
        open_prefs("table")
        expect(page.locator("#set-ext-open")).to_have_value("on")
        page.click(".modal button:has-text('Cancel')")
        expect(page.locator(".modal")).to_have_count(0)

        step("an extension that can't be turned on is reported; the others are still turned on")
        page.evaluate("window.__MOCK.extBroken = true")
        click_file_menu(page, "#menu-file-open")
        expect(page.locator(".toast.error").last).to_contain_text('Couldn\'t turn on "my_script"')
        expect(page.locator(".toast.error").last).to_contain_text("Syntax error")
        expect(page.locator("#toasts")).to_contain_text('Turned on "crimson_helpers"')
        assert ext_on() == [True, False]
        expect(page.locator("#tab-ext-n")).to_have_text("1/2")
        assert active_tab() == "table"
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "[...document.querySelectorAll('#log-list .log-line.error .x')].some(e => e.textContent.includes('my_script'))")
        page.screenshot(path=f"{SHOTS}/12c3_ext_failed.png")
        page.click(".tab[data-tab=ext]")
        expect(page.locator(".ext-card").nth(1).locator(".ext-err")).to_contain_text("Syntax error")
        expect(page.locator(".ext-card").nth(0).locator(".pill.on")).to_be_visible()
        page.click(".tab[data-tab=table]")
        page.evaluate("window.__MOCK.extBroken = false")
        click_file_menu(page, "#menu-file-open")
        expect(page.locator("#tab-ext-n")).to_have_text("1/1")
        unfold_all()  # for the steps that follow, which work with the table's entries

        step("settings: forget remembered tables")
        open_prefs("security")
        page.click(".modal button:has-text('Forget them')")
        expect(page.locator(".modal .settings-row")).to_contain_text("forgotten when you click Save")
        page.click(".modal button:has-text('Save')")
        wait_js(page, "window.__MOCK.calls.filter(c => c.cmd === 'settings_set').some(c => c.forget_tables)")

        step("one-way freeze is only offered for numbers")
        page.click(".tab[data-tab=table]")
        text_row = page.locator("#entry-table tbody tr[data-id]", has=page.locator("td.name", has_text="Name"))
        text_row.locator("td.name").click()
        text_row.locator("td.name").click(button="right")
        expect(menu_item("When frozen")).to_have_class(re.compile("disabled"))
        expect(menu_item("When frozen")).to_have_attribute("title", re.compile("numbers"))
        page.keyboard.press("Escape")

        step("settings: how often frozen values are put back and the table is read")
        reads = lambda: page.evaluate("window.__MOCK.valueReads")
        open_prefs("performance")
        expect(page.locator("#set-freeze-speed")).to_have_value("100")  # 10 times a second, as always
        expect(page.locator("#set-refresh-speed")).to_have_value("300")
        expect(page.locator("#set-freeze-speed option:checked")).to_contain_text("normal")
        expect(page.locator("#set-refresh-speed option:checked")).to_contain_text("normal")
        expect(page.locator("#set-freeze-speed option")).to_have_count(4)
        page.screenshot(path=f"{SHOTS}/12e_settings_speed.png")
        page.select_option("#set-freeze-speed", "10")
        page.select_option("#set-refresh-speed", "1000")
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.calls.some(c => c.cmd === 'settings_set_speeds')")
        sp = calls(page, "settings_set_speeds")[-1]
        assert sp["freeze_ms"] == 10 and sp["refresh_ms"] == 1000, sp
        assert calls(page, "settings_set")[-1]["forget_tables"] is False  # the other settings are saved as they were
        # once a second now...
        page.wait_for_timeout(300)
        n0 = reads()
        page.wait_for_timeout(1500)
        slow = reads() - n0
        assert 1 <= slow <= 3, slow
        # ...and ten times a second after choosing that; the choice made before is still shown
        open_prefs("performance")
        expect(page.locator("#set-freeze-speed")).to_have_value("10")
        expect(page.locator("#set-freeze-speed option:checked")).to_contain_text("fastest")
        expect(page.locator("#set-refresh-speed")).to_have_value("1000")
        page.select_option("#set-refresh-speed", "100")
        page.click(".modal button:has-text('Save')")
        wait_js(page, "window.__MOCK.settings.refresh_ms === 100")
        page.wait_for_timeout(300)
        n0 = reads()
        page.wait_for_timeout(1000)
        fast = reads() - n0
        assert fast >= 6, fast
        # back to normal
        open_prefs("performance")
        page.select_option("#set-freeze-speed", "100")
        page.select_option("#set-refresh-speed", "300")
        page.click(".modal button:has-text('Save')")
        wait_js(page, "window.__MOCK.settings.refresh_ms === 300 && window.__MOCK.settings.freeze_ms === 100")

        step("settings: letting Claude use CaelBit is off until switched on")
        open_prefs("security")
        expect(page.locator("#claude-pill")).to_have_text("Off")
        expect(page.locator("#claude-toggle")).to_have_text("Turn on")
        expect(page.locator("#claude-setup")).to_have_count(0)
        expect(page.locator(".modal input[type=checkbox]")).to_have_count(2)
        assert not calls(page, "claude_set")
        page.screenshot(path=f"{SHOTS}/12e_claude_off.png")

        step("settings: turning it on shows how to connect Claude")
        page.click("#claude-toggle")
        expect(page.locator("#claude-pill")).to_have_text("On")
        expect(page.locator("#claude-toggle")).to_have_text("Turn off")
        cs = calls(page, "claude_set")[-1]
        assert cs["enabled"] is True and cs["port"] is None, cs
        expect(page.locator("#claude-setup")).to_contain_text("CaelBit-for-Claude.mcpb")
        token = page.evaluate("window.__MOCK.claude.token")
        assert len(token) >= 32, token
        assert token not in page.locator(".modal").inner_text(), "the key isn't shown in full"
        page.click("#claude-copy-command")
        expect(page.locator(".toast").last).to_contain_text("Copied the setup command")
        cmd = clipboard()
        assert cmd.startswith("claude mcp add ") and token in cmd and "http://127.0.0.1:47821/mcp" in cmd, cmd
        page.screenshot(path=f"{SHOTS}/12f_claude_on.png")

        step("settings: the key is hidden, can be copied and replaced")
        page.click("#claude-more summary")
        expect(page.locator("#claude-address")).to_have_text("http://127.0.0.1:47821/mcp")
        shown = page.locator("#claude-key").inner_text()
        assert token not in shown and shown.endswith(token[-4:]), shown
        page.click("#claude-copy-key")
        expect(page.locator(".toast").last).to_contain_text("Copied Key")
        assert clipboard() == token
        page.click("#claude-new-key")
        wait_js(page, "window.__MOCK.calls.some(c => c.cmd === 'claude_new_key')")
        new_token = page.evaluate("window.__MOCK.claude.token")
        assert new_token != token
        expect(page.locator("#claude-key")).to_contain_text(new_token[-4:])
        expect(page.locator("#claude-more")).to_have_attribute("open", "")  # it stays unfolded
        page.screenshot(path=f"{SHOTS}/12g_claude_details.png")

        step("settings: a port another program uses is explained, another one works")
        page.fill("#claude-port", "47822")  # the fake back end pretends this one is taken
        page.click("#claude-port-apply")
        expect(page.locator("#claude-pill")).to_have_text("Problem")
        expect(page.locator("#claude-error")).to_contain_text("port 47822")
        expect(page.locator("#claude-setup")).to_have_count(0)
        expect(page.locator("#claude-port")).to_be_visible()
        page.screenshot(path=f"{SHOTS}/12h_claude_port_problem.png")
        page.fill("#claude-port", "47900")
        page.click("#claude-port-apply")
        expect(page.locator("#claude-pill")).to_have_text("On")
        expect(page.locator("#claude-error")).to_have_count(0)
        expect(page.locator("#claude-address")).to_have_text("http://127.0.0.1:47900/mcp")
        n = len(calls(page, "claude_set"))
        page.fill("#claude-port", "70000")  # not a port: it isn't sent to the back end
        page.click("#claude-port-apply")
        expect(page.locator(".toast").last).to_contain_text("between 1024 and 65535")
        assert len(calls(page, "claude_set")) == n

        step("settings: the Claude switch works at once, without Save")
        page.click("#claude-toggle")
        expect(page.locator("#claude-pill")).to_have_text("Off")
        expect(page.locator("#claude-setup")).to_have_count(0)
        assert page.evaluate("window.__MOCK.claude.enabled") is False
        page.click("#claude-toggle")
        expect(page.locator("#claude-pill")).to_have_text("On")
        page.click(".modal button:has-text('Cancel')")
        expect(page.locator(".modal")).to_have_count(0)
        assert page.evaluate("window.__MOCK.claude.enabled") is True, "Cancel doesn't switch it off again"
        open_prefs("security")
        expect(page.locator("#claude-pill")).to_have_text("On")
        expect(page.locator("#claude-setup")).to_be_visible()
        page.click(".modal button:has-text('Cancel')")

        step("what Claude does shows up in the window by itself")
        page.click(".tab[data-tab=table]")
        rows = page.locator("#entry-table tbody tr[data-id]")
        before = rows.count()
        page.evaluate("window.__MOCK.claudeDoes()")  # Claude adds an entry from outside the window
        expect(rows).to_have_count(before + 1)
        expect(page.locator("#entry-table")).to_contain_text("Found by Claude")
        page.click(".tab[data-tab=log]")
        expect(page.locator("#log-list .log-line").last).to_contain_text("Claude")
        expect(page.locator("#log-list .log-line").last).to_contain_text("Found by Claude")
        page.click(".tab[data-tab=table]")
        page.locator("#entry-table tbody tr[data-id]").last.locator("td.name").click()
        page.click("#btn-entry-del")
        page.click(".modal button:has-text('Delete')")
        expect(rows).to_have_count(before)

        # ---- a table with groups inside groups, folded groups and notes (the fake back end's "Party" file)
        rows = page.locator("#entry-table tbody tr[data-id]")
        groups = lambda: page.eval_on_selector_all("#entry-table tr.group", "els => els.map(e => e.dataset.group)")
        shown = lambda: page.eval_on_selector_all("#entry-table tbody tr[data-id] td.name", "els => els.map(e => e.textContent)")
        heading = lambda path: page.locator(f"#entry-table tr.group[data-group={json.dumps(path)}]")
        fold = lambda path: heading(path).locator(".gname").click()
        row = lambda name: page.locator("#entry-table tbody tr[data-id]", has=page.locator("td.name", has_text=name)).first
        entry_groups = lambda: page.evaluate("window.__MOCK.table.entries.map(e => e.entry.group || null)")
        ids_in = lambda path: page.evaluate("p => window.__MOCK.table.entries.filter(e => { const g = String(e.entry.group || '').split('/').map(s => s.trim()).filter(Boolean).join(' / '); return g === p || g.startsWith(p + ' / '); }).map(e => e.id)", path)
        n_calls = lambda cmd: len(calls(page, cmd))
        def more_calls(cmd, n):
            wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === {json.dumps(cmd)}).length > {n}")
            return calls(page, cmd)[-1]
        bg_menu = lambda: page.locator("#tab-table .tbl-wrap").click(button="right", position={"x": 600, "y": 580})
        # every group the table has, the groups other groups are in included, by its whole path
        groups_all = lambda: page.evaluate("(() => { const all = new Set(); for (const e of window.__MOCK.table.entries) { const p = String(e.entry.group || '').split('/').map(s => s.trim()).filter(Boolean); for (let d = 1; d <= p.length; d++) all.add(p.slice(0, d).join(' / ')); } return [...all]; })()")
        ALL5 = ["Character 1", "Character 1 / Abilities", "Character 1 / Skills", "Character 2", "Character 2 / Abilities"]

        step("groups inside groups: a heading for each level, indented, counting its own entries; inner groups come first")
        page.click(".tab[data-tab=table]")
        page.evaluate("window.__MOCK.openFile = 'party'")
        click_file_menu(page, "#menu-file-open")
        expect(page.locator(".modal h3")).to_have_text("Unsaved changes")
        page.click(".modal button:has-text('Continue without saving')")
        expect(page.locator("#table-name")).to_have_text("Party")
        # it opens with every group folded, at every level: the two outermost headings, and Gold
        expect(rows).to_have_count(1)
        assert groups() == ["Character 1", "Character 2"], groups()
        folded_now(ALL5)
        page.screenshot(path=f"{SHOTS}/14_nested_opens_folded.png")
        # unfolding a group shows what is inside it with the groups in there still folded
        fold("Character 2")
        expect(rows).to_have_count(2)
        expect(heading("Character 2 / Abilities").locator(".caret")).to_have_attribute("aria-expanded", "false")
        fold("Character 2 / Abilities")
        expect(rows).to_have_count(3)
        fold("Character 2")
        fold("Character 1")
        expect(rows).to_have_count(3)
        fold("Character 1 / Skills")
        # (now Abilities, inside Character 1, and Character 2 are folded, for the steps that follow)
        folded_now(["Character 1 / Abilities", "Character 2"])
        expect(rows).to_have_count(5)
        # inside a group, the groups it holds come before its own entries, whatever the file's order
        assert shown() == ["Gold", "Athletics", "Stealth", "Name", "Damage taken"], shown()
        assert groups() == ["Character 1", "Character 1 / Abilities", "Character 1 / Skills", "Character 2"], groups()
        heads = page.eval_on_selector_all("#entry-table tr.group", "els => els.map(e => [e.querySelector('.caret').getAttribute('aria-expanded'), e.querySelector('.gname-text').textContent, e.querySelector('.gcount').textContent.trim(), e.dataset.depth])")
        # the number on a heading is the group's own entries: Character 1 has two, and four more in its two inner groups
        assert heads == [["true", "Character 1", "(2)", "0"], ["false", "Abilities", "(2)", "1"], ["true", "Skills", "(2)", "1"], ["false", "Character 2", "(1)", "0"]], heads
        # each level sits further in than the one it is inside, and entries further in than their heading
        caret_x = lambda path: heading(path).locator(".caret").bounding_box()["x"]
        name_x = lambda name: row(name).locator("td.name").evaluate("e => e.getBoundingClientRect().left + parseFloat(getComputedStyle(e).paddingLeft)")
        assert caret_x("Character 1") == caret_x("Character 2"), (caret_x("Character 1"), caret_x("Character 2"))
        assert caret_x("Character 1 / Abilities") >= caret_x("Character 1") + 12 and caret_x("Character 1 / Skills") == caret_x("Character 1 / Abilities")
        assert name_x("Gold") < name_x("Damage taken") < name_x("Athletics"), (name_x("Gold"), name_x("Damage taken"), name_x("Athletics"))
        # (the 24x24 disclosure button uses margin-left: -6px to visually center its 14px SVG chevron)
        assert name_x("Gold") - 6 <= caret_x("Character 1") < name_x("Damage taken") and caret_x("Character 1 / Skills") < name_x("Athletics")
        # opening and unfolding are not changes to save
        page.wait_for_timeout(400)
        expect(page.locator("#dirty-dot")).to_be_hidden()
        page.screenshot(path=f"{SHOTS}/14_nested.png")

        step("notes: a column in the table, and the whole text in a box when you point at it")
        expect(page.locator("#entry-table thead th.c-notes")).to_have_text("Notes")
        expect(row("Gold").locator("td.notes")).to_have_text("Shared by the whole party.")
        long_note = page.evaluate("window.__MOCK.table.entries.find(e => e.entry.name === 'Damage taken').entry.notes")
        assert "\n" in long_note and len(long_note) > 150, long_note
        cell = row("Damage taken").locator("td.notes")
        # in the table: one line, cut off with "…" where the column ends
        look = cell.evaluate("e => ({ cut: e.scrollWidth > e.clientWidth, how: getComputedStyle(e).textOverflow, wrap: getComputedStyle(e).whiteSpace, high: e.getBoundingClientRect().height })")
        assert look["cut"] and look["how"] == "ellipsis" and look["wrap"] == "nowrap", look
        assert abs(look["high"] - row("Gold").locator("td.notes").bounding_box()["height"]) < 1, "a long note doesn't make its row taller"
        # the browser's own tooltip is gone from the name (and isn't on the notes), so two boxes don't fight
        assert not row("Damage taken").locator("td.name").get_attribute("title")
        assert not cell.get_attribute("title")
        tip = page.locator(".note-tip")
        expect(tip).to_have_count(0)
        # (to time the pause: note when the pointer arrives and when the box appears, inside the page)
        page.evaluate("""() => {
            const t = window.__tip = { over: null, shown: null };
            document.querySelector('#entry-table tbody').addEventListener('mouseover', e => { if (e.target.closest('td.notes') && t.over == null) t.over = performance.now(); }, true);
            new MutationObserver(() => { if (document.querySelector('.note-tip') && t.shown == null) t.shown = performance.now(); }).observe(document.body, { childList: true });
        }""")
        cell.hover()
        expect(tip).to_be_visible()
        assert tip.evaluate("e => e.textContent") == long_note, "the whole text, line breaks included"
        assert tip.evaluate("e => getComputedStyle(e).whiteSpace") == "pre-wrap"
        t = page.evaluate("window.__tip")
        assert 200 <= t["shown"] - t["over"] <= 2500, f"the box appears after a short pause: {t}"
        inside = lambda b, w=1280, h=800: b["x"] >= 0 and b["y"] >= 0 and b["x"] + b["width"] <= w and b["y"] + b["height"] <= h
        b = tip.bounding_box()
        assert inside(b), b
        assert 250 <= b["width"] <= 520, f"wraps at a readable width: {b}"
        page.screenshot(path=f"{SHOTS}/14a_note_tip.png")
        # it stays while the pointer is on the cell...
        page.wait_for_timeout(600)
        expect(tip).to_be_visible()
        # ...and goes when the pointer leaves it, or when the table is scrolled
        row("Damage taken").locator("td.name").hover()
        expect(tip).to_have_count(0)
        cell.hover()
        expect(tip).to_be_visible()
        page.evaluate("document.querySelector('#tab-table .tbl-wrap').dispatchEvent(new Event('scroll'))")
        expect(tip).to_have_count(0)
        page.mouse.move(5, 5)
        # an entry without notes: an empty cell, and no box
        expect(row("Stealth").locator("td.notes")).to_have_text("")
        row("Stealth").locator("td.notes").hover()
        page.wait_for_timeout(700)
        expect(tip).to_have_count(0)
        # a short note gets the box as well
        row("Gold").locator("td.notes").hover()
        expect(tip).to_have_text("Shared by the whole party.")
        # a note a few hundred words long is shown whole, inside the window
        row("Athletics").locator("td.notes").hover()
        expect(tip).to_contain_text("word318")
        whole = tip.evaluate("e => ({ words: e.textContent.trim().split(/\\s+/).length, cut: e.scrollHeight > e.clientHeight + 1 || e.scrollWidth > e.clientWidth + 1 })")
        assert whole["words"] >= 300 and not whole["cut"], whole
        assert inside(tip.bounding_box()), tip.bounding_box()
        page.screenshot(path=f"{SHOTS}/14a2_note_tip_long.png")
        page.mouse.move(5, 5)
        expect(tip).to_have_count(0)

        step("folding a group hides everything inside it; folding alone is not an unsaved change")
        fold("Character 1")
        expect(rows).to_have_count(1)
        assert groups() == ["Character 1", "Character 2"], groups()
        expect(heading("Character 1").locator(".caret")).to_have_attribute("aria-expanded", "false")
        folded_now(["Character 1", "Character 1 / Abilities", "Character 2"])
        # unfolding it brings back what is inside the way it was: Abilities is still folded
        fold("Character 1")
        expect(rows).to_have_count(5)
        assert groups() == ["Character 1", "Character 1 / Abilities", "Character 1 / Skills", "Character 2"], groups()
        expect(heading("Character 1 / Abilities").locator(".caret")).to_have_attribute("aria-expanded", "false")
        fold("Character 2")
        expect(rows).to_have_count(7)
        assert groups() == ALL5, groups()
        assert shown() == ["Gold", "Athletics", "Stealth", "Name", "Damage taken", "Strength", "Name"], shown()
        folded_now(["Character 1 / Abilities"])
        page.wait_for_timeout(400)  # long enough for the window to have asked the back end how things stand
        assert page.evaluate("window.__MOCK.table.dirty") is False
        expect(page.locator("#dirty-dot")).to_be_hidden()

        step("Save keeps nothing about folding; opened again, the table starts with every group folded")
        fold("Character 1 / Skills")
        click_file_menu(page, "#menu-file-save")
        expect(page.locator(".toast.ok").last).to_contain_text("Saved to")
        # (saving leaves the groups on screen as they are)
        folded_now(["Character 1 / Abilities", "Character 1 / Skills"])
        expect(rows).to_have_count(5)
        # unfold everything, then open the table again: it starts folded, whatever it looked like
        # when it was saved, and CaelBit doesn't ask about unsaved changes, because folding isn't one
        bg_menu()
        menu_item("Expand all groups").click()
        expect(rows).to_have_count(9)
        folded_now([])
        click_file_menu(page, "#menu-file-open")
        expect(page.locator(".toast.ok").last).to_contain_text('Opened "Party"')
        expect(page.locator(".modal")).to_have_count(0)
        expect(rows).to_have_count(1)
        folded_now(ALL5)
        # (for the steps that follow: Character 1 open with its two groups folded, Character 2 all open)
        fold("Character 1")
        fold("Character 2")
        fold("Character 2 / Abilities")
        expect(rows).to_have_count(5)
        assert groups() == ALL5, groups()
        assert shown() == ["Gold", "Name", "Damage taken", "Strength", "Name"], shown()

        step("Collapse all groups and Expand all groups cover every level")
        bg_menu()
        menu_item("Collapse all groups").click()
        expect(rows).to_have_count(1)
        assert groups() == ["Character 1", "Character 2"], groups()
        folded_now(ALL5)
        fold("Character 1")  # the groups inside it were folded as well
        expect(rows).to_have_count(3)
        assert shown() == ["Gold", "Name", "Damage taken"], shown()
        heading("Character 1 / Skills").click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Group: Character 1 / Skills")
        menu_item("Expand all groups").click()
        expect(rows).to_have_count(9)
        folded_now([])

        step("the arrow in the Name heading folds every group at once, and unfolds them when none is open")
        expect(fa).to_be_visible()
        # every group is open: the arrow points down like theirs, and its hint says what a click does
        assert fa_says() == FOLD_ALL, fa_says()
        expect(fa).to_have_attribute("aria-label", "Collapse all groups")
        # it is in the Name heading, right above the arrows of the outermost groups, and the
        # heading still reads Name
        fa_box, fa_head = fa.bounding_box(), page.locator("#entry-table thead th.c-name").bounding_box()
        assert fa_box["width"] >= 24 and fa_box["height"] >= 24, fa_box
        c_box = heading("Character 1").locator(".caret").bounding_box()
        assert c_box["width"] >= 24 and c_box["height"] >= 24, c_box
        assert abs((fa_box["x"] + fa_box["width"] / 2) - (c_box["x"] + c_box["width"] / 2)) <= 2, (fa_box, c_box)
        assert fa_head["x"] <= fa_box["x"] and fa_box["x"] + fa_box["width"] <= fa_head["x"] + fa_head["width"], (fa_box, fa_head)
        assert fa_head["y"] <= fa_box["y"] and fa_box["y"] + fa_box["height"] <= fa_head["y"] + fa_head["height"], (fa_box, fa_head)
        assert col_heads() == ALL_COLS, col_heads()
        page.screenshot(path=f"{SHOTS}/14a3_fold_all_open.png")
        # one click folds every group, the groups inside groups too
        fa.click()
        expect(rows).to_have_count(1)
        assert groups() == ["Character 1", "Character 2"], groups()
        folded_now(ALL5)
        assert fa_says() == UNFOLD_ALL, fa_says()
        expect(fa).to_have_attribute("aria-label", "Expand all groups")
        fold("Character 1")  # (what is inside it was folded as well)
        expect(rows).to_have_count(3)
        assert fa_says() == FOLD_ALL, fa_says()  # a group is open again, so a click folds
        fa.click()
        expect(rows).to_have_count(1)
        folded_now(ALL5)
        page.screenshot(path=f"{SHOTS}/14a4_fold_all_folded.png")
        # like folding one group, it is not an unsaved change
        page.wait_for_timeout(400)
        assert page.evaluate("window.__MOCK.table.dirty") is False
        expect(page.locator("#dirty-dot")).to_be_hidden()
        # the next click unfolds every group at every level
        fa.click()
        expect(rows).to_have_count(9)
        assert groups() == ALL5, groups()
        folded_now([])
        assert fa_says() == FOLD_ALL, fa_says()
        # Groups folded by hand: the arrow goes by what can be seen. With one group folded, or
        # a group inside a group, something is still open...
        fold("Character 1 / Abilities")
        expect(rows).to_have_count(7)
        assert fa_says() == FOLD_ALL, fa_says()
        fold("Character 2")
        expect(rows).to_have_count(5)
        assert fa_says() == FOLD_ALL, fa_says()
        # ...and once every outermost group is folded nothing is, though Skills was never folded itself
        fold("Character 1")
        expect(rows).to_have_count(1)
        folded_now(["Character 1", "Character 1 / Abilities", "Character 2"])
        assert fa_says() == UNFOLD_ALL, fa_says()
        fa.click()
        expect(rows).to_have_count(9)
        folded_now([])
        # the same two actions are in the right-click menus, and the arrow follows them
        heading("Character 2").click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Group: Character 2")
        menu_item("Collapse all groups").click()
        expect(rows).to_have_count(1)
        folded_now(ALL5)
        assert fa_says() == UNFOLD_ALL, fa_says()
        bg_menu()
        menu_item("Expand all groups").click()
        expect(rows).to_have_count(9)
        folded_now([])
        assert fa_says() == FOLD_ALL, fa_says()
        # from the keyboard: Enter or Space while it has the keyboard
        fa.focus()
        page.keyboard.press("Enter")
        expect(rows).to_have_count(1)
        folded_now(ALL5)
        page.keyboard.press("Space")
        expect(rows).to_have_count(9)
        folded_now([])
        # a right-click on it is a right-click on the headings, which shows the list of columns
        fa.click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Columns")
        page.keyboard.press("Escape")
        expect(rows).to_have_count(9)

        step("a group's tick box freezes everything inside it, sub-groups included")
        box = lambda path: heading(path).locator("input.grp-frz")
        states = lambda: page.eval_on_selector_all("#entry-table tr.group input.grp-frz", "els => els.map(e => e.indeterminate ? 'some' : e.checked ? 'all' : 'none')")
        c1 = sorted(ids_in("Character 1"))
        assert len(c1) == 6, c1
        assert states() == ["none"] * 5, states()
        fold("Character 1 / Abilities")  # what is folded away is frozen too
        expect(rows).to_have_count(7)
        folded_now(["Character 1 / Abilities"])
        n_fz, was_folded = n_calls("entries_freeze"), folded()
        box("Character 1").check()
        fz = more_calls("entries_freeze", n_fz)
        assert sorted(fz["ids"]) == c1 and fz["on"] is True, fz
        for p in ("Character 1", "Character 1 / Abilities", "Character 1 / Skills"):
            expect(box(p)).to_be_checked()
        expect(box("Character 2")).not_to_be_checked()
        assert states() == ["all", "all", "all", "none", "none"], states()
        expect(page.locator("#entry-table tbody tr.frozen[data-id]")).to_have_count(4)  # Name, Damage taken, Athletics, Stealth
        assert page.evaluate("window.__MOCK.table.entries.filter(e => e.frozen).length") == 6
        # ticking the box didn't fold or unfold the group
        expect(rows).to_have_count(7)
        expect(heading("Character 1").locator(".caret")).to_have_attribute("aria-expanded", "true")
        assert folded() == was_folded, folded()
        # one entry unfrozen by itself: every group it is in shows the in-between state
        row("Athletics").locator("td.c-frz input").uncheck()
        wait_js(page, "document.querySelector('#entry-table tr.group[data-group=\"Character 1\"] input.grp-frz').indeterminate")
        assert states() == ["some", "all", "some", "none", "none"], states()
        page.screenshot(path=f"{SHOTS}/14b_group_tick.png")
        # frozen from outside the window (a hotkey, or Claude): the boxes follow by themselves
        page.evaluate("window.__MOCK.table.entries.filter(e => e.entry.group === 'Character 2').forEach(e => { e.frozen = true; })")
        wait_js(page, "document.querySelector('#entry-table tr.group[data-group=\"Character 2\"] input.grp-frz').indeterminate")
        assert states() == ["some", "all", "some", "some", "none"], states()
        # a click on an in-between box freezes the rest
        n_fz = n_calls("entries_freeze")
        box("Character 1").click()
        assert more_calls("entries_freeze", n_fz)["on"] is True
        expect(box("Character 1")).to_be_checked()
        wait_js(page, "!document.querySelector('#entry-table tr.group[data-group=\"Character 1\"] input.grp-frz').indeterminate")
        assert states() == ["all", "all", "all", "some", "none"], states()
        # unticking unfreezes everything inside
        n_fz = n_calls("entries_freeze")
        box("Character 1").uncheck()
        fz = more_calls("entries_freeze", n_fz)
        assert sorted(fz["ids"]) == c1 and fz["on"] is False, fz
        expect(box("Character 1 / Skills")).not_to_be_checked()
        assert states() == ["none", "none", "none", "some", "none"], states()
        expect(page.locator("#entry-table tbody tr.frozen[data-id]")).to_have_count(1)
        box("Character 2").click()
        expect(box("Character 2 / Abilities")).to_be_checked()
        box("Character 2").uncheck()
        expect(box("Character 2 / Abilities")).not_to_be_checked()
        assert states() == ["none"] * 5, states()
        assert page.evaluate("window.__MOCK.table.entries.filter(e => e.frozen).length") == 0

        step("the group menu acts on everything inside the group")
        heading("Character 1").click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Group: Character 1")
        menu_item("Select all in group").click()
        expect(page.locator("#entry-sel")).to_contain_text("6 selected")
        expect(rows).to_have_count(9)  # Abilities was folded: it is unfolded so everything selected can be seen
        expect(page.locator("#entry-table tbody tr.sel[data-id]")).to_have_count(6)
        folded_now([])
        n_fz = n_calls("entries_freeze")
        heading("Character 1").click(button="right")
        menu_item("Freeze all in group").click()
        fz = more_calls("entries_freeze", n_fz)
        assert sorted(fz["ids"]) == c1 and fz["on"] is True, fz
        expect(box("Character 1")).to_be_checked()
        expect(box("Character 1 / Skills")).to_be_checked()
        heading("Character 1").click(button="right")
        menu_item("Unfreeze all in group").click()
        fz = more_calls("entries_freeze", n_fz + 1)
        assert sorted(fz["ids"]) == c1 and fz["on"] is False, fz
        expect(box("Character 1")).not_to_be_checked()
        # a group inside acts on its own entries only
        heading("Character 1 / Skills").click(button="right")
        menu_item("Set value for all in group…").click()
        expect(page.locator(".modal h3")).to_have_text("Set value")
        expect(page.locator(".modal-body p").first).to_contain_text("2 entries")
        n_sv = n_calls("entries_set_value")
        page.locator(".modal input").fill("12")
        page.locator(".modal input").press("Enter")
        expect(page.locator(".modal")).to_have_count(0)
        sv = more_calls("entries_set_value", n_sv)
        assert sorted(sv["ids"]) == sorted(ids_in("Character 1 / Skills")) and sv["text"] == "12", sv
        expect(row("Athletics").locator("td.val")).to_have_text("12")
        heading("Character 1").click(button="right")
        menu_item("Set value for all in group…").click()
        expect(page.locator(".modal-body p").first).to_contain_text("6 entries")
        page.click(".modal button:has-text('Cancel')")
        expect(page.locator(".modal")).to_have_count(0)
        row("Gold").locator("td.name").click()

        step("renaming or removing a group changes that one level for everything inside")
        fold("Character 1 / Abilities")  # it stays folded under its new name
        expect(rows).to_have_count(7)
        heading("Character 1 / Abilities").click(button="right")
        menu_item("Rename group…").click()
        expect(page.locator(".modal h3")).to_have_text("Rename group")
        expect(page.locator(".modal input")).to_have_value("Abilities")  # the name of that level, not the whole path
        expect(page.locator(".modal .help")).to_contain_text("inside another group")
        page.screenshot(path=f"{SHOTS}/14d_rename_group.png")
        page.locator(".modal input").fill("Attributes")
        page.locator(".modal input").press("Enter")
        expect(heading("Character 1 / Attributes")).to_have_count(1)
        assert groups() == ["Character 1", "Character 1 / Attributes", "Character 1 / Skills", "Character 2", "Character 2 / Abilities"], groups()
        expect(heading("Character 1 / Attributes").locator(".caret")).to_have_attribute("aria-expanded", "false")
        expect(rows).to_have_count(7)
        folded_now(["Character 1 / Attributes"])
        # the outer group: everything inside follows
        heading("Character 1").click(button="right")
        menu_item("Rename group…").click()
        page.locator(".modal input").fill("Hero")
        page.locator(".modal input").press("Enter")
        expect(heading("Hero / Skills")).to_have_count(1)
        assert entry_groups() == [None, "Hero", "Hero", "Hero / Attributes", "Hero / Attributes", "Hero / Skills", "Hero / Skills", "Character 2", "Character 2 / Abilities"], entry_groups()
        assert groups() == ["Hero", "Hero / Attributes", "Hero / Skills", "Character 2", "Character 2 / Abilities"], groups()
        expect(heading("Hero / Attributes").locator(".caret")).to_have_attribute("aria-expanded", "false")
        folded_now(["Hero / Attributes"])
        # a new name with "/" in it puts the group inside another one
        heading("Character 2").click(button="right")
        menu_item("Rename group…").click()
        page.locator(".modal input").fill("Party/Character 2")
        page.locator(".modal input").press("Enter")
        expect(heading("Party / Character 2 / Abilities")).to_have_count(1)
        assert entry_groups()[-2:] == ["Party / Character 2", "Party / Character 2 / Abilities"], entry_groups()
        assert heading("Party / Character 2 / Abilities").get_attribute("data-depth") == "2"
        # Party holds a group and no entry of its own: its heading has no number
        expect(heading("Party").locator(".gcount")).to_have_text("")
        expect(heading("Party / Character 2").locator(".gcount")).to_contain_text("(1)")
        page.screenshot(path=f"{SHOTS}/14c_renamed.png")
        # Ungroup takes one level away: what was directly in it moves up one level
        heading("Hero / Attributes").click(button="right")
        menu_item("Ungroup (keep the entries)").click()
        expect(heading("Hero / Attributes")).to_have_count(0)
        assert entry_groups()[:7] == [None, "Hero", "Hero", "Hero", "Hero", "Hero / Skills", "Hero / Skills"], entry_groups()
        expect(heading("Hero").locator(".gcount")).to_contain_text("(4)")
        fold("Hero / Skills")  # folded: it is still folded after the level above it is gone
        heading("Hero").click(button="right")
        menu_item("Ungroup (keep the entries)").click()
        expect(heading("Hero")).to_have_count(0)
        assert entry_groups()[:7] == [None, None, None, None, None, "Skills", "Skills"], entry_groups()
        assert groups() == ["Skills", "Party", "Party / Character 2", "Party / Character 2 / Abilities"], groups()
        expect(heading("Skills").locator(".caret")).to_have_attribute("aria-expanded", "false")
        folded_now(["Skills"])
        fold("Skills")
        expect(rows).to_have_count(9)

        step("Move up and Move down go by what is drawn: among a group's own entries, and over a whole group")
        order = shown()
        assert order == ["Gold", "Name", "Damage taken", "Strength", "Dexterity", "Athletics", "Stealth", "Strength", "Name"], order
        in_file = lambda: page.evaluate("window.__MOCK.table.entries.map(e => e.entry.name)")
        def move(button, want):
            # (the table is drawn again once the back end has moved the entry)
            page.click(button)
            wait_js(page, "JSON.stringify([...document.querySelectorAll('#entry-table tbody tr[data-id] td.name')].map(e => e.textContent)) === " + json.dumps(json.dumps(want, separators=(",", ":"))))
        # an entry in no group steps over the whole group below it, then over the next one, and back
        row("Dexterity").locator("td.name").click()
        move("#btn-entry-down", ["Gold", "Name", "Damage taken", "Strength", "Athletics", "Stealth", "Dexterity", "Strength", "Name"])
        assert groups() == ["Skills", "Party", "Party / Character 2", "Party / Character 2 / Abilities"], groups()
        move("#btn-entry-down", ["Gold", "Name", "Damage taken", "Strength", "Athletics", "Stealth", "Strength", "Name", "Dexterity"])
        was = in_file()
        page.click("#btn-entry-down")  # it is the last thing in the table: nothing happens
        page.wait_for_timeout(300)
        assert shown()[-1] == "Dexterity" and in_file() == was, (shown(), in_file())
        move("#btn-entry-up", ["Gold", "Name", "Damage taken", "Strength", "Athletics", "Stealth", "Dexterity", "Strength", "Name"])
        move("#btn-entry-up", order)
        # inside a group: among the group's own entries
        row("Athletics").locator("td.name").click()
        move("#btn-entry-down", ["Gold", "Name", "Damage taken", "Strength", "Dexterity", "Stealth", "Athletics", "Strength", "Name"])
        was = in_file()
        page.click("#btn-entry-down")  # the last of the group's own entries: it stays, in the window and in the file
        page.wait_for_timeout(300)
        assert shown() == ["Gold", "Name", "Damage taken", "Strength", "Dexterity", "Stealth", "Athletics", "Strength", "Name"] and in_file() == was, (shown(), in_file())
        move("#btn-entry-up", order)
        # the one entry a group has of its own, drawn below the group inside it: it has nowhere to go
        rows.last.locator("td.name").click()
        was = in_file()
        page.click("#btn-entry-up")
        page.click("#btn-entry-down")
        page.wait_for_timeout(300)
        assert shown() == order and in_file() == was, (shown(), in_file())
        row("Gold").locator("td.name").click()

        step("the Group menu and the entry editor offer whole paths")
        # (the entry in the innermost group: it is drawn above its outer group's own entry)
        innermost = page.locator("#entry-table tbody tr[data-id]", has=page.locator("td.name", has_text="Strength")).last
        innermost.locator("td.name").click()
        innermost.locator("td.name").click(button="right")
        menu_item("Group").hover()
        expect(page.locator(".ctx-menu")).to_have_count(2)
        offered = page.locator(".ctx-menu").nth(1).locator(".ctx-item .lb").all_inner_texts()
        assert offered[:4] == ["Skills", "Party", "Party / Character 2", "Party / Character 2 / Abilities"], offered
        expect(menu_item("Party / Character 2 / Abilities").locator(".ck")).to_have_text("✓")
        n_pt = n_calls("entries_patch")
        menu_item("Party / Character 2").click()
        assert more_calls("entries_patch", n_pt)["patch"] == {"group": "Party / Character 2"}
        expect(heading("Party / Character 2 / Abilities")).to_have_count(0)
        rows.last.locator("td.name").click()
        page.click("#btn-entry-edit")
        expect(page.locator(".modal h3")).to_have_text("Edit entry")
        offered = page.eval_on_selector_all(".modal #grp-list option", "els => els.map(e => e.value)")
        assert offered == ["Skills", "Party", "Party / Character 2"], offered
        expect(page.locator(".modal input[list=grp-list]")).to_have_value("Party / Character 2")
        page.fill(".modal input[list=grp-list]", " Party/Character 2 /  Spells ")
        page.click(".modal button:has-text('Save changes')")
        expect(page.locator(".modal")).to_have_count(0)
        assert calls(page, "entry_update")[-1]["entry"]["group"] == "Party / Character 2 / Spells", calls(page, "entry_update")[-1]
        expect(heading("Party / Character 2 / Spells")).to_have_count(1)
        # left for the last steps: Skills frozen, to see it unfrozen once no program is chosen
        box("Skills").check()
        expect(page.locator("#entry-table tbody tr.frozen[data-id]")).to_have_count(2)
        page.keyboard.press("Control+s")
        expect(page.locator("#dirty-dot")).to_be_hidden()

        # ---- the columns again, now with a table in the window (every column is still switched on)
        th = lambda c: page.locator(f"#entry-table thead th.c-{c}")
        col_w = lambda c: th(c).bounding_box()["width"]
        grip = lambda c: th(c).locator(".col-grip")
        wrap_scroll = lambda: page.evaluate("(() => { const w = document.querySelector('#tab-table .tbl-wrap'); return [w.scrollWidth, w.clientWidth]; })()")
        cut_off = lambda cell: cell.evaluate("e => e.scrollWidth > e.clientWidth")
        def drag(c, dx):
            # press on the line at the right edge of a heading, move the mouse sideways, let go
            b = grip(c).bounding_box()
            x, y = b["x"] + b["width"] / 2, b["y"] + b["height"] / 2
            page.mouse.move(x, y)
            page.mouse.down()
            page.mouse.move(x + dx, y, steps=5)
            page.mouse.up()
        def rows_fill_the_table():
            # in every row, the cells in view add up to the table's width: no cell of a hidden
            # column takes room, and group headings span exactly the columns that are shown
            return page.evaluate("""() => {
                const t = document.querySelector('#entry-table');
                const w = t.getBoundingClientRect().width;
                const off = [...t.querySelectorAll('thead tr, tbody tr')].filter(tr => Math.abs([...tr.children].reduce((s, c) => s + c.getBoundingClientRect().width, 0) - w) > 1.5);
                return off.map(tr => tr.className || tr.dataset.id || 'heading');
            }""")
        def choose_columns(*names, reset=False):
            # tick or untick columns in the list (opened from the headings), then close it
            th("name").click(button="right")
            if reset:
                menu_item(RESET).click()
            for c in names:
                menu_item(c).click()
            page.keyboard.press("Escape")
            expect(page.locator(".ctx-menu")).to_have_count(0)

        step("columns: dragging the line after a heading makes that column wider or narrower")
        assert col_heads() == ALL_COLS, col_heads()
        for c in ("name", "val", "type", "addr", "keys"):
            expect(grip(c)).to_be_visible()
            assert grip(c).evaluate("e => getComputedStyle(e).cursor") == "col-resize", c
        expect(grip("val")).to_have_attribute("title", re.compile("Drag"))
        expect(grip("notes")).to_be_hidden()  # the last column takes the room that is left
        expect(th("frz").locator(".col-grip")).to_have_count(0)  # Freeze keeps its width
        usual7 = {c: col_w(c) for c in ("frz", "name", "val", "type", "addr", "keys", "notes")}
        n = n_calls("settings_set_columns")
        drag("val", 60)
        assert abs(col_w("val") - (usual7["val"] + 60)) <= 1.5, (col_w("val"), usual7["val"])
        # the other columns keep their widths and move along; the last one gives up the room
        for c in ("frz", "name", "type", "addr", "keys"):
            assert abs(col_w(c) - usual7[c]) <= 1, (c, col_w(c), usual7[c])
        assert abs(col_w("notes") - (usual7["notes"] - 60)) <= 1.5, (col_w("notes"), usual7["notes"])
        assert not rows_fill_the_table(), rows_fill_the_table()
        # the width is sent to the back end once, when the mouse button is let go
        saved = more_calls("settings_set_columns", n)
        page.wait_for_timeout(200)
        assert n_calls("settings_set_columns") == n + 1, calls(page, "settings_set_columns")[n:]
        assert saved["shown"] == [COL_KEYS[c] for c in ALL_COLS] and list(saved["widths"]) == ["value"], saved
        assert abs(saved["widths"]["value"] - (usual7["val"] + 60)) <= 1.5 and saved["widths"]["value"] == round(saved["widths"]["value"]), saved
        page.screenshot(path=f"{SHOTS}/15_column_dragged.png")
        # narrower, but not below a least width
        drag("val", -400)
        assert col_w("val") == 64, col_w("val")
        assert more_calls("settings_set_columns", n + 1)["widths"] == {"value": 64}
        # dragged very wide: the last column keeps a least width, and the table scrolls sideways
        drag("name", 700)
        assert abs(col_w("name") - (usual7["name"] + 700)) <= 1.5 and col_w("notes") >= 55, (col_w("name"), col_w("notes"))
        sc = wrap_scroll()
        assert sc[0] > sc[1], sc
        assert not rows_fill_the_table(), rows_fill_the_table()
        # a double-click on the line puts that column back to its usual width
        grip("name").dblclick()
        assert abs(col_w("name") - usual7["name"]) <= 1, (col_w("name"), usual7["name"])
        sc = wrap_scroll()
        assert sc[0] <= sc[1], sc
        columns_saved(ALL_COLS, {"value": 64})
        grip("val").dblclick()
        assert abs(col_w("val") - usual7["val"]) <= 1, (col_w("val"), usual7["val"])
        columns_saved(ALL_COLS)
        # a click on a line without moving the mouse changes nothing
        n = n_calls("settings_set_columns")
        grip("type").click()
        page.wait_for_timeout(200)
        assert abs(col_w("type") - usual7["type"]) <= 1 and n_calls("settings_set_columns") == n

        step("columns: a heading is dragged to move its column")
        drop_line = page.locator(".col-drop")
        def grab(c):
            # press on the word of a heading (in Name's, the arrow that folds the groups is before it)
            b = th(c).bounding_box()
            page.mouse.move(b["x"] + (40 if c == "name" else 22), b["y"] + b["height"] / 2)
            page.mouse.down()
        def over(c, part):
            # move on to a place inside another heading: 0 is its left edge, 1 its right one
            b = th(c).bounding_box()
            page.mouse.move(b["x"] + b["width"] * part, b["y"] + b["height"] / 2, steps=6)
        def entry_cells(name):
            # what the cells in view of an entry are, left to right
            return row(name).evaluate("tr => [...tr.children].filter(e => e.getBoundingClientRect().width > 0).map(e => e.classList[0])")
        n = n_calls("settings_set_columns")
        grab("val")
        expect(drop_line).to_have_count(0)  # pressing alone is not dragging
        over("name", 0.2)
        # a line says where the column will go: here before Name
        expect(drop_line).to_be_visible()
        line, name_at = drop_line.bounding_box(), th("name").bounding_box()
        assert abs(line["x"] + line["width"] / 2 - name_at["x"]) <= 2, (line, name_at)
        assert line["height"] >= 200, line
        page.screenshot(path=f"{SHOTS}/15e_column_moving.png")
        assert col_heads() == ALL_COLS, "nothing moves before the mouse button is let go"
        page.mouse.up()
        expect(drop_line).to_have_count(0)
        moved = ["Freeze", "Value", "Name", "Type", "Address", "Hotkeys", "Notes"]
        assert col_heads() == moved, col_heads()
        # the entries' cells moved with it, and a group's heading still starts in the Name column
        assert entry_cells("Gold") == ["c-frz", "val", "name", "type", "addr", "keys", "notes"], entry_cells("Gold")
        assert not rows_fill_the_table(), rows_fill_the_table()
        gname = heading("Skills").locator("td.gname")
        assert abs(gname.bounding_box()["x"] - th("name").bounding_box()["x"]) <= 1, gname.bounding_box()
        assert gname.get_attribute("colspan") == "5"
        columns_saved(moved, order=moved)
        page.wait_for_timeout(200)
        assert n_calls("settings_set_columns") == n + 1, "remembered once"
        page.screenshot(path=f"{SHOTS}/15f_column_moved.png")
        # the table still works: a value is typed in its new place
        row("Gold").locator("td.val").click()
        row("Gold").locator("td.val input").press("Escape")

        step("columns: Esc, or letting go where the column is, leaves it there")
        n = n_calls("settings_set_columns")
        grab("type")
        over("notes", 0.9)
        expect(drop_line).to_be_visible()
        page.keyboard.press("Escape")
        expect(drop_line).to_have_count(0)
        over("notes", 0.5)
        expect(drop_line).to_have_count(0)  # it is over, whatever the mouse still does
        page.mouse.up()
        assert col_heads() == moved, col_heads()
        grab("type")
        over("type", 0.9)  # on itself, and on the near half of its neighbour: it would stay
        expect(drop_line).to_have_count(0)
        over("addr", 0.3)
        expect(drop_line).to_have_count(0)
        page.mouse.up()
        grab("type")  # a click is not a drag
        page.mouse.up()
        page.wait_for_timeout(200)
        assert col_heads() == moved and n_calls("settings_set_columns") == n, (col_heads(), n_calls("settings_set_columns") - n)
        # the line that changes a column's width doesn't move the column
        drag("type", 30)
        assert col_heads() == moved and more_calls("settings_set_columns", n)["widths"], col_heads()
        grip("type").dblclick()

        step("columns: any column can be first or last, Freeze and Name too")
        grab("frz")
        over("notes", 0.9)
        page.mouse.up()
        assert col_heads() == ["Value", "Name", "Type", "Address", "Hotkeys", "Notes", "Freeze"], col_heads()
        # Notes takes the room that is left, with Freeze at its usual width behind it
        assert col_w("frz") == usual7["frz"] and abs(col_w("notes") - usual7["notes"]) <= 1.5, (col_w("frz"), col_w("notes"))
        expect(grip("notes")).to_be_hidden()
        assert not rows_fill_the_table(), rows_fill_the_table()
        b, t = box("Skills").bounding_box(), th("frz").bounding_box()
        assert t["x"] <= b["x"] and b["x"] + b["width"] <= t["x"] + t["width"], (b, t)
        grab("name")
        over("frz", 0.8)
        page.mouse.up()
        assert col_heads() == ["Value", "Type", "Address", "Hotkeys", "Notes", "Freeze", "Name"], col_heads()
        assert not rows_fill_the_table(), rows_fill_the_table()
        assert heading("Skills").locator("td.gname").get_attribute("colspan") == "1"
        page.screenshot(path=f"{SHOTS}/15g_name_last.png")
        # folding by a click anywhere on the heading's row still works
        heading("Skills").locator("td").first.click()
        expect(rows).to_have_count(7)
        heading("Skills").locator("td").first.click()
        expect(rows).to_have_count(9)

        step("columns: the menu of a heading moves its column too, and the list has the columns in their order")
        now = ["Value", "Type", "Address", "Hotkeys", "Notes", "Freeze", "Name"]
        th("name").click(button="right")
        assert col_list() == want_list(now, False, "Name", now), col_list()
        menu_item("Move Name to the left").click()
        now = ["Value", "Type", "Address", "Hotkeys", "Notes", "Name", "Freeze"]
        assert col_heads() == now, col_heads()
        expect(page.locator(".ctx-menu")).to_have_count(1)  # it stays open, for the next step to the left
        menu_item("Move Name to the left").click()
        now = ["Value", "Type", "Address", "Hotkeys", "Name", "Notes", "Freeze"]
        assert col_heads() == now, col_heads()
        menu_item("Move Name to the right").click()
        menu_item("Move Name to the right").click()
        assert col_heads()[-1] == "Name", col_heads()
        # a column that isn't shown is stepped over, and keeps its place for when it comes back
        menu_item("Freeze").click()
        menu_item("Move Name to the left").click()
        assert col_heads() == ["Value", "Type", "Address", "Hotkeys", "Name", "Notes"], col_heads()
        menu_item("Freeze").click()
        assert col_heads() == ["Value", "Type", "Address", "Hotkeys", "Name", "Notes", "Freeze"], col_heads()
        menu_item(RESET).click()
        assert col_heads() == USUAL_COLS, col_heads()
        assert col_list() == want_list(USUAL_COLS, True, "Name"), col_list()
        # the usual columns in another order: there is a way back from that too
        menu_item("Move Name to the left").click()
        now = ["Name", "Freeze", "Type", "Value", "Notes"]
        every = ["Name", "Freeze", "Type", "Value", "Address", "Hotkeys", "Notes"]
        assert col_heads() == now, col_heads()
        assert col_list() == want_list(now, False, "Name", every), col_list()
        # a group's name goes on across the columns behind it, but not past a Freeze that is shown
        gname = heading("Skills").locator("td.gname")
        assert gname.get_attribute("colspan") == "1" and not rows_fill_the_table(), (gname.get_attribute("colspan"), rows_fill_the_table())
        menu_item("Freeze").click()
        assert gname.get_attribute("colspan") == "4" and not rows_fill_the_table(), (gname.get_attribute("colspan"), rows_fill_the_table())
        menu_item(RESET).click()
        assert col_heads() == USUAL_COLS, col_heads()
        for c in ("Address", "Hotkeys"):
            menu_item(c).click()
        page.keyboard.press("Escape")
        assert col_heads() == ALL_COLS, col_heads()
        columns_saved(ALL_COLS)

        step("columns: a name, value or address that is cut off shows all of it when you point at it")
        long_name = "Damage taken since the last rest at an inn or in a camp"
        long_value = "Artorius the Abysswalker, first of the four knights"
        rename = "([name, value]) => { const M = window.__MOCK; M.table.entries.find(e => e.entry.name === 'Name').value = value[0]; const d = M.table.entries.find(e => e.entry.name === name[0]); d.entry = Object.assign({}, d.entry, { name: name[1] }); M.extRev++; }"
        page.evaluate(rename, [["Damage taken", long_name], [long_value]])
        expect(row("Damage taken since").locator("td.name")).to_have_text(long_name)
        vcell = row("Name").locator("td.val")
        expect(vcell.locator(".v")).to_have_text(long_value)
        page.mouse.move(5, 5)
        expect(tip).to_have_count(0)
        # a value: the box has all of it, and the browser's own tooltip stays out of the way
        assert cut_off(vcell)
        vcell.hover()
        expect(tip).to_be_visible()
        assert tip.evaluate("e => e.textContent") == long_value
        assert not vcell.get_attribute("title")
        assert inside(tip.bounding_box()), tip.bounding_box()
        page.wait_for_timeout(500)  # (the table's values are read again meanwhile)
        expect(tip).to_be_visible()
        assert not vcell.get_attribute("title")
        page.screenshot(path=f"{SHOTS}/15a_cut_off_value.png")
        # pointing somewhere else takes the box away, and the cell has its usual hint again
        page.mouse.move(5, 5)
        expect(tip).to_have_count(0)
        expect(vcell).to_have_attribute("title", "Click to change")
        # a click on the value still opens it for typing, without the box in the way
        vcell.hover()
        expect(tip).to_be_visible()
        vcell.click()
        expect(vcell.locator("input")).to_be_visible()
        expect(tip).to_have_count(0)
        vcell.locator("input").press("Escape")
        page.mouse.move(5, 5)
        # a value that fits gets no box
        gold_v = row("Gold").locator("td.val")
        assert not cut_off(gold_v)
        gold_v.hover()
        page.wait_for_timeout(700)
        expect(tip).to_have_count(0)
        expect(gold_v).to_have_attribute("title", "Click to change")
        # a name
        ncell = row("Damage taken since").locator("td.name")
        assert cut_off(ncell)
        ncell.hover()
        expect(tip).to_have_text(long_name)
        row("Gold").locator("td.name").hover()  # this one fits
        page.wait_for_timeout(700)
        expect(tip).to_have_count(0)
        # an address: all of it, and where it points right now
        acell = row("Name").locator("td.addr")
        assert cut_off(acell)
        acell.hover()
        expect(tip).to_be_visible()
        shown_addr = tip.evaluate("e => e.textContent").split("\n")
        assert shown_addr[0] == "[CrimsonDesert.exe+0x6010]+0x80" and re.fullmatch(r"= [0-9A-F]{6,}", shown_addr[1]), shown_addr
        assert not acell.get_attribute("title")
        page.screenshot(path=f"{SHOTS}/15b_cut_off_address.png")
        page.mouse.move(5, 5)
        expect(tip).to_have_count(0)
        # the notes keep their box
        row("Gold").locator("td.notes").hover()
        expect(tip).to_have_text("Shared by the whole party.")
        page.mouse.move(5, 5)
        expect(tip).to_have_count(0)
        page.evaluate(rename, [[long_name, "Damage taken"], ["Artorius"]])
        expect(row("Damage taken").locator("td.name")).to_have_text("Damage taken")

        step("columns: back to the usual columns, order and widths")
        drag("val", 40)
        drag("addr", -30)
        th("val").click(button="right")
        assert col_list() == want_list(ALL_COLS, False, "Value"), col_list()
        menu_item(RESET).click()
        assert col_heads() == USUAL_COLS, col_heads()
        expect(page.locator(".ctx-menu")).to_have_count(1)  # the list stays open and shows the usual columns
        assert col_list() == want_list(USUAL_COLS, True, "Value"), col_list()
        page.keyboard.press("Escape")
        columns_saved(USUAL_COLS)
        # with fewer columns in the way, Name and Value have more room than before
        usual5 = {c: col_w(c) for c in ("frz", "name", "type", "val", "notes")}
        assert usual5["name"] >= usual7["name"] + 60 and usual5["val"] >= usual7["val"] + 60 and usual5["frz"] == usual7["frz"], (usual5, usual7)
        # switching a column on again shows it at its usual width, not the one dragged before
        choose_columns("Address")
        assert abs(col_w("addr") - usual7["addr"]) <= 1, (col_w("addr"), usual7["addr"])
        choose_columns("Address")
        assert col_heads() == USUAL_COLS, col_heads()

        step("with the usual columns, groups, menus, notes and typing a value work as before")
        for c in ("addr", "keys"):
            expect(row("Gold").locator(f"td.{c}")).to_be_hidden()
        assert not rows_fill_the_table(), rows_fill_the_table()
        assert heading("Skills").locator("td.gname").get_attribute("colspan") == "4"
        # folding a group
        fold("Skills")
        expect(rows).to_have_count(7)
        fold("Skills")
        expect(rows).to_have_count(9)
        # the tick box on a group heading
        n_fz = n_calls("entries_freeze")
        box("Party").check()
        assert more_calls("entries_freeze", n_fz)["on"] is True
        expect(box("Party / Character 2")).to_be_checked()
        box("Party").uncheck()
        assert more_calls("entries_freeze", n_fz + 1)["on"] is False
        expect(box("Skills")).to_be_checked()  # (left frozen for the last steps)
        # typing a value in place
        gold = row("Gold")
        gold.locator("td.val").click()
        gold.locator("td.val input").fill("4242")
        gold.locator("td.val input").press("Enter")
        expect(gold.locator("td.val")).to_have_text("4242")
        # the right-click menu and the entry editor
        gold.locator("td.name").click(button="right")
        menu_item("Edit…").click()
        expect(page.locator(".modal h3")).to_have_text("Edit entry")
        page.click(".modal button:has-text('Cancel')")
        gold.locator("td.name").dblclick()
        expect(page.locator(".modal h3")).to_have_text("Edit entry")
        page.click(".modal button:has-text('Cancel')")
        expect(page.locator(".modal")).to_have_count(0)
        # the notes' box
        gold.locator("td.notes").hover()
        expect(tip).to_have_text("Shared by the whole party.")
        page.screenshot(path=f"{SHOTS}/15c_usual_columns.png")
        page.mouse.move(5, 5)
        expect(tip).to_have_count(0)
        # linked copies: without the Address column, the "+1 copy" tag is by the name, and a copy
        # says where it is after "copy 1"
        set_copies = "copies => { const M = window.__MOCK; const g = M.table.entries.find(e => e.entry.name === 'Gold'); g.entry = Object.assign({}, g.entry, { copies }); M.extRev++; }"
        page.evaluate(set_copies, ["1F2A3B4C9A0"])
        expect(gold.locator("td.name .copies-chip")).to_have_text("+1 copy")
        expect(gold.locator("td.name .copies-chip")).to_be_visible()
        gold.locator("td.name .copies-chip").click()
        copy_row = page.locator("#entry-table tr.copy-row")
        expect(copy_row).to_have_count(1)
        expect(copy_row.locator("td.name")).to_contain_text("copy 1")
        expect(copy_row.locator("td.name .copy-at")).to_have_text("1F2A3B4C9A0")
        expect(copy_row.locator("td.val")).to_have_text("4242")
        assert not rows_fill_the_table(), rows_fill_the_table()
        page.screenshot(path=f"{SHOTS}/15c2_usual_columns_copies.png")
        gold.locator("td.name .copies-chip").click()
        expect(copy_row).to_have_count(0)
        # with the Address column the tag is by the address, where it always was
        choose_columns("Address")
        expect(gold.locator("td.addr .copies-chip")).to_have_text("+1 copy")
        expect(gold.locator("td.name")).to_have_text("Gold")
        gold.locator("td.addr .copies-chip").click()
        expect(copy_row.locator("td.name")).to_have_text("copy 1")
        expect(copy_row.locator("td.addr .expr")).to_have_text("1F2A3B4C9A0")
        gold.locator("td.addr .copies-chip").click()
        choose_columns("Address")
        assert col_heads() == USUAL_COLS, col_heads()
        page.evaluate(set_copies, [])
        expect(gold.locator(".copies-chip")).to_have_count(0)

        step("columns: any set works, down to Name alone")
        choose_columns("Freeze", "Type", "Value", "Notes")
        assert col_heads() == ["Name"], col_heads()
        columns_saved(["Name"])
        table_w = page.locator("#entry-table").bounding_box()["width"]
        assert abs(col_w("name") - table_w) <= 1, (col_w("name"), table_w)
        expect(grip("name")).to_be_hidden()  # it is the last column now
        assert not rows_fill_the_table(), rows_fill_the_table()
        # group headings span the one column, fold as ever, and have their menu; so have entries
        assert heading("Skills").locator("td.gname").get_attribute("colspan") == "1"
        expect(box("Skills")).to_be_hidden()
        fold("Skills")
        expect(rows).to_have_count(7)
        fold("Skills")
        expect(rows).to_have_count(9)
        heading("Skills").click(button="right")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Group: Skills")
        page.keyboard.press("Escape")
        row("Gold").locator("td.name").click(button="right")
        expect(menu_item("Set value…")).to_have_count(1)
        page.keyboard.press("Escape")
        # the arrow that folds every group is in the Name heading whatever else is shown, right
        # above the arrows of the outermost groups, and works
        expect(fa).to_be_visible()
        fa_top_box = page.locator("#entry-table tr.group[data-depth='0'] .caret").first.bounding_box()
        fa_box = fa.bounding_box()
        assert fa_box["width"] >= 24 and fa_box["height"] >= 24, fa_box
        assert fa_top_box["width"] >= 24 and fa_top_box["height"] >= 24, fa_top_box
        assert abs((fa_box["x"] + fa_box["width"] / 2) - (fa_top_box["x"] + fa_top_box["width"] / 2)) <= 2, (fa_box, fa_top_box)
        assert fa_says() == FOLD_ALL, fa_says()
        fa.click()
        wait_js(page, "[...document.querySelectorAll('#entry-table tr.group .caret')].every(c => c.getAttribute('aria-expanded') === 'false')")
        assert fa_says() == UNFOLD_ALL, fa_says()
        folded_now(groups_all())
        fa.click()
        expect(rows).to_have_count(9)
        assert fa_says() == FOLD_ALL, fa_says()
        folded_now([])
        page.screenshot(path=f"{SHOTS}/15d_name_only.png")
        # another odd set: Freeze, Name and Hotkeys. The last one shown is the one without a line
        choose_columns("Freeze", "Hotkeys")
        assert col_heads() == ["Freeze", "Name", "Hotkeys"], col_heads()
        expect(grip("name")).to_be_visible()
        expect(grip("keys")).to_be_hidden()
        assert heading("Skills").locator("td.gname").get_attribute("colspan") == "2"
        expect(box("Skills")).to_be_checked()
        assert not rows_fill_the_table(), rows_fill_the_table()
        choose_columns(reset=True)
        assert col_heads() == USUAL_COLS, col_heads()
        columns_saved(USUAL_COLS)

        # ---- names for values: an entry can carry a list that gives its numbers names. The table
        # shows the name where the number was, and offers the list when the value is changed.
        NAMES_HELP = "A row needs both a number and its name."
        vn_rows = page.locator(".modal #ed-names .vn-row")
        vn_add = page.locator(".modal #ed-names-add")
        vn_list = page.locator(".modal #ed-names-list")
        vn_note = page.locator(".modal #ed-names-note")
        def vn_fill(*pairs):
            # one more row for each pair, filled in
            for number, name in pairs:
                vn_add.click()
                vn_rows.last.locator("input.vn-num").fill(number)
                vn_rows.last.locator("input.vn-name").fill(name)
        vn_shown = lambda: page.eval_on_selector_all(".modal #ed-names .vn-row", "els => els.map(e => [e.querySelector('.vn-num').value, e.querySelector('.vn-name').value])")
        pop = page.locator(".val-pop")
        pop_rows = lambda: page.eval_on_selector_all(".val-pop .pick-row", "els => els.map(e => [e.querySelector('.t').textContent, (e.querySelector('.n') || {}).textContent || '', e.classList.contains('current'), e.classList.contains('active')])")
        pop_row = lambda name: page.locator(".val-pop .pick-row", has=page.locator(f".t:text-is({json.dumps(name, ensure_ascii=False)})"))
        vcell_of = lambda name: row(name).locator("td.val")
        # give an entry a number in the fake game's memory, as the game itself would
        game_sets = lambda name, value: page.evaluate("([name, value]) => { window.__MOCK.table.entries.find(e => e.entry.name === name).value = value; }", [name, value])
        entry_of = lambda name: page.evaluate("name => window.__MOCK.table.entries.find(e => e.entry.name === name).entry", name)
        id_of = lambda name: page.evaluate("name => window.__MOCK.table.entries.find(e => e.entry.name === name).id", name)
        SPEEDS = {"0": "1×", "1": "2×", "2": "3×"}
        def from_outside(change, arg=None):
            # change the table behind the window's back, the way Claude's connection does, and
            # wait until the window has read the table again and drawn it
            page.evaluate("document.querySelectorAll('#entry-table tbody tr').forEach(tr => { tr.dataset.before = '1'; })")
            page.evaluate(change, arg)
            wait_js(page, "!document.querySelector('#entry-table tbody tr[data-before]')")

        step("a dialog puts the keyboard in its first box, but never takes it out of one picked meanwhile")
        focus_after = "pick => { document.querySelector('#btn-table-info').click(); if (pick) document.querySelector(pick).focus(); return new Promise(done => setTimeout(() => done(document.activeElement.id || document.activeElement.value), 60)); }"
        assert page.evaluate(focus_after, "#table-info-version") == "table-info-version"
        page.keyboard.press("Escape")
        assert page.evaluate(focus_after, None) == page.locator("#table-name").inner_text()  # (the first box holds the name)
        page.keyboard.press("Escape")
        expect(page.locator(".modal")).to_have_count(0)

        step("names for values: the entry editor has rows of number and name, for numbers only")
        n_rows_before = rows.count()
        page.click("#btn-entry-add")
        expect(page.locator(".modal h3")).to_have_text("Add an entry")
        page.locator(".modal .ed-grid label.field.wide input").first.fill("Travel speed")
        page.fill(".modal input[placeholder^='e.g. Game.exe']", "CrimsonDesert.exe+0x7000")
        expect(page.locator(".modal #ed-names")).to_be_visible()
        expect(vn_rows).to_have_count(0)
        expect(vn_add).to_have_text("+ Add a name")
        # text has no names: the part is only there for numbers
        vt = page.locator(".modal label.field:has-text('Value type') select")
        vt.select_option("string")
        expect(page.locator(".modal #ed-names")).to_be_hidden()
        vt.select_option("u32")
        expect(page.locator(".modal #ed-names")).to_be_visible()
        # a new row has the keyboard in its number box
        vn_add.click()
        expect(vn_rows).to_have_count(1)
        expect(vn_rows.first.locator("input.vn-num")).to_be_focused()
        # half a row: Save says what is missing, and the editor stays
        vn_rows.first.locator("input.vn-num").fill("2")
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".toast").last).to_contain_text(NAMES_HELP)
        expect(page.locator(".modal")).to_be_visible()
        vn_rows.first.locator("input.vn-name").fill("3×")
        # something that isn't a number
        vn_fill(("fast", "4×"))
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".toast").last).to_contain_text('"fast" isn\'t a number')
        expect(page.locator(".modal")).to_be_visible()
        # thousands have no separator, and a point and a comma both stand in front of decimals
        vn_rows.nth(1).locator("input.vn-num").fill("1,500")
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".toast").last).to_contain_text('"1,500" isn\'t a number. Type it without commas between the thousands')
        vn_rows.nth(1).locator("input.vn-num").fill("1.234,5")
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".toast").last).to_contain_text('"1.234,5" isn\'t a number')
        vn_rows.first.locator("input.vn-num").fill("1.5")
        vn_rows.nth(1).locator("input.vn-num").fill("1,5")
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".toast").last).to_contain_text("The number 1,5 is there twice")
        vn_rows.first.locator("input.vn-num").fill("2")
        vn_rows.nth(1).locator("input.vn-num").fill("2")
        # the same number twice
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".toast").last).to_contain_text("The number 2 is there twice")
        # a row can be taken away again
        vn_rows.nth(1).locator("button[title='Remove']").click()
        expect(vn_rows).to_have_count(1)
        vn_fill(("0", "1×"), ("1", " 2× "))
        vn_add.click()  # (a row left empty doesn't count)
        assert vn_shown() == [["2", "3×"], ["0", "1×"], ["1", " 2× "], ["", ""]], vn_shown()
        expect(vn_list).to_have_value("")
        expect(vn_note).to_contain_text("Give the list a name to use it for other entries too")
        page.screenshot(path=f"{SHOTS}/16a_names_editor.png")
        n_lists = n_calls("table_set_list")
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".modal")).to_have_count(0)
        added = calls(page, "entry_add")[-1]["entry"]
        assert added["values"] == SPEEDS and added["list"] is None, added
        assert n_calls("table_set_list") == n_lists, "names of the entry's own are part of the entry"
        expect(rows).to_have_count(n_rows_before + 1)
        # the editor shows them again, in the order of their numbers
        row("Travel speed").locator("td.name").dblclick()
        expect(page.locator(".modal h3")).to_have_text("Edit entry")
        assert vn_shown() == [["0", "1×"], ["1", "2×"], ["2", "3×"]], vn_shown()
        page.click(".modal button:has-text('Cancel')")

        step("names for values: the table shows the name where the number was")
        speed_v = vcell_of("Travel speed")
        game_sets("Travel speed", "1")
        expect(speed_v.locator(".v")).to_have_text("2×")
        expect(speed_v).to_have_attribute("title", "The number is 1. Click to change")
        # a small arrow after the value says there is a list behind it
        expect(speed_v).to_have_class(re.compile(r"\bhas-names\b"))
        assert "▾" in speed_v.locator(".v").evaluate("e => getComputedStyle(e, '::after').content")
        # a number that isn't on the list is shown as a number
        game_sets("Travel speed", "7")
        expect(speed_v.locator(".v")).to_have_text("7")
        expect(speed_v).to_have_attribute("title", "Click to change")
        expect(speed_v).to_have_class(re.compile(r"\bhas-names\b"))
        # an entry without names looks as it always did
        expect(vcell_of("Gold")).not_to_have_class(re.compile(r"\bhas-names\b"))
        assert vcell_of("Gold").locator(".v").evaluate("e => getComputedStyle(e, '::after').content") in ("none", "normal", '""')
        game_sets("Travel speed", "1")
        expect(speed_v.locator(".v")).to_have_text("2×")
        page.screenshot(path=f"{SHOTS}/16b_names_table.png")

        step("names for values: a click on the value offers the list, and a click on a name sets it")
        speed_id = id_of("Travel speed")
        n_num, n_val = n_calls("entries_set_number"), n_calls("entries_set_value")
        expect(pop).to_have_count(0)
        speed_v.click()
        box_in = speed_v.locator("input")
        expect(box_in).to_be_focused()
        expect(box_in).to_have_value("2×")
        expect(pop).to_be_visible()
        # every name with its number; the one the entry has now is marked as that, and none is
        # marked for Enter yet
        assert pop_rows() == [["1×", "0", False, False], ["2×", "1", True, False], ["3×", "2", False, False]], pop_rows()
        # the list is right under the value's box, inside the window
        b, l = box_in.bounding_box(), pop.bounding_box()
        assert abs(l["y"] - (b["y"] + b["height"])) <= 4 and abs(l["x"] - b["x"]) <= 12 and inside(l), (b, l)
        page.screenshot(path=f"{SHOTS}/16c_names_list.png")
        pop_row("3×").click()
        expect(pop).to_have_count(0)
        expect(speed_v.locator("input")).to_have_count(0)
        sent = more_calls("entries_set_number", n_num)
        assert sent == {"cmd": "entries_set_number", "ids": [speed_id], "number": "2"}, sent
        expect(speed_v.locator(".v")).to_have_text("3×")
        assert n_calls("entries_set_value") == n_val, "a picked row sends its number, not text to be read"
        # Esc closes the box and the list, and writes nothing
        speed_v.click()
        expect(pop).to_be_visible()
        page.keyboard.press("Escape")
        expect(pop).to_have_count(0)
        expect(speed_v.locator("input")).to_have_count(0)
        # so does a click somewhere else while nothing was typed
        speed_v.click()
        expect(pop).to_be_visible()
        row("Gold").locator("td.name").click()
        expect(pop).to_have_count(0)
        expect(speed_v.locator("input")).to_have_count(0)
        page.wait_for_timeout(200)
        assert (n_calls("entries_set_number"), n_calls("entries_set_value")) == (n_num + 1, n_val)
        expect(speed_v.locator(".v")).to_have_text("3×")

        step("names for values: typing narrows the list; Enter takes the marked name, or what was typed")
        n_num, n_val = n_calls("entries_set_number"), n_calls("entries_set_value")
        # a name, or part of one: the first that matches is marked, and Enter takes it
        speed_v.click()
        page.keyboard.type("2×")
        assert pop_rows() == [["2×", "1", False, True]], pop_rows()
        page.keyboard.press("Enter")
        expect(pop).to_have_count(0)
        assert more_calls("entries_set_number", n_num)["number"] == "1"
        expect(speed_v.locator(".v")).to_have_text("2×")
        # a number: the rows with it in their name or number stay, none is marked, and Enter sets the number typed
        speed_v.click()
        page.keyboard.type("1")
        assert pop_rows() == [["1×", "0", False, False], ["2×", "1", True, False]], pop_rows()
        page.keyboard.press("Enter")
        sent = more_calls("entries_set_value", n_val)
        assert sent == {"cmd": "entries_set_value", "ids": [speed_id], "text": "1"}, sent
        expect(speed_v.locator(".v")).to_have_text("2×")
        # a number that isn't on the list can still be typed: the list says so, and Enter sets it
        speed_v.click()
        page.keyboard.type("9")
        assert pop_rows() == [], pop_rows()
        expect(pop.locator(".pick-none")).to_have_text("No name on the list matches. A number can still be typed.")
        page.screenshot(path=f"{SHOTS}/16d_names_no_match.png")
        page.keyboard.press("Enter")
        assert more_calls("entries_set_value", n_val + 1)["text"] == "9"
        expect(speed_v.locator(".v")).to_have_text("9")
        expect(pop).to_have_count(0)
        # the arrow keys start from the name the entry has now; with none, from the top
        speed_v.click()
        assert pop_rows() == [["1×", "0", False, False], ["2×", "1", False, False], ["3×", "2", False, False]], pop_rows()
        page.keyboard.press("ArrowDown")
        assert [r[3] for r in pop_rows()] == [True, False, False], pop_rows()
        page.keyboard.press("ArrowDown")
        page.keyboard.press("ArrowDown")
        page.keyboard.press("ArrowDown")  # (stops at the last one)
        assert [r[3] for r in pop_rows()] == [False, False, True], pop_rows()
        page.keyboard.press("ArrowUp")
        assert [r[3] for r in pop_rows()] == [False, True, False], pop_rows()
        page.keyboard.press("Enter")
        assert more_calls("entries_set_number", n_num + 1)["number"] == "1"
        expect(speed_v.locator(".v")).to_have_text("2×")
        speed_v.click()
        page.keyboard.press("ArrowDown")
        assert [r[3] for r in pop_rows()] == [False, False, True], "one down from the name it has now"
        page.keyboard.press("Escape")
        # clicking away after typing sets the value, like Enter
        speed_v.click()
        page.keyboard.type("1×")
        assert pop_rows() == [["1×", "0", False, True]], pop_rows()
        row("Gold").locator("td.name").click()
        expect(pop).to_have_count(0)
        assert more_calls("entries_set_number", n_num + 2)["number"] == "0"
        expect(speed_v.locator(".v")).to_have_text("1×")
        # something that is neither a name nor a number: the back end says so, and the box stays
        speed_v.click()
        page.keyboard.type("warp")
        assert pop_rows() == [], pop_rows()
        page.keyboard.press("Enter")
        expect(page.locator(".toast.error").last).to_contain_text("isn't a number or one of the names on this entry's list")
        expect(speed_v.locator("input")).to_be_visible()
        page.keyboard.press("Escape")
        expect(pop).to_have_count(0)
        expect(speed_v.locator(".v")).to_have_text("1×")

        step("names for values: a name that is cut off shows all of it, with its number, when you point at it")
        long_speed = "Three times as fast as the party walks on a road in fine weather"
        from_outside("long => { const M = window.__MOCK; const e = M.table.entries.find(e => e.entry.name === 'Travel speed'); e.entry = Object.assign({}, e.entry, { values: { 0: '1×', 1: '2×', 2: long } }); e.value = '2'; M.extRev++; }", long_speed)
        expect(speed_v.locator(".v")).to_have_text(long_speed)
        page.mouse.move(5, 5)
        assert cut_off(speed_v)
        speed_v.hover()
        expect(tip).to_be_visible()
        assert tip.evaluate("e => e.textContent") == long_speed + "\nThe number is 2.", tip.evaluate("e => e.textContent")
        assert not speed_v.get_attribute("title")
        page.screenshot(path=f"{SHOTS}/16e_names_cut_off.png")
        page.mouse.move(5, 5)
        expect(tip).to_have_count(0)
        expect(speed_v).to_have_attribute("title", "The number is 2. Click to change")
        # the list is as wide as it needs to be, inside the window, and a long name is all there in its hint
        speed_v.click()
        expect(pop).to_be_visible()
        assert inside(pop.bounding_box()), pop.bounding_box()
        expect(pop_row(long_speed)).to_have_attribute("title", re.compile(re.escape(long_speed)))
        page.keyboard.press("Escape")
        from_outside("names => { const M = window.__MOCK; const e = M.table.entries.find(e => e.entry.name === 'Travel speed'); e.entry = Object.assign({}, e.entry, { values: names }); e.value = '1'; M.extRev++; }", SPEEDS)
        expect(speed_v.locator(".v")).to_have_text("2×")

        step("names for values: a list with a name of its own can be used by several entries")
        n_lists, n_upd = n_calls("table_set_list"), n_calls("entry_update")
        row("Travel speed").locator("td.name").dblclick()
        expect(vn_note).to_contain_text("Give the list a name to use it for other entries too")
        vn_list.fill("Speeds")
        expect(vn_note).to_have_text("Other entries can use this list by the name Speeds.")
        page.click(".modal button:has-text('Save changes')")
        expect(page.locator(".modal")).to_have_count(0)
        # the list goes to the table under its name, and the entry only names it
        sent = more_calls("table_set_list", n_lists)
        assert sent == {"cmd": "table_set_list", "name": "Speeds", "values": SPEEDS}, sent
        upd = more_calls("entry_update", n_upd)["entry"]
        assert upd["list"] == "Speeds" and upd["values"] == {}, upd
        expect(speed_v.locator(".v")).to_have_text("2×")
        # a second entry: choosing the list's name shows what the list holds
        page.click("#btn-entry-add")
        page.locator(".modal .ed-grid label.field.wide input").first.fill("Fight speed")
        page.fill(".modal input[placeholder^='e.g. Game.exe']", "CrimsonDesert.exe+0x7008")
        assert page.eval_on_selector_all(".modal datalist#vn-lists option", "els => els.map(e => e.value)") == ["Speeds"]
        expect(vn_rows).to_have_count(0)
        vn_list.fill("Speeds")
        assert vn_shown() == [["0", "1×"], ["1", "2×"], ["2", "3×"]], vn_shown()
        expect(vn_note).to_have_text("1 other entry uses the list Speeds. A change to it here changes it there too.")
        page.screenshot(path=f"{SHOTS}/16f_names_shared.png")
        n_lists = n_calls("table_set_list")
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".modal")).to_have_count(0)
        added = calls(page, "entry_add")[-1]["entry"]
        assert added["list"] == "Speeds" and added["values"] == {}, added
        page.wait_for_timeout(150)
        assert n_calls("table_set_list") == n_lists, "a list that wasn't changed isn't sent again"
        fight_v = vcell_of("Fight speed")
        game_sets("Fight speed", "2")
        expect(fight_v.locator(".v")).to_have_text("3×")
        # a change to the list in one entry's editor changes it for the other entry too
        row("Fight speed").locator("td.name").dblclick()
        expect(vn_list).to_have_value("Speeds")
        vn_rows.nth(2).locator("input.vn-name").fill("Fast")
        page.click(".modal button:has-text('Save changes')")
        expect(page.locator(".modal")).to_have_count(0)
        assert more_calls("table_set_list", n_lists)["values"] == {"0": "1×", "1": "2×", "2": "Fast"}
        expect(fight_v.locator(".v")).to_have_text("Fast")
        game_sets("Travel speed", "2")
        expect(speed_v.locator(".v")).to_have_text("Fast")
        # both selected: a name picked for one goes to both
        row("Travel speed").locator("td.name").click()
        row("Fight speed").locator("td.name").click(modifiers=["Control"])
        n_num = n_calls("entries_set_number")
        fight_v.click()
        expect(pop).to_be_visible()
        pop_row("1×").click()
        sent = more_calls("entries_set_number", n_num)
        assert sorted(sent["ids"]) == sorted([speed_id, id_of("Fight speed")]) and sent["number"] == "0", sent
        expect(speed_v.locator(".v")).to_have_text("1×")
        expect(fight_v.locator(".v")).to_have_text("1×")
        # the Set value dialog takes a name too, and offers the names
        row("Fight speed").locator("td.name").click()
        page.click("#btn-entry-set")
        expect(page.locator(".modal h3")).to_have_text("Set value")
        expect(page.locator(".modal input")).to_have_attribute("placeholder", "new value, or a name from its list")
        assert page.eval_on_selector_all(".modal datalist option", "els => els.map(e => e.value)") == ["1×", "2×", "Fast"]
        page.locator(".modal input").fill("2×")
        page.locator(".modal input").press("Enter")
        expect(page.locator(".modal")).to_have_count(0)
        expect(fight_v.locator(".v")).to_have_text("2×")
        expect(speed_v.locator(".v")).to_have_text("1×")
        # without the list's name, the names are the entry's own again; the list stays for the other entry
        n_lists, n_upd = n_calls("table_set_list"), n_calls("entry_update")
        row("Fight speed").locator("td.name").dblclick()
        vn_list.fill("")
        assert vn_shown() == [["0", "1×"], ["1", "2×"], ["2", "Fast"]], "the rows stay when the name is taken out"
        page.click(".modal button:has-text('Save changes')")
        expect(page.locator(".modal")).to_have_count(0)
        upd = more_calls("entry_update", n_upd)["entry"]
        assert upd["list"] is None and upd["values"] == {"0": "1×", "1": "2×", "2": "Fast"}, upd
        assert n_calls("table_set_list") == n_lists
        # with every row taken away, the entry has numbers only
        row("Fight speed").locator("td.name").dblclick()
        for _ in range(3):
            vn_rows.first.locator("button[title='Remove']").click()
        page.click(".modal button:has-text('Save changes')")
        expect(page.locator(".modal")).to_have_count(0)
        upd = more_calls("entry_update", n_upd + 1)["entry"]
        assert upd["list"] is None and upd["values"] == {}, upd
        expect(fight_v.locator(".v")).to_have_text("1")
        expect(fight_v).not_to_have_class(re.compile(r"\bhas-names\b"))
        fight_v.click()
        expect(fight_v.locator("input")).to_be_visible()
        expect(pop).to_have_count(0)  # no names, no list
        page.keyboard.press("Escape")

        step("names for values: a list of thousands of names stays quick, and typing finds a name in it")
        from_outside("() => { const M = window.__MOCK; const names = {}; for (let i = 0; i < 6000; i++) names[i] = 'Item ' + i + (i === 4132 ? ' Iron sword' : ''); M.table.lists = [{ name: 'Items', values: names }]; const e = M.table.entries.find(e => e.entry.name === 'Fight speed'); e.entry = Object.assign({}, e.entry, { list: 'Items', values: {} }); e.value = '5000'; M.extRev++; }")
        expect(fight_v.locator(".v")).to_have_text("Item 5000")
        fight_v.click()
        expect(pop).to_be_visible()
        drawn = page.locator(".val-pop .pick-row").count()
        assert 3 <= drawn <= 40, f"{drawn} rows are in the page for a list of 6,000"
        # it opens where the name the entry has now is
        expect(pop_row("Item 5000")).to_be_visible()
        expect(pop_row("Item 5000")).to_have_class(re.compile(r"\bcurrent\b"))
        page.keyboard.type("iron sw")
        assert pop_rows() == [["Item 4132 Iron sword", "4132", False, True]], pop_rows()
        page.screenshot(path=f"{SHOTS}/16g_names_thousands.png")
        n_num = n_calls("entries_set_number")
        page.keyboard.press("Enter")
        assert more_calls("entries_set_number", n_num)["number"] == "4132"
        expect(fight_v.locator(".v")).to_have_text("Item 4132 Iron sword")
        # a number typed is found by the numbers too, and is still set as a number
        fight_v.click()
        page.keyboard.type("5999")
        assert pop_rows() == [["Item 5999", "5999", False, False]], pop_rows()
        page.keyboard.press("Escape")

        # the two entries go again, so the table is as the steps that follow expect it
        row("Travel speed").locator("td.name").click()
        row("Fight speed").locator("td.name").click(modifiers=["Control"])
        page.click("#btn-entry-del")
        page.click(".modal button:has-text('Delete')")
        expect(rows).to_have_count(n_rows_before)

        # ---- a multiplier: the game keeps 500 gold as 50000000, and the table shows and takes 500
        mult = page.locator(".modal #ed-multiplier")
        mult_help = page.locator(".modal #ed-multiplier-help")
        ed_hex = page.locator(".modal label.check:has-text('Show as hex') input")
        pv = page.locator(".modal .preview")
        gold_was = page.evaluate("window.__MOCK.gold")

        step("multiplier: the entry editor has a box for it, for numbers only, and the preview shows the game's number")
        page.evaluate("window.__MOCK.gold = 51273941")
        page.click("#btn-entry-add")
        page.locator(".modal .ed-grid label.field.wide input").first.fill("Treasury")
        page.fill(".modal input[placeholder^='e.g. Game.exe']", "CrimsonDesert.exe+0x7100")
        vt = page.locator(".modal label.field:has-text('Value type') select")
        vt.select_option("i64")
        expect(mult).to_have_value("")
        expect(mult_help).to_contain_text("keeps 500 as 50000000")
        expect(mult_help).not_to_contain_text("converted")
        expect(pv).to_contain_text("value: 51273941")
        expect(pv).not_to_contain_text("in memory")
        ed_hex.check()
        mult.fill("100000")
        expect(pv).to_contain_text("value: 512.73941  (51273941 in memory)")
        # hex is a way to show the number in memory, and the table shows the game's
        expect(ed_hex).to_be_disabled()
        expect(ed_hex).not_to_be_checked()
        # what was typed for the entry before isn't converted, and the editor says so
        expect(mult_help).to_contain_text("aren't converted")
        page.screenshot(path=f"{SHOTS}/17a_multiplier_editor.png")
        vt.select_option("string")
        expect(mult).to_be_hidden()
        expect(mult_help).to_be_hidden()
        vt.select_option("i64")
        expect(mult).to_be_visible()
        # what can't be one is said, and the editor stays
        n_adds = n_calls("entry_add")
        for wrong, said in (("0", "a number above 0"), ("-5", "a number above 0"), ("many", "a number above 0"), ("1234567890.123456", "at most 15 digits"), ("1e-16", "at most 15 digits"), ("1,000", "without commas between the thousands")):
            mult.fill(wrong)
            page.click(".modal button:has-text('Add to table')")
            expect(page.locator(".toast").last).to_contain_text(said)
            expect(page.locator(".modal")).to_be_visible()
        assert n_calls("entry_add") == n_adds
        expect(pv).to_contain_text("The multiplier has to be")
        # (what is left in the box doesn't count for text, which has no such box)
        vt.select_option("string")
        expect(pv).to_contain_text("value: ")
        vt.select_option("i64")
        expect(pv).to_contain_text("The multiplier has to be")
        # 1 changes nothing: that is no multiplier
        mult.fill("1")
        expect(ed_hex).to_be_enabled()
        mult.fill(" 100000 ")
        page.click(".modal button:has-text('Add to table')")
        expect(page.locator(".modal")).to_have_count(0)
        added = calls(page, "entry_add")[-1]["entry"]
        assert added["multiplier"] == 100000 and added["hex"] is False, added
        row("Treasury").locator("td.name").dblclick()
        expect(page.locator(".modal h3")).to_have_text("Edit entry")
        expect(mult).to_have_value("100000")
        mult.fill("0,01")
        page.click(".modal button:has-text('Save changes')")
        expect(page.locator(".modal")).to_have_count(0)
        assert calls(page, "entry_update")[-1]["entry"]["multiplier"] == 0.01, calls(page, "entry_update")[-1]
        row("Treasury").locator("td.name").dblclick()
        expect(mult).to_have_value("0.01")
        mult.fill("")
        page.click(".modal button:has-text('Save changes')")
        expect(page.locator(".modal")).to_have_count(0)
        assert calls(page, "entry_update")[-1]["entry"]["multiplier"] is None, calls(page, "entry_update")[-1]

        step("multiplier: the table shows and takes the game's number, and its hint says what is in memory")
        from_outside("() => { const M = window.__MOCK; const e = M.table.entries.find(e => e.entry.name === 'Treasury'); e.entry = Object.assign({}, e.entry, { multiplier: 100000 }); e.value = '50000000'; M.extRev++; }")
        gold_v = vcell_of("Treasury")
        in_memory = lambda: page.evaluate("window.__MOCK.table.entries.find(e => e.entry.name === 'Treasury').value")
        expect(gold_v.locator(".v")).to_have_text("500")
        expect(gold_v).to_have_attribute("title", "In memory: 50000000. Click to change")
        # the Type column says the multiplier too, whole at this window's size, and what it means
        kind = row("Treasury").locator("td.type")
        expect(kind).to_have_text("8 bytes ± ×100000")
        assert not cut_off(kind)
        expect(kind).to_have_attribute("title", "8-byte whole number, can be negative\nThe game keeps 100000 times the number it shows. The table shows the game's number.")
        expect(row("Gold").locator("td.type")).to_have_attribute("title", "4-byte whole number (most common)")
        page.screenshot(path=f"{SHOTS}/17b_multiplier_table.png")
        n_val = n_calls("entries_set_value")
        gold_v.click()
        expect(gold_v.locator("input")).to_have_value("500")
        page.keyboard.type("12.5")
        page.keyboard.press("Enter")
        assert more_calls("entries_set_value", n_val)["text"] == "12.5"
        expect(gold_v.locator(".v")).to_have_text("12.5")
        expect(gold_v).to_have_attribute("title", "In memory: 1250000. Click to change")
        assert in_memory() == "1250000", in_memory()
        # with a name for the number, the hint has all three
        page.mouse.move(5, 5)
        long_name = "As rich as anybody in the whole of the realm has ever been before"
        from_outside("long => { const M = window.__MOCK; const e = M.table.entries.find(e => e.entry.name === 'Treasury'); e.entry = Object.assign({}, e.entry, { values: { 0: 'Nothing', 500: long } }); e.value = '50000000'; M.extRev++; }", long_name)
        expect(gold_v.locator(".v")).to_have_text(long_name)
        expect(gold_v).to_have_attribute("title", "The number is 500. (In memory: 50000000). Click to change")
        gold_v.hover()
        expect(tip).to_be_visible()
        assert tip.evaluate("e => e.textContent") == long_name + "\nThe number is 500. (In memory: 50000000)", tip.evaluate("e => e.textContent")
        page.mouse.move(5, 5)
        expect(tip).to_have_count(0)
        n_num = n_calls("entries_set_number")
        gold_v.click()
        pop_row("Nothing").click()
        assert more_calls("entries_set_number", n_num)["number"] == "0"
        expect(gold_v.locator(".v")).to_have_text("Nothing")
        # a number that is cut off: the box with all of it says what is in memory too
        from_outside("() => { const M = window.__MOCK; const e = M.table.entries.find(e => e.entry.name === 'Treasury'); e.entry = Object.assign({}, e.entry, { type: 'f64', multiplier: 3, values: {} }); e.value = '100000000000000000000'; M.extRev++; }")
        expect(gold_v.locator(".v")).to_have_text("33333333333333300000")
        drag("val", -150)  # (as narrow as it goes)
        assert cut_off(gold_v)
        gold_v.hover()
        expect(tip).to_be_visible()
        assert tip.evaluate("e => e.textContent") == "33333333333333300000\nIn memory: 100000000000000000000", tip.evaluate("e => e.textContent")
        page.mouse.move(5, 5)
        expect(tip).to_have_count(0)
        grip("val").dblclick()  # (its usual width again)

        step("multiplier: the right-click menu gives it to several entries at once, and takes it away")
        from_outside("() => { const M = window.__MOCK; const e = M.table.entries.find(e => e.entry.name === 'Treasury'); e.entry = Object.assign({}, e.entry, { type: 'i64', multiplier: 100000 }); e.value = '50000000'; M.table.entries.push({ id: M.nextId++, entry: { name: 'Tax', type: 'i64', address: '20000' }, frozen: false, value: '2500000' }); M.extRev++; }")
        tax_v = vcell_of("Tax")
        expect(tax_v.locator(".v")).to_have_text("2500000")
        expect(tax_v).to_have_attribute("title", "Click to change")
        both = [id_of("Treasury"), id_of("Tax")]
        def menu_of_both():
            row("Treasury").locator("td.name").click()
            row("Tax").locator("td.name").click(modifiers=["Control"])
            row("Tax").locator("td.name").click(button="right")
        menu_of_both()
        for label, hint in (("Show as hex", "An entry with a multiplier can't be shown as hex"), ("Link as copies", "Only entries with the same multiplier can be linked")):
            expect(menu_item(label)).to_have_class(re.compile("disabled"))
            expect(menu_item(label)).to_have_attribute("title", hint)
        menu_item("Multiplier…").click()
        expect(page.locator(".modal h3")).to_have_text("Multiplier")
        box_in = page.locator(".modal input")
        # theirs are different: the box says so, and OK with nothing typed changes neither
        expect(box_in).to_have_value("")
        expect(box_in).to_have_attribute("placeholder", "they have different ones")
        expect(page.locator(".modal .help")).to_contain_text("Type 1 for no multiplier.")
        page.screenshot(path=f"{SHOTS}/17c_multiplier_dialog.png")
        n_patch = n_calls("entries_patch")
        page.click(".modal button:has-text('OK')")
        expect(page.locator(".modal")).to_have_count(0)
        page.wait_for_timeout(150)
        assert n_calls("entries_patch") == n_patch
        expect(gold_v.locator(".v")).to_have_text("500")
        menu_of_both()
        menu_item("Multiplier…").click()
        box_in.fill("100000")
        box_in.press("Enter")
        expect(tax_v.locator(".v")).to_have_text("25")
        sent = calls(page, "entries_patch")[-1]
        assert sent["patch"] == {"multiplier": "100000"} and sorted(sent["ids"]) == sorted(both), sent
        menu_of_both()
        expect(menu_item("Link as copies")).not_to_have_class(re.compile("disabled"))
        menu_item("Multiplier…").click()
        expect(box_in).to_have_value("100000")
        # one that can't be is said, and changes nothing
        box_in.fill("0")
        page.click(".modal button:has-text('OK')")
        expect(page.locator(".toast").last).to_contain_text("a number above 0")
        expect(tax_v.locator(".v")).to_have_text("25")
        # Cancel does nothing; an empty box takes the multiplier away
        menu_of_both()
        n_patch = n_calls("entries_patch")
        menu_item("Multiplier…").click()
        box_in.fill("")
        page.click(".modal button:has-text('Cancel')")
        expect(page.locator(".modal")).to_have_count(0)
        assert n_calls("entries_patch") == n_patch
        menu_of_both()
        menu_item("Multiplier…").click()
        box_in.fill("")
        page.click(".modal button:has-text('OK')")
        expect(tax_v.locator(".v")).to_have_text("2500000")
        expect(gold_v.locator(".v")).to_have_text("50000000")
        assert calls(page, "entries_patch")[-1]["patch"] == {"multiplier": ""}, calls(page, "entries_patch")[-1]
        # text has none
        from_outside("() => { const M = window.__MOCK; const e = M.table.entries.find(e => e.entry.name === 'Tax'); e.entry = Object.assign({}, e.entry, { type: 'string', length: 8 }); M.extRev++; }")
        menu_of_both()
        expect(menu_item("Multiplier…")).to_have_class(re.compile("disabled"))
        expect(menu_item("Multiplier…")).to_have_attribute("title", "Only numbers can have a multiplier")
        page.keyboard.press("Escape")

        # the two entries go again, and the fake game has its gold back
        page.evaluate("gold => { window.__MOCK.gold = gold; }", gold_was)
        page.click("#btn-entry-del")
        page.click(".modal button:has-text('Delete')")
        expect(rows).to_have_count(n_rows_before)

        step("an entry that can't be read is grey: neither its value nor its Freeze box can be clicked, until the game has it again")
        def game_lacks(*names):
            # the fake game doesn't have these right now; wait until the window knows
            page.evaluate("names => { const M = window.__MOCK; M.gone = M.table.entries.filter(e => names.includes(e.entry.name)).map(e => e.id); }", list(names))
            for name in names:
                expect(row(name)).to_have_class(re.compile(r"\bgone\b"))
            expect(page.locator("#entry-table tr.gone")).to_have_count(len(names))
        freeze_of = lambda name: row(name).locator("td.c-frz input")
        colour = lambda loc: loc.evaluate("e => getComputedStyle(e).color")
        writes = lambda: (n_calls("entries_set_value"), n_calls("entries_set_number"), n_calls("entries_freeze"))
        frozen_before = page.evaluate("window.__MOCK.table.entries.filter(e => e.frozen).map(e => e.entry.name)")
        assert sorted(frozen_before) == ["Athletics", "Stealth"], frozen_before
        page.evaluate("document.querySelector('#toasts').replaceChildren()")
        game_lacks("Dexterity")
        dex = row("Dexterity")
        expect(dex.locator("td.val .v")).to_have_text("??")
        for cell in ("td.name", "td.val .v", "td.type"):
            assert colour(dex.locator(cell)) != colour(row("Damage taken").locator(cell)), cell
        expect(dex.locator("td.val")).to_have_attribute("title", re.compile(r"^The game may not have this right now\. It can't be changed or frozen until it can be read again\.\nCouldn't read memory at 0x0$"))
        assert dex.locator("td.val").evaluate("e => getComputedStyle(e).cursor") == "default"
        expect(freeze_of("Dexterity")).to_be_disabled()
        expect(freeze_of("Damage taken")).to_be_enabled()
        page.screenshot(path=f"{SHOTS}/17d_gone.png")
        # a click on the value selects the row, as a click beside it does, and opens no box
        before = writes()
        dex.locator("td.val").click()
        expect(dex).to_have_class(re.compile(r"\bsel\b"))
        expect(page.locator("#entry-table td.val input")).to_have_count(0)
        # the keys and the button say why nothing happens
        for act in (lambda: page.keyboard.press("Space"), lambda: page.keyboard.press("Enter"), lambda: page.click("#btn-entry-set")):
            act()
            expect(page.locator(".toast").last).to_contain_text("can't be read right now")
            expect(page.locator(".modal")).to_have_count(0)
            page.evaluate("document.querySelector('#toasts').replaceChildren()")
        dex.locator("td.name").click(button="right")
        for label in ("Set value…", "Freeze", "Restore previous value"):
            expect(menu_item(label)).to_have_class(re.compile("disabled"))
            expect(menu_item(label)).to_have_attribute("title", "can't be read right now")
        for label in ("Edit…", "Duplicate", "Move up", "Delete"):
            expect(menu_item(label)).not_to_have_class(re.compile("disabled"))
        page.keyboard.press("Escape")
        assert writes() == before, "nothing was sent to the back end"
        # a redraw of the table keeps it grey from the first moment
        assert page.evaluate("""() => { document.querySelector('#entry-table tr.group[data-group="Skills"] td.gname').click();
            const is = !![...document.querySelectorAll('#entry-table tr.gone')].find(tr => tr.textContent.includes('Dexterity') && tr.querySelector('input').disabled);
            document.querySelector('#entry-table tr.group[data-group="Skills"] td.gname').click(); return is; }""")
        # the game has it again: everything works as before, with nothing to click first
        game_lacks()
        expect(freeze_of("Dexterity")).to_be_enabled()
        expect(dex.locator("td.val .v")).not_to_have_text("??")
        assert colour(dex.locator("td.name")) == colour(row("Damage taken").locator("td.name"))
        expect(dex.locator("td.val")).to_have_attribute("title", re.compile("Click to change"))
        dex.locator("td.val").click()
        expect(dex.locator("td.val input")).to_be_focused()
        page.keyboard.press("Escape")

        step("a freeze can be taken off an entry that can't be read, and a group's tick box goes by the entries that can")
        game_lacks("Stealth")
        expect(freeze_of("Stealth")).to_be_checked()
        expect(freeze_of("Stealth")).to_be_enabled()
        expect(box("Skills")).to_be_checked()
        freeze_of("Stealth").click()
        expect(freeze_of("Stealth")).not_to_be_checked()
        expect(freeze_of("Stealth")).to_be_disabled()
        last_freeze = lambda: {k: v for k, v in calls(page, "entries_freeze")[-1].items() if k != "cmd"}
        assert last_freeze() == {"ids": [id_of("Stealth")], "on": False}, last_freeze()
        # all that can be read in the group is frozen: ticked, so one click lets go of it
        expect(box("Skills")).to_be_checked()
        box("Skills").click()
        expect(freeze_of("Athletics")).not_to_be_checked()
        expect(box("Skills")).not_to_be_checked()
        page.evaluate("document.querySelector('#toasts').replaceChildren()")
        box("Skills").click()
        expect(freeze_of("Athletics")).to_be_checked()
        assert last_freeze() == {"ids": [id_of("Athletics")], "on": True}, last_freeze()
        expect(page.locator(".toast").last).to_have_text(re.compile("^1 entry can't be read right now and was left alone"))
        page.wait_for_timeout(400)  # (a look at the values later, the left out one still isn't frozen)
        expect(freeze_of("Stealth")).not_to_be_checked()
        expect(box("Skills")).to_be_checked()
        heading("Skills").locator("td.gname").click(button="right")
        expect(menu_item("Unfreeze all in group")).to_be_visible()
        menu_item("Unfreeze all in group").click()
        expect(freeze_of("Athletics")).not_to_be_checked()
        # nothing in the group can be read: nothing to tick, here and in its menu
        game_lacks("Athletics", "Stealth")
        expect(box("Skills")).to_be_disabled()
        expect(box("Party")).to_be_enabled()
        heading("Skills").locator("td.gname").click(button="right")
        for label in ("Freeze all in group", "Set value for all in group…"):
            expect(menu_item(label)).to_have_class(re.compile("disabled"))
            expect(menu_item(label)).to_have_attribute("title", "None of these can be read right now")
        page.keyboard.press("Escape")
        game_lacks()
        expect(box("Skills")).to_be_enabled()
        box("Skills").click()
        expect(freeze_of("Athletics")).to_be_checked()
        expect(freeze_of("Stealth")).to_be_checked()

        step("several entries changed or frozen at once: the ones that can't be read are left out, and that is said")
        was = page.evaluate("window.__MOCK.table.entries.map(e => [e.id, e.value])")
        dmg, dxt = id_of("Damage taken"), id_of("Dexterity")
        game_lacks("Dexterity")
        page.evaluate("document.querySelector('#toasts').replaceChildren()")
        row("Damage taken").locator("td.name").click()
        dex.locator("td.name").click(modifiers=["Control"])
        LEFT = "1 entry can't be read right now and was left alone"
        row("Damage taken").locator("td.val").click()
        expect(dex.locator("td.val")).not_to_have_class(re.compile("multi-target"))
        page.keyboard.type("77")
        page.keyboard.press("Enter")
        expect(vcell_of("Damage taken").locator(".v")).to_have_text("77")
        sent = calls(page, "entries_set_value")[-1]
        assert sent["ids"] == [dmg] and sent["text"] == "77", sent
        expect(page.locator(".toast").last).to_contain_text(f"Changed 1 entry in memory. {LEFT}")
        page.evaluate("document.querySelector('#toasts').replaceChildren()")
        # Set value… says it before anything is written
        page.click("#btn-entry-set")
        expect(page.locator(".modal")).to_contain_text('New value for "Damage taken":')
        expect(page.locator(".modal .help")).to_have_text("1 entry can't be read right now and is left alone.")
        page.locator(".modal input").fill("78")
        page.locator(".modal input").press("Enter")
        expect(vcell_of("Damage taken").locator(".v")).to_have_text("78")
        assert calls(page, "entries_set_value")[-1]["ids"] == [dmg]
        # the Freeze box of one of them, and Space
        page.evaluate("document.querySelector('#toasts').replaceChildren()")
        freeze_of("Damage taken").click()
        expect(page.locator(".toast").last).to_contain_text(LEFT)
        expect(freeze_of("Damage taken")).to_be_checked()
        assert last_freeze() == {"ids": [dmg], "on": True}, last_freeze()
        expect(freeze_of("Dexterity")).not_to_be_checked()
        row("Damage taken").locator("td.name").click()
        dex.locator("td.name").click(modifiers=["Control"])
        page.keyboard.press("Space")  # (all that can be frozen is, so this lets go)
        expect(freeze_of("Damage taken")).not_to_be_checked()
        assert last_freeze()["on"] is False, last_freeze()
        # an entry that goes away while its value is typed: the back end says so, and nothing is changed
        game_lacks()
        page.evaluate("document.querySelector('#toasts').replaceChildren()")
        dex.locator("td.name").click()
        dex.locator("td.val").click()
        page.keyboard.type("5")
        page.evaluate("id => { window.__MOCK.gone = [id]; }", dxt)
        page.keyboard.press("Enter")
        expect(page.locator(".toast.error").last).to_contain_text("Dexterity: it can't be read right now, so it wasn't changed.")
        page.keyboard.press("Escape")
        expect(dex).to_have_class(re.compile(r"\bgone\b"))
        game_lacks()
        page.evaluate("was => { for (const [id, value] of was) window.__MOCK.table.entries.find(e => e.id === id).value = value; document.querySelector('#toasts').replaceChildren(); }", was)

        step("close with unsaved changes")
        page.click(".tab[data-tab=table]")
        page.locator("#entry-table tbody tr[data-id]").first.locator("td.name").click()
        page.click("#btn-entry-down")
        expect(page.locator("#dirty-dot")).to_be_visible()
        page.evaluate("window.__MOCK_EMIT('close-requested')")
        expect(page.locator(".modal h3")).to_have_text("Save before closing?")
        expect(page.locator(".modal .close-list li")).to_have_count(2)
        expect(page.locator(".modal .close-list")).to_contain_text("pointer scan results")
        page.screenshot(path=f"{SHOTS}/12d_close.png")
        page.click(".modal button:has-text('Save and close')")
        wait_js(page, "window.__MOCK.quit === true")
        assert calls(page, "pointer_save"), "pointer results not saved on close"
        expect(page.locator("#dirty-dot")).to_be_hidden()

        step("memory viewer in a small window")
        page.set_viewport_size({"width": 1000, "height": 620})
        page.click(".tab[data-tab=mem]")
        page.select_option("#mem-mode", "bytes")
        expect(page.locator("#mem-table thead th.b")).to_have_count(16)
        page.wait_for_timeout(300)
        page.screenshot(path=f"{SHOTS}/13a_small_memory.png")
        overflow = page.evaluate("document.documentElement.scrollWidth > window.innerWidth || document.documentElement.scrollHeight > window.innerHeight")
        assert not overflow, "page overflows at minimum size (memory tab)"
        wrap = page.locator("#mem-wrap").bounding_box()
        table = page.locator("#mem-table").bounding_box()
        assert table["height"] <= wrap["height"] + 1, (table, wrap)
        page.set_viewport_size({"width": 1280, "height": 800})
        page.click(".tab[data-tab=table]")

        step("detach")
        page.click("#btn-detach")
        expect(page.locator("#proc-label")).to_have_text("Choose a program…")
        page.wait_for_timeout(500)
        expect(page.locator("#entry-table tbody tr[data-id]").first.locator("td.val")).to_have_text("—")

        step("with no program chosen nothing is frozen, and a group's tick box doesn't freeze")
        expect(box("Skills")).not_to_be_checked()  # it was frozen before detaching
        expect(page.locator("#entry-table tbody tr.frozen[data-id]")).to_have_count(0)
        expect(page.locator("#entry-table td.c-frz input:checked")).to_have_count(0)
        n_fz = n_calls("entries_freeze")
        box("Skills").click()
        expect(page.locator(".toast").last).to_contain_text("Choose a program first")
        expect(box("Skills")).not_to_be_checked()
        page.wait_for_timeout(250)
        assert n_calls("entries_freeze") == n_fz, "nothing was sent to the back end"
        # the same from the group's menu, as before
        heading("Skills").click(button="right")
        expect(menu_item("Freeze all in group")).to_have_class(re.compile("disabled"))
        page.keyboard.press("Escape")

        step("small window layout")
        page.set_viewport_size({"width": 1000, "height": 620})
        page.wait_for_timeout(300)
        page.screenshot(path=f"{SHOTS}/13_small.png")
        overflow = page.evaluate("document.documentElement.scrollWidth > window.innerWidth || document.documentElement.scrollHeight > window.innerHeight")
        assert not overflow, "page overflows at minimum size"
        # the tabs fit on one line, and every column of the table still has room; Notes takes what is left
        tabs = page.eval_on_selector_all("nav.tabs .tab", "els => els.map(e => { const r = e.getBoundingClientRect(); return [Math.round(r.top), Math.round(r.right)]; })")
        assert len({t[0] for t in tabs}) == 1 and tabs[-1][1] <= 1000, tabs
        def columns_fit(names, need):
            # the columns in view are these, each has the room it needs, no heading is cut off,
            # and neither the table nor the page scrolls sideways
            cols = page.eval_on_selector_all("#entry-table thead th", "els => els.filter(e => e.getBoundingClientRect().width > 0).map(e => [e.textContent.trim(), Math.round(e.getBoundingClientRect().width)])")
            assert [c[0] for c in cols] == names, cols
            assert all(w >= need[n] for n, w in cols), cols
            cut = page.eval_on_selector_all("#entry-table thead th", "els => els.filter(e => e.getBoundingClientRect().width > 0 && e.scrollWidth > e.clientWidth).map(e => e.textContent.trim())")
            assert not cut, f"headings cut off at the minimum size: {cut}"
            sc = wrap_scroll()
            assert sc[0] <= sc[1], f"the table doesn't scroll sideways at the minimum size: {sc}"
            assert not page.evaluate("document.documentElement.scrollWidth > window.innerWidth"), "the page doesn't scroll sideways"
            assert not rows_fill_the_table(), rows_fill_the_table()
        def fold_all_in_its_heading():
            # the arrow that folds every group is shown, inside the Name heading, before the word
            b, t = fa.bounding_box(), th("name").bounding_box()
            return b is not None and t["x"] <= b["x"] and b["x"] + b["width"] <= t["x"] + t["width"] and b["width"] >= 10
        # the usual columns: Name and Value have room to read what is in them
        usual_room = {"Freeze": 56, "Name": 155, "Type": 70, "Value": 140, "Notes": 165}
        columns_fit(USUAL_COLS, usual_room)
        assert fold_all_in_its_heading(), (fa.bounding_box(), th("name").bounding_box())
        # the buttons above the table, the Columns button among them, are inside the window
        buttons = page.eval_on_selector_all("#tab-table .toolbar .btn", "els => els.map(e => { const r = e.getBoundingClientRect(); return [e.id, Math.round(r.left), Math.round(r.right)]; })")
        assert "btn-columns" in [b[0] for b in buttons] and all(b[1] >= 380 and b[2] <= 1000 for b in buttons), buttons
        # the list of columns fits in the small window too
        page.click("#btn-columns")
        assert inside(page.locator(".ctx-menu").bounding_box(), 1000, 620), page.locator(".ctx-menu").bounding_box()
        page.keyboard.press("Escape")
        # every column switched on: they still all fit, as they did when the table always had them
        choose_columns("Address", "Hotkeys")
        columns_fit(ALL_COLS, {"Freeze": 56, "Name": 116, "Value": 78, "Type": 70, "Address": 144, "Hotkeys": 78, "Notes": 56})
        assert fold_all_in_its_heading(), (fa.bounding_box(), th("name").bounding_box())
        assert row("Stealth").locator("td.type").evaluate("e => e.scrollWidth <= e.clientWidth"), "\"4 bytes\" fits in the Type column"
        page.screenshot(path=f"{SHOTS}/13c_small_every_column.png")
        choose_columns(reset=True)
        columns_fit(USUAL_COLS, usual_room)
        # a long note's box widens as far as it has to, and stays inside the smaller window
        row("Athletics").locator("td.notes").hover()
        expect(tip).to_contain_text("word318")
        whole = tip.evaluate("e => ({ cut: e.scrollHeight > e.clientHeight + 1 || e.scrollWidth > e.clientWidth + 1 })")
        assert not whole["cut"] and inside(tip.bounding_box(), 1000, 620), (whole, tip.bounding_box())
        page.screenshot(path=f"{SHOTS}/13b_small_note_tip.png")
        page.mouse.move(5, 5)
        expect(tip).to_have_count(0)

        step("CaelBit remembers the columns, their order and their widths when it is started again")
        page.set_viewport_size({"width": 1280, "height": 800})
        choose_columns("Freeze", "Type", "Address")
        grab("addr")
        over("name", 0.1)
        page.mouse.up()
        addr_first = ["Freeze", "Address", "Name", "Type", "Value", "Hotkeys", "Notes"]
        assert col_heads() == ["Address", "Name", "Value", "Notes"], col_heads()
        drag("val", 55)
        kept = {c: col_w(c) for c in ("name", "val", "addr")}
        columns_saved(["Address", "Name", "Value", "Notes"], {"value": round(kept["val"])}, order=addr_first)
        # (the fake back end keeps the settings where a page that is loaded again finds them)
        page.reload()
        expect(page.locator("#proc-label")).to_have_text("Choose a program…")
        expect(page.locator("#entry-empty")).to_be_visible()
        wait_js(page, "document.querySelectorAll('#entry-table thead th').length > 0 && JSON.stringify([...document.querySelectorAll('#entry-table thead th')].filter(e => e.getBoundingClientRect().width > 0).map(e => e.textContent.trim())) === JSON.stringify(['Address', 'Name', 'Value', 'Notes'])")
        assert col_heads() == ["Address", "Name", "Value", "Notes"], col_heads()
        for c in ("name", "val", "addr"):
            assert abs(col_w(c) - kept[c]) <= 1, (c, col_w(c), kept[c])
        page.click("#btn-columns")
        assert col_list() == want_list(["Address", "Name", "Value", "Notes"], False, order=addr_first), col_list()
        page.keyboard.press("Escape")
        page.screenshot(path=f"{SHOTS}/16_columns_remembered.png")
        # a settings file changed by hand: names that aren't columns are left out, Name is shown
        # whatever the file says, and widths are brought into range
        page.evaluate("localStorage.setItem('caelbit-mock-settings-columns', JSON.stringify({ shown: ['value', 'bogus', 7, 'type'], widths: { value: 5, name: 99999, bogus: 300, type: 'wide' } }))")
        page.reload()
        expect(page.locator("#proc-label")).to_have_text("Choose a program…")
        wait_js(page, "document.querySelectorAll('#entry-table thead th').length > 0 && JSON.stringify([...document.querySelectorAll('#entry-table thead th')].filter(e => e.getBoundingClientRect().width > 0).map(e => e.textContent.trim())) === JSON.stringify(['Name', 'Type', 'Value'])")
        assert col_heads() == ["Name", "Type", "Value"], col_heads()
        assert col_w("type") >= 70 and col_w("name") == 2000, (col_w("type"), col_w("name"))
        # ...and the way back is still one click
        page.click("#btn-columns")
        menu_item(RESET).click()
        page.keyboard.press("Escape")
        assert col_heads() == USUAL_COLS, col_heads()
        columns_saved(USUAL_COLS)

        # ================================================================================
        # One-file tables, choosing a table's extensions, and a table's version (0.11.0).
        # The page was just loaded again, so this is a CaelBit that was started afresh: no
        # program, an empty table, the usual settings, and nothing chosen for any table yet.
        of_on = lambda: page.evaluate("window.__MOCK.exts.map(x => x.enabled)")
        of_kept = lambda: page.evaluate("JSON.stringify(window.__MOCK.settings.table_extensions)")
        of_ask = page.locator(".modal")
        # the rows of the question: [name, ticked, greyed out, the line after the name]
        of_rows = lambda: page.eval_on_selector_all(".modal .ext-ask-row", "els => els.map(e => [e.querySelector('b').textContent, e.querySelector('input').checked, e.querySelector('input').disabled, (e.querySelector('.about') || e.querySelector('.path')).textContent])")
        of_cards = page.locator(".ext-card")
        of_first_val = page.locator("#entry-table tbody tr[data-id]").first.locator("td.val")
        of_saves = lambda: calls(page, "table_save")
        def of_open(which):
            page.evaluate(f"window.__MOCK.openFile = {json.dumps(which)}")
            click_file_menu(page, "#menu-file-open")
        def of_quiet():
            # nothing is asked: give a question the time it would need to come up
            page.wait_for_timeout(400)
            expect(page.locator(".modal")).to_have_count(0)
        ZIP3 = "D:\\Downloads\\crimson-1.04-v3.zip"
        ZIP4 = "D:\\Downloads\\crimson-1.04-v4.zip"
        DOCS = "D:\\Tables\\CaelBit\\"

        step("opening a table comes first: Open… is in front of New, and an empty table has a button for it")
        file_items = page.eval_on_selector_all("#toolbar .tb-group:first-child button", "els => els.filter(e => e.getBoundingClientRect().width > 0).map(e => e.id)")
        assert file_items[:5] == ["btn-menu-file", "btn-menu-edit", "btn-menu-view", "btn-menu-commands", "btn-menu-about"], file_items
        page.click("#btn-menu-file")
        f_order = page.eval_on_selector_all("#popover-root .cael-menu-popover button[role='menuitem']", "els => els.map(e => e.id)")
        assert f_order[:5] == ["menu-file-new", "menu-file-open", "menu-file-save", "menu-file-saveas-toml", "menu-file-saveas-zip"], f_order
        page.keyboard.press("Escape")
        big_open = page.locator("#entry-empty button")
        expect(big_open).to_have_count(1)
        expect(big_open).to_have_text("Open a table…")
        for w, h in ((1000, 620), (1280, 800)):
            page.set_viewport_size({"width": w, "height": h})
            # all of it can be seen without scrolling, and nothing lies on top of it
            assert big_open.evaluate("e => { const r = e.getBoundingClientRect(); return [[r.left + 2, r.top + 2], [r.right - 2, r.bottom - 2]].every(([x, y]) => document.elementFromPoint(x, y) === e); }"), (w, h)
        page.screenshot(path=f"{SHOTS}/17_empty_table.png")
        big_open.click()
        expect(page.locator("#table-name")).to_have_text("Crimson Desert")
        expect(page.locator("#entry-empty")).to_be_hidden()
        # (a CaelBit that was started afresh again, for the steps below)
        page.reload()
        expect(page.locator("#proc-label")).to_have_text("Choose a program…")
        expect(page.locator("#entry-empty")).to_be_visible()

        step("a one-file table opens from Open…, and the question lists its extensions with a tick box each")
        page.click("#btn-proc")
        page.fill(".modal input[type=text]", "crim")
        expect(page.locator(".proc-item")).to_have_count(1)
        page.keyboard.press("Enter")
        expect(page.locator("#proc-label")).to_contain_text("CrimsonDesert.exe")
        of_open("packed")
        expect(of_ask.locator("h3")).to_have_text("Turn on this table's extensions?")
        expect(of_ask.locator(".modal-body p").first).to_have_text('"Crimson Desert 1.04" (v3) comes with 3 extensions:')
        assert of_rows() == [
            ["Crimson", True, True, "Finds the game's values. The table needs this one."],
            ["Healing", True, False, "Heals the party and can keep their health from dropping."],
            ["Negative effects", True, False, "Takes fear, paralysis and the like off the party."],
        ], of_rows()
        expect(of_ask.locator(".ext-ask-kept")).to_have_count(0)
        # pointing at a row says where its script is: its name inside, and the file it is in
        assert of_ask.locator(".ext-ask-row").nth(1).get_attribute("title") == "crimson-1.04-healing.rhai in " + ZIP3
        # (this table has a readme, which the question offers at the left: see the step after this one)
        assert of_ask.locator(".modal-foot button").all_text_contents() == ["Table readme", "Not now", "Turn on"]
        expect(of_ask.locator(".warnbox")).to_contain_text("small script")
        expect(of_ask.locator("label.check", has=page.locator("#ext-always"))).to_contain_text("Always turn extensions on when I open a table")
        assert of_on() == [False, False, False], "nothing is on before the answer"
        # every line fits in the dialog without being cut off, and the lines start under each other
        cut = page.eval_on_selector_all(".modal .ext-ask-row .about", "els => els.filter(e => e.scrollWidth > e.clientWidth + 1).length")
        assert cut == 0, cut
        lefts = page.eval_on_selector_all(".modal .ext-ask-row .about", "els => els.map(e => Math.round(e.getBoundingClientRect().left))")
        assert len(set(lefts)) == 1 and len(lefts) == 3, lefts
        box = page.locator(".modal").bounding_box()
        rights = page.eval_on_selector_all(".modal .ext-ask-row .about", "els => els.map(e => Math.round(e.getBoundingClientRect().right))")
        assert all(r <= box["x"] + box["width"] for r in rights), (rights, box)
        step("readmes: the question offers the readme of the table and of each extension that has one, to read before anything is turned on")
        modals = page.locator(".modal")
        top = modals.last
        ask_links = of_ask.locator(".ext-ask-row .ext-ask-readme")
        # Crimson has none; Healing and Negative effects have one each
        assert page.eval_on_selector_all(".modal .ext-ask-row", "els => els.map(e => !!e.querySelector('.ext-ask-readme'))") == [False, True, True]
        assert ask_links.all_text_contents() == ["Readme", "Readme"]
        ask_links.nth(0).click()
        # the readme opens over the question, which stays as it is underneath
        expect(modals).to_have_count(2)
        expect(top.locator(":scope > h3")).to_have_text("Readme: Healing")
        expect(top.locator(".readme h1")).to_have_text("Healing")
        assert calls(page, "readme") == [{"cmd": "readme", "index": 1}], calls(page, "readme")
        page.screenshot(path=f"{SHOTS}/17a1_readme_over_question.png")
        # Esc closes the readme and only the readme
        page.keyboard.press("Escape")
        expect(modals).to_have_count(1)
        expect(of_ask.locator("h3")).to_have_text("Turn on this table's extensions?")
        # reading it ticked or unticked nothing, and turned nothing on
        assert [r[1] for r in of_rows()] == [True, True, True], of_rows()
        assert of_on() == [False, False, False] and not calls(page, "ext_answer")
        # the table's own readme, from the button at the left; a click outside it closes it, and only it
        of_ask.locator(".modal-foot button:has-text('Table readme')").click()
        expect(modals).to_have_count(2)
        expect(top.locator(":scope > h3")).to_have_text("Readme: Crimson Desert 1.04")
        expect(top.locator(".readme ol > li")).to_have_count(2)
        page.mouse.click(8, 8)
        expect(modals).to_have_count(1)
        expect(of_ask.locator("h3")).to_have_text("Turn on this table's extensions?")
        top.locator(".modal-foot button:has-text('Table readme')").click()
        expect(modals).to_have_count(2)
        top.locator(".modal-foot button:has-text('Close')").click()
        expect(modals).to_have_count(1)
        assert of_on() == [False, False, False] and not calls(page, "ext_answer")

        # the one the table needs can't be unticked; the third one is left out
        of_ask.locator(".ext-ask-row").nth(0).locator("b").click(force=True)
        assert of_rows()[0][1] is True
        of_ask.locator(".ext-ask-row input").nth(2).uncheck()
        page.screenshot(path=f"{SHOTS}/17a_one_file_question.png")
        page.click(".modal button:has-text('Turn on')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.calls.some(c => c.cmd === 'ext_answer')")
        assert calls(page, "ext_answer") == [{"cmd": "ext_answer", "on": [0, 1], "always": False}], calls(page, "ext_answer")
        expect(page.locator(".toast.ok").last).to_contain_text("Turned on 2 extensions: Crimson, Healing.")
        assert of_on() == [True, True, False]
        expect(page.locator("#tab-ext-n")).to_have_text("2/3")
        assert page.evaluate("window.__MOCK.settings.extensions_on_open") == "ask", "the setting is as it was"
        # the Log says which file was opened, and which version of the table it is
        wait_js(page, "[...document.querySelectorAll('#log-list .log-line .x')].some(e => e.textContent.includes('crimson-1.04-v3.zip, version 3 (2 entries)'))")
        # the entry that starts from a name the first extension gives has its value
        expect(of_first_val).to_have_text("734551")

        step("the table's version is shown after its name")
        expect(page.locator("#table-name")).to_have_text("Crimson Desert 1.04")
        expect(page.locator("#table-version")).to_be_visible()
        expect(page.locator("#table-version")).to_have_text("· v3")
        assert page.title() == "CaelBit - Crimson Desert 1.04 · v3", page.title()
        page.screenshot(path=f"{SHOTS}/17b_one_file_table.png")

        step("readmes: a table that has one has a Readme button next to its name, which shows it in a window of CaelBit's own")
        modals = page.locator(".modal")
        rd = page.locator(".modal .readme")
        tr_btn = page.locator("#btn-table-readme")
        expect(tr_btn).to_be_visible()
        expect(tr_btn).to_have_text("Readme")
        # it sits right after the table's name and version, in the toolbar right group
        order = page.eval_on_selector_all("#toolbar .tb-group:last-child button", "els => els.filter(e => e.getBoundingClientRect().width > 0).map(e => e.id)")
        assert order[:2] == ["btn-table-info", "btn-table-readme"], order
        n_readme = len(calls(page, "readme"))
        tr_btn.click()
        expect(modals).to_have_count(1)
        expect(page.locator(".modal > h3")).to_have_text("Readme: Crimson Desert 1.04")
        expect(page.locator(".modal .readme-file")).to_have_text("crimson-1.04.md")
        assert calls(page, "readme")[n_readme:] == [{"cmd": "readme", "index": None}], calls(page, "readme")[n_readme:]
        expect(rd.locator("h1")).to_have_text("Crimson Desert 1.04")
        assert rd.locator("p").first.inner_text() == "Start the game and load a save, then open this table."
        assert rd.locator("ol > li").all_inner_texts() == ["Turn Crimson on: it finds the game.", "Change a value in the Table tab."]
        assert rd.locator("ol > li strong").all_inner_texts() == ["Crimson", "Table"]
        assert page.locator(".modal .modal-foot button").all_text_contents() == ["Close"]
        page.screenshot(path=f"{SHOTS}/17b1_table_readme.png")
        # The keyboard is in the readme's window, on Close: Enter closes it. (Left on the Readme
        # button underneath, Enter would open a second copy on top of the first.)
        wait_js(page, "document.activeElement && document.activeElement.closest('.modal') && document.activeElement.textContent === 'Close'")
        n_readme = len(calls(page, "readme"))
        page.keyboard.press("Enter")
        expect(modals).to_have_count(0)
        page.wait_for_timeout(200)
        expect(modals).to_have_count(0)
        assert len(calls(page, "readme")) == n_readme, "no second readme was asked for"
        # showing it changed nothing: no unsaved change, the same extensions on
        expect(page.locator("#dirty-dot")).to_be_hidden()
        assert of_on() == [True, True, False]
        # the same from the right-click menu of the table's empty part
        page.click(".tab[data-tab=table]")
        page.locator("#tab-table .tbl-wrap").click(button="right", position={"x": 600, "y": 580})
        expect(menu_item("Readme")).not_to_have_class(re.compile("disabled"))
        menu_item("Readme").click()
        expect(page.locator(".modal > h3")).to_have_text("Readme: Crimson Desert 1.04")
        page.keyboard.press("Escape")
        expect(modals).to_have_count(0)

        step("readmes: an extension that has one has a Readme button on its card; one that has none doesn't")
        page.click(".tab[data-tab=ext]")
        expect(of_cards).to_have_count(3)
        assert page.eval_on_selector_all(".ext-card", "els => els.map(e => !!e.querySelector('.ext-readme'))") == [False, True, True]
        # it is the first of the card's buttons, before Turn on, Reload and Remove
        assert of_cards.nth(1).locator(".ext-head button").all_text_contents() == ["Readme", "Turn off", "Reload", "Remove"]
        assert of_cards.nth(0).locator(".ext-head button").all_text_contents() == ["Turn off", "Reload", "Remove"]
        # also for one that is off: a readme is there to be read before turning something on
        assert of_cards.nth(2).locator(".ext-head button").all_text_contents() == ["Readme", "Turn on", "Reload", "Remove"]
        of_cards.nth(1).locator(".ext-readme").click()
        expect(page.locator(".modal > h3")).to_have_text("Readme: Healing")
        expect(page.locator(".modal .readme-file")).to_have_text("docs/healing.md")

        step("readmes: headings, lists, bold, italic, code, quotes and lines are drawn; everything else stays text")
        # headings, three sizes of them, each bigger than the text
        assert rd.locator("h1, h2, h3").all_inner_texts() == ["Healing", "Before you use it", "Party can't lose health"]
        size = lambda css: rd.locator(css).first.evaluate("e => parseFloat(getComputedStyle(e).fontSize)")
        assert size("h1") > size("h2") > size("h3") > size("p"), (size("h1"), size("h2"), size("h3"), size("p"))
        # a heading of the readme is not dressed as the window's title, which is a heading of that size too:
        # it starts where the text starts, and has the text's colour
        look = lambda css: page.locator(css).first.evaluate("e => [getComputedStyle(e).paddingLeft, getComputedStyle(e).color, Math.round(e.getBoundingClientRect().left)]")
        title, h3, para = look(".modal > h3"), look(".modal .readme h3"), look(".modal .readme > p")
        assert h3[0] == "0px" and h3[2] == para[2], (h3, para)
        assert h3[1] == para[1] and h3[1] != title[1], (title, h3, para)
        # bold and italic
        first = rd.locator("p").first
        assert first.inner_text() == "A button that heals the party, and a switch that stops its health from dropping."
        assert first.locator("strong").inner_text() == "button" and first.locator("em").inner_text() == "switch"
        assert int(first.locator("strong").evaluate("e => getComputedStyle(e).fontWeight")) >= 600
        assert first.locator("em").evaluate("e => getComputedStyle(e).fontStyle") == "italic"
        # a list with bullets, and a numbered list inside its second item
        outer = rd.locator(":scope > ul")
        expect(outer.locator(":scope > li")).to_have_count(2)
        assert outer.evaluate("e => getComputedStyle(e).listStyleType") == "disc"
        inner = outer.locator(":scope > li").nth(1).locator("ol")
        assert inner.locator("li").all_inner_texts() == ["Open the Extensions tab.", "Turn it on."]
        assert inner.evaluate("e => getComputedStyle(e).listStyleType") == "decimal"
        assert inner.locator("li").first.bounding_box()["x"] > outer.locator(":scope > li").first.bounding_box()["x"], "the list inside sits further in"
        # code in a line, and a line that ends where its author ended it
        line = rd.locator("p", has=page.locator("code"))
        assert line.locator("code").inner_text() == "Damage taken"
        assert "mono" in line.locator("code").evaluate("e => getComputedStyle(e).fontFamily").lower() or "consolas" in line.locator("code").evaluate("e => getComputedStyle(e).fontFamily").lower()
        expect(line.locator("br")).to_have_count(1)
        # a quote, a block of code that keeps its lines and spaces, and a line across
        expect(rd.locator("blockquote p")).to_have_text("Save the game before you try it.")
        assert rd.locator("pre").evaluate("e => e.textContent") == "heal_party()\n  // two spaces in"
        assert rd.locator("pre").evaluate("e => getComputedStyle(e).whiteSpace") in ("pre", "pre-wrap")
        expect(rd.locator("hr")).to_have_count(1)
        # a picture and HTML are the text their author typed: nothing of them became part of the page
        texts_p = rd.locator(":scope > p").all_inner_texts()
        assert "![a picture](https://example.com/shot.png) and <b>HTML</b> stay as they are written." in texts_p, texts_p
        assert '<script>alert("no")</script>' in texts_p, texts_p
        expect(rd.locator("img, script, b, a, iframe, object, embed, link, style, form, input")).to_have_count(0)
        # the text can be selected, to copy it
        assert rd.evaluate("e => getComputedStyle(e).userSelect") == "text"
        # the window is inside CaelBit's, and a readme that is longer than it scrolls inside it
        box = page.locator(".modal").bounding_box()
        assert box["x"] >= 0 and box["y"] >= 0 and box["x"] + box["width"] <= 1280 and box["y"] + box["height"] <= 800, box
        assert page.locator(".modal .modal-body").evaluate("e => getComputedStyle(e).overflowY") == "auto"
        page.screenshot(path=f"{SHOTS}/17b2_extension_readme.png")

        step("readmes: a link shows its text and its address, and opens nothing; Copy address copies it")
        ADDRESS = "https://example.com/crimson/damage?a=1&b=2"
        link = rd.locator(".rd-link")
        expect(link).to_have_count(1)
        expect(link.locator(".rd-link-text")).to_have_text("the game's wiki")
        expect(link.locator(".rd-addr")).to_have_text(ADDRESS)
        expect(link.locator("button.rd-copy")).to_have_text("Copy address")
        # nothing in it is a link the window could follow: clicking the text does nothing at all
        was_url = page.url
        n_pages = len(context.pages)
        link.locator(".rd-link-text").click()
        link.locator(".rd-addr").click()
        page.wait_for_timeout(200)
        assert page.url == was_url and len(context.pages) == n_pages
        expect(modals).to_have_count(1)
        link.locator("button.rd-copy").click()
        wait_js(page, f"navigator.clipboard.readText().then(t => t === {json.dumps(ADDRESS)})")
        expect(page.locator(".toast.ok").last).to_contain_text("Copied Address")
        expect(modals).to_have_count(1)  # the readme stays open
        # showing the readme asked for nothing from anywhere but CaelBit's own pages
        away = [u for u in asked_for if not u.startswith(f"http://127.0.0.1:{port}/")]
        assert not away, away
        page.keyboard.press("Escape")
        expect(modals).to_have_count(0)

        step("readmes: a readme the table lists that isn't there says so; the card's menu has Readme too")
        of_cards.nth(2).locator(".ext-readme").click()
        expect(page.locator(".modal > h3")).to_have_text("Readme: Negative effects")
        expect(page.locator(".modal .readme-file")).to_have_text("docs/effects.md")
        expect(page.locator(".modal .readme-problem")).to_contain_text('The table lists the readme "docs/effects.md", but that file isn\'t in the table\'s file.')
        expect(rd).to_have_count(0)
        page.screenshot(path=f"{SHOTS}/17b3_readme_missing.png")
        page.click(".modal button:has-text('Close')")
        expect(modals).to_have_count(0)
        # a right-click on a card: Readme, greyed out with a reason where there is none
        of_cards.nth(0).locator(".ext-head .name").click(button="right")
        expect(menu_item("Readme")).to_have_class(re.compile("disabled"))
        expect(menu_item("Readme")).to_have_attribute("title", "This extension has no readme")
        page.keyboard.press("Escape")
        of_cards.nth(1).locator(".ext-head .name").click(button="right")
        expect(menu_item("Readme")).not_to_have_class(re.compile("disabled"))
        menu_item("Readme").click()
        expect(page.locator(".modal > h3")).to_have_text("Readme: Healing")
        page.keyboard.press("Escape")
        expect(modals).to_have_count(0)
        page.click(".tab[data-tab=table]")

        step("readmes: a piece the window doesn't know is left out, text is never read as HTML, and an empty readme says so")
        # (the real back end sends none of this; the window must not be broken by anything it is sent)
        page.evaluate("""window.__MOCK.readmeOverride = { problem: null, blocks: [
            { kind: 'heading', level: 9, spans: [{ kind: 'text', text: '<img src=x onerror="window.__hit = 1"> a heading' }] },
            { kind: 'marquee', text: 'not a kind of piece' },
            { kind: 'para', spans: [{ kind: 'text', text: 'kept ' }, { kind: 'blink', text: 'dropped' }, { kind: 'link', spans: [{ kind: 'text', text: 'no address' }] },
              { kind: 'text', text: ' and ' }, { kind: 'link', spans: [{ kind: 'text', text: 'javascript:alert(1)' }], address: 'javascript:alert(1)' }] },
            { kind: 'list', ordered: true, start: 'seven', items: [[{ kind: 'para', spans: [{ kind: 'text', text: 'one' }] }], 'not an item'] },
            { kind: 'list', ordered: true, start: 0, items: [[{ kind: 'para', spans: [{ kind: 'text', text: 'zero' }] }]] },
            { kind: 'list', ordered: true, start: 7, items: [[{ kind: 'para', spans: [{ kind: 'text', text: 'seven' }] }]] },
            { kind: 'para' }, null, 'text', { kind: 'quote' }, { kind: 'code' },
        ] }""")
        page.click("#btn-table-readme")
        expect(page.locator(".modal > h3")).to_have_text("Readme: Crimson Desert 1.04")
        # what looks like HTML is text, in a heading of the smallest size there is
        assert rd.locator("h6").inner_text() == '<img src=x onerror="window.__hit = 1"> a heading'
        expect(rd.locator("img, a, script, marquee, blink")).to_have_count(0)
        page.wait_for_timeout(150)
        assert page.evaluate("window.__hit === undefined")
        p = rd.locator(":scope > p").first
        assert p.inner_text().startswith("kept no address and javascript:alert(1)"), p.inner_text()
        # a link without an address is its text; one whose text is its address shows the address once
        expect(p.locator(".rd-link")).to_have_count(2)
        expect(p.locator(".rd-link").nth(0).locator("button")).to_have_count(0)
        expect(p.locator(".rd-link").nth(1).locator(".rd-link-text")).to_have_count(0)
        expect(p.locator(".rd-link").nth(1).locator(".rd-addr")).to_have_text("javascript:alert(1)")
        # a numbered list counts from the number it was given (0 is a number too); one that was
        # given something else counts from 1
        assert page.eval_on_selector_all(".modal .readme > ol", "els => els.map(e => e.getAttribute('start'))") == ["1", "0", "7"]
        expect(rd.locator("ol").first.locator(":scope > li")).to_have_count(2)
        page.keyboard.press("Escape")
        expect(modals).to_have_count(0)
        # a readme with nothing in it
        page.evaluate("window.__MOCK.readmeOverride = { problem: null, blocks: [] }")
        page.click("#btn-table-readme")
        expect(page.locator(".modal .readme-empty")).to_have_text("This readme has nothing in it.")
        expect(rd).to_have_count(0)
        page.keyboard.press("Escape")
        page.evaluate("window.__MOCK.readmeOverride = null")
        expect(modals).to_have_count(0)

        step("what was chosen is remembered: opening the table again asks nothing, and the same two are on")
        of_open("packed")
        expect(page.locator(".toast.ok").last).to_contain_text("Turned on 2 extensions: Crimson, Healing.")
        expect(page.locator("#toasts")).to_contain_text('Opened "Crimson Desert 1.04", version 3 (2 entries)')
        of_quiet()
        assert len(calls(page, "ext_answer")) == 1 and of_on() == [True, True, False]

        step("the next version of the table, in a file of another name, asks only about the script that changed")
        of_open("packed4")
        expect(of_ask.locator("h3")).to_have_text("Turn on this table's extension?")
        expect(of_ask.locator(".modal-body p").first).to_have_text('"Crimson Desert 1.04" (v4) comes with 3 extensions. One of them is new or has changed:')
        assert of_rows() == [["Healing", True, False, "Heals the party and can keep their health from dropping. Its script has changed since you turned it on."]], of_rows()
        expect(of_ask.locator(".ext-ask-kept")).to_have_text("The others stay as you left them: Crimson (On), Negative effects (Off).")
        assert of_on() == [False, False, False], "nothing is on before the answer, so they come on in the table's order"
        expect(page.locator("#table-version")).to_have_text("· v4")
        page.screenshot(path=f"{SHOTS}/17c_changed_script_question.png")
        # Not now: the others come back as they were all the same, and the question comes again next time
        page.click(".modal button:has-text('Not now')")
        wait_js(page, "window.__MOCK.calls.filter(c => c.cmd === 'ext_answer').length === 2")
        assert calls(page, "ext_answer")[-1] == {"cmd": "ext_answer", "on": None, "always": False}, calls(page, "ext_answer")[-1]
        expect(page.locator(".toast.ok").last).to_contain_text('Turned on "Crimson".')
        assert of_on() == [True, False, False]
        of_open("packed4")
        expect(of_ask.locator("h3")).to_have_text("Turn on this table's extension?")
        assert [r[0] for r in of_rows()] == ["Healing"], of_rows()
        page.click(".modal button:has-text('Turn on')")
        wait_js(page, "window.__MOCK.calls.filter(c => c.cmd === 'ext_answer').length === 3")
        assert calls(page, "ext_answer")[-1] == {"cmd": "ext_answer", "on": [1], "always": False}, calls(page, "ext_answer")[-1]
        expect(page.locator(".toast.ok").last).to_contain_text("Turned on 2 extensions: Crimson, Healing.")
        assert of_on() == [True, True, False]
        # that settled it
        of_open("packed4")
        expect(page.locator(".toast.ok").last).to_contain_text("Turned on 2 extensions")
        of_quiet()
        assert len(calls(page, "ext_answer")) == 3

        step("the Extensions tab shows each extension by its name, with the table's line about it; the switch is remembered, Reload is not")
        page.click(".tab[data-tab=ext]")
        expect(of_cards).to_have_count(3)
        assert page.locator(".ext-card .ext-head .name").all_text_contents() == ["Crimson", "Healing", "Negative effects"]
        expect(of_cards.nth(0).locator(".ext-about")).to_have_text("Finds the game's values. The table needs this one.")
        expect(of_cards.nth(1).locator(".ext-about")).to_have_text("Heals the party and can keep their health from dropping.")
        # where a script in a one-file table is: its name inside, and the file
        expect(of_cards.nth(0).locator(".ext-head .path")).to_have_text("crimson-1.04.rhai in " + ZIP4)
        page.screenshot(path=f"{SHOTS}/17d_one_file_extensions.png")
        # Remove says what is true here: the script is inside the table's file, and has no file
        # of its own that would stay
        assert "taken out of it the next time you save" in of_cards.nth(2).locator("button:has-text('Remove')").get_attribute("title")
        of_cards.nth(2).locator("button:has-text('Remove')").click()
        expect(page.locator(".modal h3")).to_have_text("Remove extension")
        expect(page.locator(".modal-body")).to_have_text('Remove "Negative effects" from this table? Its script is inside the table' + "'s file, and is taken out of that file the next time you save.")
        page.click(".modal button:has-text('Cancel')")
        expect(of_cards).to_have_count(3)
        # Reload reads the script again. It is not the switch, and changes nothing that is remembered.
        kept = of_kept()
        n = len(calls(page, "ext_enable"))
        reload_extension(page, of_cards.nth(1))
        assert calls(page, "ext_reload")[-1] == {"cmd": "ext_reload", "index": 1}, calls(page, "ext_reload")
        assert len(calls(page, "ext_enable")) == n, "Reload has a call of its own"
        assert of_kept() == kept and of_on() == [True, True, False]
        # the same from the card's right-click menu
        of_cards.nth(1).locator(".ext-head .name").click(button="right")
        menu_item("Reload").click()
        wait_js(page, "window.__MOCK.calls.filter(c => c.cmd === 'ext_reload').length === 2")
        assert len(calls(page, "ext_enable")) == n and of_kept() == kept
        # the switch is a choice: Healing is turned off here, and is still off when the table is opened again
        of_cards.nth(1).locator("button:has-text('Turn off')").click()
        expect(of_cards.nth(1).locator(".pill")).to_have_text("Off")
        assert of_kept() != kept
        page.click(".tab[data-tab=table]")
        of_open("packed4")
        expect(page.locator(".toast.ok").last).to_contain_text('Turned on "Crimson".')
        of_quiet()
        assert of_on() == [True, False, False]

        step("with an extension turned off, an entry that starts from a name it gave shows no value")
        expect(of_first_val).to_have_text("734551")
        page.click(".tab[data-tab=ext]")
        # (the one the table needs can be turned off here: the user stays in charge)
        of_cards.nth(0).locator("button:has-text('Turn off')").click()
        expect(of_cards.nth(0).locator(".pill")).to_have_text("Off")
        expect(of_cards.nth(0).locator(".ext-about")).to_contain_text("The table needs this one.")
        page.click(".tab[data-tab=table]")
        expect(of_first_val).to_have_text("??")
        assert 'Unknown name "CrimsonGame"' in of_first_val.get_attribute("title"), of_first_val.get_attribute("title")
        page.screenshot(path=f"{SHOTS}/17e_name_gone.png")
        page.click(".tab[data-tab=ext]")
        of_cards.nth(0).locator("button:has-text('Turn on')").click()
        expect(of_cards.nth(0).locator(".pill.on")).to_be_visible()
        expect(page.locator(".modal")).to_have_count(0)  # it was agreed to when the table was opened
        page.click(".tab[data-tab=table]")
        expect(of_first_val).to_have_text("734551")

        step("the version is set in Table details, and stays in view when a long name is cut off")
        page.click("#btn-table-info")
        expect(page.locator("#table-info-version")).to_have_value("4")
        expect(page.locator(".modal .help").first).to_contain_text("Raise it when you hand out a changed table")
        page.screenshot(path=f"{SHOTS}/17f_table_details_version.png")
        # only a whole number from 1 up
        for odd in ("v5", "0", "1.5", "-2"):
            page.fill("#table-info-version", odd)
            page.click(".modal button:has-text('Save')")
            expect(page.locator(".toast.error").last).to_contain_text("whole number from 1 up")
            expect(page.locator(".modal h3")).to_have_text("Table details")  # still open, nothing saved
        assert not calls(page, "table_set_info")
        page.fill("#table-info-version", "5")
        page.locator(".modal input").first.fill("Crimson Desert 1.04, with a name so long that not all of it can be shown up here")
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        assert calls(page, "table_set_info")[-1]["version"] == 5, calls(page, "table_set_info")[-1]
        expect(page.locator("#table-version")).to_have_text("· v5")
        expect(page.locator("#dirty-dot")).to_be_visible()  # a change like any other
        def version_in_view():
            # the name is cut off, the version after it is whole and inside the button
            n = page.locator("#table-name").evaluate("e => e.scrollWidth > e.clientWidth")
            v = page.locator("#table-version").evaluate("e => ({ cut: e.scrollWidth > e.clientWidth, right: e.getBoundingClientRect().right, w: e.getBoundingClientRect().width })")
            b = page.locator("#btn-table-info").bounding_box()
            return n and not v["cut"] and v["w"] >= 14 and v["right"] <= b["x"] + b["width"]
        assert version_in_view(), "at the usual window size"
        page.set_viewport_size({"width": 1000, "height": 620})
        page.wait_for_timeout(200)
        assert version_in_view(), "at the smallest window size"
        assert not page.evaluate("document.documentElement.scrollWidth > window.innerWidth"), "the top bar still fits in the smallest window"
        # the table's Readme button is whole there too, and every button of the top bar is inside the window
        expect(page.locator("#btn-table-readme")).to_be_visible()
        assert page.locator("#btn-table-readme").evaluate("e => e.scrollWidth <= e.clientWidth + 1"), "its word is not cut off"
        outside = page.eval_on_selector_all("#toolbar button", "els => els.filter(e => { const r = e.getBoundingClientRect(); return r.width > 0 && (r.left < 0 || r.right > window.innerWidth + 0.5); }).map(e => e.id || e.textContent)")
        assert not outside, outside
        page.screenshot(path=f"{SHOTS}/17g_version_small_window.png")
        page.set_viewport_size({"width": 1280, "height": 800})
        # an empty box is a table without a version: nothing is shown after the name
        page.click("#btn-table-info")
        page.fill("#table-info-version", "")
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        assert calls(page, "table_set_info")[-1]["version"] is None
        expect(page.locator("#table-version")).to_be_hidden()
        assert page.title() == "● CaelBit - Crimson Desert 1.04, with a name so long that not all of it can be shown up here", page.title()
        # back to its name, at version 5
        page.click("#btn-table-info")
        page.fill("#table-info-version", "5")
        page.locator(".modal input").first.fill("Crimson Desert 1.04")
        page.click(".modal button:has-text('Save')")
        expect(page.locator("#table-version")).to_have_text("· v5")

        step("Save as… asks which kind of file first, and the name it suggests fits the kind")
        page.keyboard.press("Control+Shift+s")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Save As")
        assert page.locator(".ctx-menu .ctx-item .lb").all_text_contents() == ["Table file (.toml)…", "One file, with its extensions (.zip)…"], page.locator(".ctx-menu .ctx-item .lb").all_text_contents()
        # the menu hangs under the File menu button, inside the window
        b, m = page.locator("#btn-menu-file").bounding_box(), page.locator(".ctx-menu").bounding_box()
        assert m["y"] >= b["y"] + b["height"] and inside(m, 1280, 800), (b, m)
        page.screenshot(path=f"{SHOTS}/17h_save_as_kinds.png")
        # Esc closes it, and nothing is saved
        n = len(of_saves())
        page.keyboard.press("Escape")
        expect(page.locator(".ctx-menu")).to_have_count(0)
        page.wait_for_timeout(200)
        assert len(of_saves()) == n
        expect(page.locator("#dirty-dot")).to_be_visible()
        # as one file: via File menu
        click_file_menu(page, "#menu-file-saveas-zip")
        expect(page.locator(".toast.ok").last).to_have_text("Saved to " + DOCS + "crimson-1.04-v5.zip")
        assert of_saves()[-1] == {"cmd": "table_save", "save_as": True, "kind": "one_file"}, of_saves()[-1]
        expect(page.locator("#dirty-dot")).to_be_hidden()
        # as a table file: its own name, without the version. Ctrl+Shift+S opens the same menu.
        page.keyboard.press("Control+Shift+s")
        expect(page.locator(".ctx-menu .ctx-head")).to_have_text("Save As")
        menu_item("Table file (.toml)…").click()
        expect(page.locator(".toast.ok").last).to_have_text("Saved to " + DOCS + "crimson-1.04.toml")
        assert of_saves()[-1] == {"cmd": "table_save", "save_as": True, "kind": "table"}, of_saves()[-1]
        # the table is unpacked now: its scripts are files next to it
        page.click(".tab[data-tab=ext]")
        expect(of_cards.nth(0).locator(".ext-head .path")).to_have_text(DOCS + "crimson-1.04.rhai")
        # ...so removing one from the table leaves its file where it is, and the question says so
        assert of_cards.nth(2).locator("button:has-text('Remove')").get_attribute("title") == "Remove from this table (the file stays on disk)"
        of_cards.nth(2).locator("button:has-text('Remove')").click()
        expect(page.locator(".modal-body")).to_have_text('Remove "Negative effects" from this table? The file itself is not deleted.')
        page.click(".modal button:has-text('Cancel')")
        page.click(".tab[data-tab=table]")
        # Save on a table that has a file goes straight there: no menu, no question
        n = len(of_saves())
        page.keyboard.press("Control+s")
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'table_save').length === {n + 1}")
        assert of_saves()[-1] == {"cmd": "table_save", "save_as": False, "kind": None}, of_saves()[-1]
        expect(page.locator(".ctx-menu")).to_have_count(0)
        expect(page.locator(".toast.ok").last).to_have_text("Saved to " + DOCS + "crimson-1.04.toml")
        click_file_menu(page, "#menu-file-save")
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'table_save').length === {n + 2}")
        expect(page.locator(".ctx-menu")).to_have_count(0)
        # a table without a version is suggested under its own name
        page.click("#btn-table-info")
        page.fill("#table-info-version", "")
        page.click(".modal button:has-text('Save')")
        expect(page.locator("#table-version")).to_be_hidden()
        click_file_menu(page, "#menu-file-saveas-zip")
        expect(page.locator(".toast.ok").last).to_have_text("Saved to " + DOCS + "crimson-1.04.zip")
        # a table that was never saved: Save asks where at once, with no menu, and suggests the table's name
        click_file_menu(page, "#menu-file-new")
        expect(page.locator("#table-name")).to_have_text("Untitled table")
        expect(page.locator("#table-version")).to_be_hidden()
        expect(page.locator("#btn-table-readme")).to_be_hidden()  # a new table has no readme
        n = len(of_saves())
        click_file_menu(page, "#menu-file-save")
        expect(page.locator(".toast.ok").last).to_have_text("Saved to " + DOCS + "Untitled table.toml")
        assert of_saves()[n:] == [{"cmd": "table_save", "save_as": False, "kind": None}], of_saves()[n:]
        expect(page.locator(".ctx-menu")).to_have_count(0)

        step("with 'Turn them on', nothing is asked, and an extension that was turned off stays off")
        page.evaluate("window.__MOCK.settings.extensions_on_open = 'on'")  # as chosen in Settings
        n = len(calls(page, "ext_answer"))
        # a table nothing was ever chosen for: its extension comes on without a question
        of_open(None)
        expect(page.locator(".toast.ok").last).to_contain_text('Turned on "crimson_helpers".')
        of_quiet()
        assert of_on() == [True]
        # turned off in the Extensions tab: still off after the table is opened again
        page.click(".tab[data-tab=ext]")
        of_cards.nth(0).locator("button:has-text('Turn off')").click()
        expect(of_cards.nth(0).locator(".pill")).to_have_text("Off")
        page.click(".tab[data-tab=table]")
        page.evaluate("document.querySelector('#toasts').replaceChildren()")  # (the notices so far)
        of_open(None)
        expect(page.locator("#toasts")).to_contain_text('Opened "Crimson Desert" (5 entries)')
        of_quiet()
        assert of_on() == [False]
        assert "Turned on" not in page.locator("#toasts").inner_text(), page.locator("#toasts").inner_text()
        expect(page.locator("#tab-ext-n")).to_have_text("0/1")
        # the one-file table: the one left on comes on, the two that were turned off stay off
        of_open("packed4")
        expect(page.locator(".toast.ok").last).to_contain_text('Turned on "Crimson".')
        of_quiet()
        assert of_on() == [True, False, False]
        assert len(calls(page, "ext_answer")) == n, "nothing was asked, so nothing was answered"
        page.screenshot(path=f"{SHOTS}/17i_turn_them_on.png")

        step("a table Claude opens is shown as a newly opened one, and its extensions follow")
        page.evaluate("document.querySelector('#toasts').replaceChildren()")
        n = len(calls(page, "ext_answer"))
        page.evaluate("window.__MOCK.openFile = 'party'")
        assert page.evaluate("window.__MOCK.claudeOpens()") is True
        expect(page.locator("#table-name")).to_have_text("Party")
        expect(page.locator("#toasts")).to_contain_text('Claude opened "Party" (9 entries)')
        # every group folded: its headings and the one entry in no group are all there is to see
        assert page.locator("#entry-table tbody tr[data-id]").count() == 1
        expect(page.locator("#entry-table tr.group")).to_have_count(2)
        # a group that is opened stays open when Claude changes something
        page.locator("#entry-table tr.group .gname").first.click()
        expect(page.locator("#entry-table tr.group")).to_have_count(4)
        from_outside("() => window.__MOCK.claudeDoes()")
        expect(page.locator("#entry-table tr.group")).to_have_count(4)
        expect(page.locator("#entry-table")).to_contain_text("Found by Claude")
        # a table with extensions: the window leaves the question to Claude, and follows the switches
        page.evaluate("window.__MOCK.openFile = 'packed'")
        assert page.evaluate("window.__MOCK.claudeOpens()") is True
        expect(page.locator("#table-name")).to_have_text("Crimson Desert 1.04")
        expect(page.locator("#tab-ext-n")).to_have_text("0/3")
        expect(page.locator(".modal")).to_have_count(0)
        page.evaluate("window.__MOCK.claudeSwitches(0, true)")
        expect(page.locator("#tab-ext-n")).to_have_text("1/3")
        page.screenshot(path=f"{SHOTS}/18_claude_opened_a_table.png")
        page.evaluate("window.__MOCK.claudeSwitches(0, false)")
        expect(page.locator("#tab-ext-n")).to_have_text("0/3")
        assert len(calls(page, "ext_answer")) == n
        # with a dialog open, or a value being typed, the table stays
        page.click("#btn-table-info")
        wait_js(page, "window.__MOCK.windowBusy === true")
        assert page.evaluate("window.__MOCK.claudeOpens()") is False
        page.keyboard.press("Escape")
        wait_js(page, "window.__MOCK.windowBusy === false")

        step("wave 2: categorized Preferences (Ctrl+,), sidebar keyboard nav, appearance and performance")
        page.keyboard.press("Control+,")
        expect(page.locator(".modal > h3")).to_have_text("Preferences")
        expect(page.locator(".prefs-cat[aria-current='page']")).to_have_attribute("data-cat", "appearance")
        page.locator(".prefs-cat[data-cat='appearance']").focus()
        page.keyboard.press("ArrowDown")
        expect(page.locator(".prefs-cat[aria-current='page']")).to_have_attribute("data-cat", "behavior")
        page.keyboard.press("End")
        expect(page.locator(".prefs-cat[aria-current='page']")).to_have_attribute("data-cat", "table")
        page.keyboard.press("Home")
        expect(page.locator(".prefs-cat[aria-current='page']")).to_have_attribute("data-cat", "appearance")
        expect(page.locator("#set-theme-mode")).to_be_visible()
        expect(page.locator("#set-color-theme")).to_be_visible()
        expect(page.locator("#set-boost-contrast")).to_be_visible()
        page.click("#set-theme-mode button[data-theme-mode='dark']")
        expect(page.locator("#set-theme-mode button[data-theme-mode='dark']")).to_have_attribute("aria-pressed", "true")
        page.click(".prefs-cat[data-cat='performance']")
        expect(page.locator("#set-backdrop-blur")).to_have_value("off")
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "document.documentElement.dataset.theme === 'dark'")
        expect(page.locator("#sr-announcer")).to_have_text("Preferences saved.")

        step("wave 2: About modal via toolbar About button")
        page.click("#btn-menu-about")
        expect(page.locator(".modal > h3")).to_have_text("About CaelBit")
        expect(page.locator("img.about-icon")).to_have_attribute("src", "icon-128.png")
        expect(page.locator(".about-name")).to_have_text("CaelBit")
        expect(page.locator(".about-ver")).to_have_text("v0.20.0")
        expect(page.locator("#btn-check-updates")).to_have_class(re.compile(r"\bprimary\b"))
        expect(page.locator("#btn-about-repo")).to_have_attribute("title", "https://github.com/cael-apps/caelbit")
        expect(page.locator(".about-credits")).to_have_text("MIT License · Fonts: Atkinson Hyperlegible (SIL OFL 1.1)")
        page.click("#btn-about-repo")
        expect(page.locator(".modal").last.locator("> h3")).to_have_text("Open External Link")
        expect(page.locator(".modal").last.locator(".modal-detail")).to_contain_text("https://github.com/cael-apps/caelbit")
        page.locator(".modal").last.locator("button:has-text('Copy Link')").click()
        wait_js(page, "navigator.clipboard.readText().then(t => t === 'https://github.com/cael-apps/caelbit')")
        page.click("#btn-about-repo")
        n_ext = len(calls(page, "open_external_url"))
        page.locator(".modal").last.locator("button:has-text('Open in Browser')").click()
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'open_external_url' && c.url === 'https://github.com/cael-apps/caelbit').length === {n_ext + 1}")
        page.click("#link-about-license")
        expect(page.locator(".modal").last.locator("> h3")).to_have_text("Open External Link")
        expect(page.locator(".modal").last.locator(".modal-detail")).to_contain_text("https://opensource.org/license/mit")
        page.keyboard.press("Escape")
        page.keyboard.press("Escape")
        expect(page.locator(".modal")).to_have_count(0)
        expect(page.locator("#btn-menu-about")).to_be_focused()

        step("wave 2: reserved global shortcuts (Ctrl+Shift+P, F11, Ctrl+N, F6, unblocked Ctrl+F)")
        was_pin = page.locator("#btn-pin").get_attribute("aria-pressed")
        page.keyboard.press("Control+Shift+p")
        expect(page.locator("#btn-pin")).to_have_attribute("aria-pressed", "false" if was_pin == "true" else "true")
        page.keyboard.press("Control+Shift+p")
        expect(page.locator("#btn-pin")).to_have_attribute("aria-pressed", was_pin)
        n_fs = len(calls(page, "window_toggle_fullscreen"))
        page.keyboard.press("F11")
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'window_toggle_fullscreen').length === {n_fs + 1}")
        ctrl_f_blocked = page.evaluate("(() => { const ev = new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, cancelable: true, bubbles: true }); document.dispatchEvent(ev); return ev.defaultPrevented; })()")
        assert ctrl_f_blocked is False, "Ctrl+F must not be unconditionally blocked"
        page.locator("#btn-menu-file").focus()
        page.keyboard.press("F6")
        assert page.evaluate("document.querySelector('#scanner').contains(document.activeElement)")
        page.keyboard.press("F6")
        assert page.evaluate("document.querySelector('#right').contains(document.activeElement)")
        page.keyboard.press("Shift+F6")
        assert page.evaluate("document.querySelector('#scanner').contains(document.activeElement)")

        step("wave 2: dirty title prefix, BiDi neutralization, and themed error dialog")
        page.evaluate("window.__MOCK.table.dirty = true; window.__MOCK.table.name = 'Evil\\u202Etxt.exe';")
        wait_js(page, "document.title.startsWith('● CaelBit - ')")
        assert "\u202e" not in page.title(), repr(page.title())
        assert "\\u202E" in page.title(), repr(page.title())
        wait_js(page, "window.__MOCK.windowTitle.startsWith('● CaelBit - ')")
        page.evaluate("window.__MOCK.table.dirty = false; window.__MOCK.tableOpenFails = true;")
        wait_js(page, "!document.title.startsWith('● ')")
        click_file_menu(page, "#menu-file-open")
        expect(page.locator(".modal.modal-level-error")).to_be_visible()
        expect(page.locator(".modal > h3")).to_have_text("Couldn't open table")
        expect(page.locator(".modal .modal-icon")).to_be_visible()
        expect(page.locator(".modal .modal-detail")).to_contain_text("corrupted TOML syntax")
        page.click(".modal button:has-text('Copy details')")
        wait_js(page, "navigator.clipboard.readText().then(t => t.includes('corrupted TOML syntax'))")
        page.click(".modal button:has-text('Close')")
        expect(page.locator(".modal")).to_have_count(0)
        page.evaluate("window.__MOCK.tableOpenFails = false;")

        step("wave 2: WCAG 2.1 AA (modal inert/focus trap, tabs roving tabindex, target sizes, aria-labels)")
        page.locator("#btn-menu-file").focus()
        page.keyboard.press("Control+,")
        expect(page.locator(".modal")).to_have_attribute("aria-labelledby", re.compile(r"^modal-title-\d+$"))
        assert page.evaluate("document.querySelector('#app').inert === true")
        for _ in range(25):
            page.keyboard.press("Tab")
            assert page.evaluate("document.querySelector('.modal').contains(document.activeElement)")
        page.keyboard.press("Escape")
        assert page.evaluate("document.querySelector('#app').inert === false")
        expect(page.locator("#btn-menu-file")).to_be_focused()
        # tabs semantics and roving tabindex
        page.locator("#tab-btn-table").focus()
        expect(page.locator("#tab-btn-table")).to_have_attribute("aria-selected", "true")
        expect(page.locator("#tab-btn-table")).to_have_attribute("tabindex", "0")
        expect(page.locator("#tab-btn-ext")).to_have_attribute("tabindex", "-1")
        page.keyboard.press("ArrowRight")
        expect(page.locator("#tab-btn-ext")).to_have_attribute("aria-selected", "true")
        expect(page.locator("#tab-btn-ext")).to_be_focused()
        page.keyboard.press("End")
        expect(page.locator("#tab-btn-log")).to_have_attribute("aria-selected", "true")
        page.keyboard.press("Home")
        expect(page.locator("#tab-btn-table")).to_have_attribute("aria-selected", "true")
        # icon-only buttons have aria-label and >= 24x24px targets
        for sel in ("#btn-pin", "#btn-entry-refresh", "#res-prev", "#res-next", "#ptr-prev", "#ptr-next", "#btn-entry-up", "#btn-entry-down", "#mem-up", "#mem-down"):
            lbl = page.locator(sel).get_attribute("aria-label")
            assert lbl and lbl.strip(), f"missing aria-label on {sel}"
        for sel in ("#btn-pin", "#btn-entry-refresh", "#btn-menu-about"):
            box = page.locator(sel).bounding_box()
            assert box and box["width"] >= 24 and box["height"] >= 24, (sel, box)
        # stale confirmation guard
        page.keyboard.press("Control+n")
        expect(page.locator("#table-name")).to_have_text("Untitled table")
        page.evaluate("window.__MOCK.table.entries.push({ id: window.__MOCK.nextId++, entry: { name: 'Keep', type: 'u32', address: '1F2A3B4C5D0' }, frozen: false }); window.__MOCK.table.dirty = true;")
        wait_js(page, "document.title.startsWith('● ')")
        click_file_menu(page, "#menu-file-open")
        expect(page.locator(".modal > h3")).to_have_text("Unsaved changes")
        # simulate an external attach/detach change while the confirmation modal is open -> bumps S.stateToken
        page.evaluate("window.__MOCK.attached = window.__MOCK.attached ? null : { pid: 4120, name: 'CrimsonDesert.exe', bits: 64, modules: 143, engine: null };")
        page.wait_for_timeout(400)
        n_open_before = len(calls(page, "table_open"))
        page.click(".modal button:has-text('Continue without saving')")
        page.wait_for_timeout(150)
        assert len(calls(page, "table_open")) == n_open_before
        # verify Preferences modal has no duplicate IDs and reset button works
        open_prefs("table")
        expect(page.locator("#set-reset-cols")).to_be_visible()
        page.keyboard.press("Escape")

        step("wave 3: 12-theme pack + user theme & custom.css")
        page.evaluate("""
          window.__MOCK.themes.push({
            id: 'ocean-custom',
            name: 'Ocean Custom',
            is_user: true,
            css: 'html[data-theme="dark"] { --bg: #010203; --accent: #44aaee; } html[data-theme="light"] { --bg: #f8fbff; --accent: #0055aa; }'
          });
          window.__MOCK.customCss = 'body { --caelbit-custom-flag: 1; }';
        """)
        open_prefs("appearance")
        opts = page.evaluate("[...document.querySelectorAll('#set-color-theme option')].map(o => o.value)")
        assert len(opts) == 13, opts
        for tid in ("default", "catppuccin", "dracula", "github", "gruvbox", "high-contrast", "nord", "one-dark", "paper", "sepia", "solarized", "tokyo-night", "ocean-custom"):
            assert tid in opts, tid
        page.select_option("#set-color-theme", "ocean-custom")
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "document.getElementById('user-theme-css').textContent.includes('#010203')")
        wait_js(page, "document.getElementById('user-custom-css').textContent.includes('--caelbit-custom-flag')")
        assert page.locator("#theme-css").get_attribute("href") == "themes/default.css"

        step("wave 3: Ctrl+K Command Palette (>, @, #, keyboard nav, focus restore)")
        page.locator("#btn-proc").focus()
        page.keyboard.press("Control+k")
        expect(page.locator(".modal > h3")).to_have_text("Command Palette")
        expect(page.locator("#palette-input")).to_be_focused()
        # > command: switch to Log tab
        page.fill("#palette-input", "> Log tab")
        expect(page.locator(".palette-item").first).to_contain_text("Switch to Log tab")
        page.keyboard.press("Enter")
        expect(page.locator(".modal")).to_have_count(0)
        expect(page.locator("#tab-btn-log")).to_have_attribute("aria-selected", "true")
        # @ theme: switch to Nord
        page.keyboard.press("Control+k")
        page.fill("#palette-input", "@nord")
        expect(page.locator(".palette-item").first).to_contain_text("Nord")
        page.keyboard.press("Enter")
        wait_js(page, "document.getElementById('theme-css').getAttribute('href') === 'themes/nord.css'")
        wait_js(page, "document.getElementById('user-theme-css').textContent === ''")
        # # entry: jump expands group and selects entry
        expected_entries = page.evaluate("(() => { window.__MOCK.table.entries.push({ id: window.__MOCK.nextId++, entry: { name: 'Palette Target', type: 'u32', address: '1F2A3B4C5D0', group: 'Outer / Inner' }, frozen: false }); window.__MOCK.extRev++; return window.__MOCK.table.entries.length; })()")
        wait_js(page, f"Number(document.getElementById('tab-table-n').textContent || '0') === {expected_entries}")
        page.keyboard.press("Control+k")
        page.fill("#palette-input", "# Palette Target")
        expect(page.locator(".palette-item").first).to_contain_text("Palette Target")
        page.keyboard.press("ArrowDown")
        page.keyboard.press("Home")
        page.keyboard.press("Enter")
        expect(page.locator("#tab-btn-table")).to_have_attribute("aria-selected", "true")
        expect(page.locator("#entry-table tbody tr.sel")).to_contain_text("Palette Target")
        # Escape closes cleanly and restores focus
        page.locator("#btn-menu-commands").focus()
        page.keyboard.press("Control+k")
        page.keyboard.press("Escape")
        expect(page.locator(".modal")).to_have_count(0)
        expect(page.locator("#btn-menu-commands")).to_be_focused()

        step("wave 3: opt-in GPU toggle and status-bar RAM metrics (zero polling when off)")
        assert len(calls(page, "app_memory_usage")) == 0
        expect(page.locator("#status-ram")).to_be_hidden()
        open_prefs("performance")
        page.select_option("#set-gpu-accel", "on")
        page.select_option("#set-ram-metrics", "on")
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.settings.gpu_acceleration === true && window.__MOCK.settings.show_ram_metrics === true")
        expect(page.locator("#status-ram")).to_be_visible()
        wait_js(page, "document.getElementById('status-ram').textContent.includes('42 MB')")
        # turn off RAM metrics and confirm polling stops
        open_prefs("performance")
        page.select_option("#set-ram-metrics", "off")
        page.click(".modal button:has-text('Save')")
        expect(page.locator("#status-ram")).to_be_hidden()
        ram_calls_off = len(calls(page, "app_memory_usage"))
        page.wait_for_timeout(250)
        assert len(calls(page, "app_memory_usage")) == ram_calls_off

        step("wave 3: opt-in Check for Updates in About modal with persisted cooldown")
        page.evaluate("window.__REAL_DATE_NOW = Date.now; window.__FAKE_OFFSET = 0; Date.now = () => window.__REAL_DATE_NOW() + window.__FAKE_OFFSET;")
        n_upd = len(calls(page, "check_for_updates"))
        page.click("#btn-menu-about")
        expect(page.locator(".modal > h3")).to_have_text("About CaelBit")
        page.wait_for_timeout(150)
        assert len(calls(page, "check_for_updates")) == n_upd, "must never auto-check on open"
        page.click("#btn-check-updates")
        expect(page.locator("#about-update-status")).to_contain_text("You are up to date")
        expect(page.locator("#btn-copy-release")).to_be_hidden()
        expect(page.locator("#btn-check-updates")).to_be_disabled()
        expect(page.locator("#btn-check-updates")).to_have_text(re.compile(r"^Checked \(wait \d+s\)$"))
        n_after_first = len(calls(page, "check_for_updates"))
        page.evaluate("document.getElementById('btn-check-updates').click()")
        assert len(calls(page, "check_for_updates")) == n_after_first, "cooldown must block repeat IPC"
        # persisted status and cooldown survive closing and reopening About
        page.keyboard.press("Escape")
        expect(page.locator(".modal")).to_have_count(0)
        page.click("#btn-menu-about")
        expect(page.locator("#about-update-status")).to_contain_text("You are up to date")
        expect(page.locator("#btn-check-updates")).to_be_disabled()
        expect(page.locator("#btn-check-updates")).to_have_text(re.compile(r"^Checked \(wait \d+s\)$"))
        # advance fake clock past 30s UI cooldown and test update_available
        page.keyboard.press("Escape")
        page.evaluate("window.__FAKE_OFFSET += 31000; window.__MOCK.updateResult = { status: 'update_available', current_version: '0.18.0', latest_version: 'v0.19.0', release_url: 'https://github.com/cael-apps/caelbit/releases/tag/v0.19.0', message: 'Update available: v0.19.0 (current: v0.18.0).', retry_after_secs: 300 };")
        page.click("#btn-menu-about")
        expect(page.locator("#btn-check-updates")).to_be_enabled()
        expect(page.locator("#btn-check-updates")).to_have_text("Check for Updates…")
        page.click("#btn-check-updates")
        expect(page.locator("#about-update-status")).to_contain_text("Update available: v0.19.0")
        expect(page.locator("#btn-copy-release")).to_be_visible()
        expect(page.locator("#btn-copy-release")).to_have_text("View Release on GitHub")
        expect(page.locator("#btn-copy-release")).to_have_attribute("title", "https://github.com/cael-apps/caelbit/releases/tag/v0.19.0")
        page.click("#btn-copy-release")
        expect(page.locator(".modal").last.locator("> h3")).to_have_text("Open External Link")
        expect(page.locator(".modal").last.locator(".modal-detail")).to_contain_text("https://github.com/cael-apps/caelbit/releases/tag/v0.19.0")
        page.locator(".modal").last.locator("button:has-text('Copy Link')").click()
        wait_js(page, "navigator.clipboard.readText().then(t => t === 'https://github.com/cael-apps/caelbit/releases/tag/v0.19.0')")
        page.keyboard.press("Escape")
        page.evaluate("window.__FAKE_OFFSET += 31000; window.__MOCK.updateResult = { status: 'error', current_version: '0.18.0', latest_version: null, release_url: null, message: 'Network request failed (offline or blocked).', retry_after_secs: 60 };")
        page.click("#btn-menu-about")
        expect(page.locator("#btn-check-updates")).to_be_enabled()
        page.click("#btn-check-updates")
        expect(page.locator("#about-update-status")).to_contain_text("offline or blocked")
        page.keyboard.press("Escape")
        page.evaluate("Date.now = window.__REAL_DATE_NOW; delete window.__REAL_DATE_NOW; delete window.__FAKE_OFFSET;")

        step("wave 3: drag-and-drop hover, dirty guard, discard, and rejection")
        page.evaluate("window.__MOCK.emit('file-drag-hover', { active: true });")
        wait_js(page, "document.getElementById('app').classList.contains('drag-over')")
        page.evaluate("window.__MOCK.emit('file-drag-hover', { active: false });")
        wait_js(page, "!document.getElementById('app').classList.contains('drag-over')")
        page.evaluate("window.__MOCK.emit('file-drop-rejected', { name: 'bad\\u202E.exe', reason: 'Unsupported extension.' });")
        expect(page.locator(".modal.modal-level-error > h3")).to_have_text("Can't open dropped file")
        expect(page.locator(".modal-body")).to_contain_text("\\u202E")
        page.keyboard.press("Escape")
        # dirty table drop -> Cancel discards token
        page.evaluate("window.__MOCK.table.dirty = true; window.__MOCK.pendingDrop = { token: 99, kind: 'table', name: 'Dropped.toml' }; window.__MOCK.openFile = null;")
        wait_js(page, "document.title.startsWith('● ')")
        page.evaluate("window.__MOCK.emit('file-dropped', { token: 99, kind: 'table', name: 'Dropped.toml' });")
        expect(page.locator(".modal > h3")).to_have_text("Unsaved changes")
        page.click(".modal button:has-text('Cancel')")
        wait_js(page, "window.__MOCK.calls.some(c => c.cmd === 'drop_discard' && c.token === 99)")
        # clean drop accepts token and opens table
        page.evaluate("window.__MOCK.table.dirty = false; window.__MOCK.pendingDrop = { token: 100, kind: 'table', name: 'Dropped.toml' };")
        wait_js(page, "!document.title.startsWith('● ')")
        page.evaluate("window.__MOCK.emit('file-dropped', { token: 100, kind: 'table', name: 'Dropped.toml' });")
        wait_js(page, "window.__MOCK.calls.some(c => c.cmd === 'drop_accept' && c.token === 100)")

        step("wave 4 & 5: localization, 47-locale pack, RTL layout, plurals, sparse deltas, and live switching")
        # Dismiss the async "Attach to the game?" dialog triggered by opening Dropped.toml above
        page.wait_for_timeout(250)
        for _ in range(5):
            if not page.locator(".modal").count():
                break
            page.keyboard.press("Escape")
            page.wait_for_timeout(100)
        expect(page.locator(".modal")).to_have_count(0)
        page.keyboard.press("Control+,")
        expect(page.locator(".modal > h3")).to_have_text("Preferences")
        cat_order = page.eval_on_selector_all(".prefs-cat", "els => els.map(e => e.dataset.cat)")
        assert cat_order == ["appearance", "behavior", "language", "performance", "security", "table"], cat_order
        expect(page.locator(".prefs-cat[data-cat='language'] svg")).to_have_count(1)
        # Make an uncommitted edit in Appearance before switching languages live
        orig_boost = page.locator("#set-boost-contrast").input_value()
        next_boost = "on" if orig_boost == "off" else "off"
        page.select_option("#set-boost-contrast", next_boost)
        page.click(".prefs-cat[data-cat='language']")
        expect(page.locator("#pref-language-select")).to_be_visible()
        # Verify full 66-locale pack excludes ru and he
        locale_codes = page.eval_on_selector_all("#pref-language-select option", "els => els.map(e => e.value)")
        assert len(locale_codes) == 67, f"expected system + 66 locales, got {len(locale_codes)}"
        assert "ru" not in locale_codes and "he" not in locale_codes, locale_codes
        # Live switch to Arabic (RTL)
        page.select_option("#pref-language-select", "ar")
        wait_js(page, "document.documentElement.lang === 'ar' && document.documentElement.dir === 'rtl'")
        expect(page.locator("#pref-language-select")).to_be_focused()
        expect(page.locator("#mem-back")).to_have_text("▶ رجوع")
        mem_back_transform = page.evaluate("getComputedStyle(document.getElementById('mem-back')).transform")
        assert mem_back_transform in ("none", "matrix(1, 0, 0, 1, 0, 0)"), mem_back_transform
        expect(page.locator(".mem-main")).to_have_attribute("dir", "ltr")
        expect(page.locator("#res-empty")).to_have_attribute("dir", "auto")
        expect(page.locator("#mem-empty")).to_have_attribute("dir", "auto")
        # Arabic 6-form plural check via CaelI18n.t
        ar_plurals = page.evaluate("[0, 1, 2, 3, 11, 100].map(n => window.CaelI18n.t('caelbit.count.entries', { count: n }))")
        assert len(set(ar_plurals)) == 6, ar_plurals
        # Live switch to Persian (RTL)
        page.select_option("#pref-language-select", "fa")
        wait_js(page, "document.documentElement.lang === 'fa' && document.documentElement.dir === 'rtl'")
        expect(page.locator("#mem-back")).to_have_text("▶ بازگشت")
        fa_mem_back_transform = page.evaluate("getComputedStyle(document.getElementById('mem-back')).transform")
        assert fa_mem_back_transform in ("none", "matrix(1, 0, 0, 1, 0, 0)"), fa_mem_back_transform
        # Uncommitted edit survives live language switch
        page.click(".prefs-cat[data-cat='appearance']")
        assert page.locator("#set-boost-contrast").input_value() == next_boost, "uncommitted edit lost on live language switch"
        # Live switch to Ukrainian (4-form plurals)
        page.click(".prefs-cat[data-cat='language']")
        page.select_option("#pref-language-select", "uk")
        wait_js(page, "document.documentElement.lang === 'uk' && document.documentElement.dir === 'ltr'")
        uk_plurals = page.evaluate("[1, 2, 5, 1.5].map(n => window.CaelI18n.t('caelbit.count.entries', { count: n }))")
        assert len(set(uk_plurals)) == 4, uk_plurals
        # Live switch to Polish (4-form plurals)
        page.select_option("#pref-language-select", "pl")
        wait_js(page, "document.documentElement.lang === 'pl' && document.documentElement.dir === 'ltr'")
        pl_plurals = page.evaluate("[1, 2, 5, 1.5].map(n => window.CaelI18n.t('caelbit.count.entries', { count: n }))")
        assert len(set(pl_plurals)) == 4, pl_plurals
        # Live switch to Japanese
        page.select_option("#pref-language-select", "ja")
        wait_js(page, "document.documentElement.lang === 'ja' && document.documentElement.dir === 'ltr'")
        ja_plural = page.evaluate("window.CaelI18n.t('caelbit.count.entries', { count: 3 })")
        assert "3" in ja_plural, ja_plural
        # Live switch to de-CH sparse delta (merged over de-DE, zero Eszett)
        page.select_option("#pref-language-select", "de-CH")
        wait_js(page, "document.documentElement.lang === 'de-CH' && document.documentElement.dir === 'ltr'")
        assert "\u00df" not in page.evaluate("window.CaelI18n.t('caelbit.proc.note')")
        assert page.evaluate("window.CaelI18n.t('caelbit.toolbar.file')") != "File"
        # Live switch to en-GB sparse delta (overrides Behaviour / Colour theme, falls back otherwise)
        page.select_option("#pref-language-select", "en-GB")
        wait_js(page, "document.documentElement.lang === 'en-GB' && document.documentElement.dir === 'ltr'")
        expect(page.locator(".prefs-cat[data-cat='behavior'] .prefs-nav-label")).to_have_text("Behaviour")
        assert page.evaluate("window.CaelI18n.t('caelbit.prefs.color_theme')") == "Colour theme"
        assert page.evaluate("window.CaelI18n.t('caelbit.prefs.cat_appearance')") == "Appearance"
        # Switch back to system / en-US and cancel uncommitted Preferences edit
        page.select_option("#pref-language-select", "system")
        wait_js(page, "document.documentElement.lang === 'en-US' && document.documentElement.dir === 'ltr'")
        expect(page.locator(".prefs-cat[data-cat='behavior'] .prefs-nav-label")).to_have_text("Behavior")
        expect(page.locator("#mem-back")).to_have_text("◀ Back")
        page.click(".modal button:has-text('Cancel')")
        expect(page.locator(".modal")).to_have_count(0)

        step("fonts: bundled Atkinson faces and Appearance font pickers")
        loaded_families = page.evaluate("""async () => {
            await document.fonts.ready;
            return [...new Set([...document.fonts].filter(f => f.status === 'loaded').map(f => f.family.replace(/['"]/g, '')))];
        }""")
        assert "Atkinson Hyperlegible Next" in loaded_families, loaded_families
        assert "Atkinson Hyperlegible Mono" in loaded_families, loaded_families
        page.keyboard.press("Control+,")
        expect(page.locator(".modal > h3")).to_have_text("Preferences")
        page.click(".prefs-cat[data-cat='appearance']")
        expect(page.locator("#pref-ui-font")).to_be_visible()
        expect(page.locator("#pref-mono-font")).to_be_visible()
        expect(page.locator("#btn-fonts-open-folder")).to_be_visible()
        expect(page.locator("#btn-fonts-reload")).to_be_visible()
        wait_js(page, "Array.from(document.querySelectorAll('#pref-ui-font option')).some(o => o.value === 'Arial')")
        wait_js(page, "Array.from(document.querySelectorAll('#pref-mono-font option')).some(o => o.value === 'Consolas')")
        wait_js(page, "Array.from(document.querySelectorAll('#pref-mono-font option')).some(o => o.value === 'Cascadia Mono')")
        n_font_reloads = len(calls(page, "fonts_reload"))
        page.click("#btn-fonts-reload")
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'fonts_reload').length === {n_font_reloads + 1}")
        page.select_option("#pref-ui-font", "Arial")
        page.select_option("#pref-mono-font", "Consolas")
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.settings.ui_font === 'Arial' && window.__MOCK.settings.mono_font === 'Consolas'")
        ui_var = page.evaluate("document.documentElement.style.getPropertyValue('--ui-font')")
        code_var = page.evaluate("document.documentElement.style.getPropertyValue('--code-font')")
        assert "Arial" in ui_var, ui_var
        assert "Consolas" in code_var, code_var
        page.keyboard.press("Control+,")
        expect(page.locator(".modal > h3")).to_have_text("Preferences")
        page.click(".prefs-cat[data-cat='appearance']")
        page.select_option("#pref-ui-font", "default")
        page.select_option("#pref-mono-font", "default")
        page.click(".modal button:has-text('Save')")
        expect(page.locator(".modal")).to_have_count(0)
        wait_js(page, "window.__MOCK.settings.ui_font === 'default' && window.__MOCK.settings.mono_font === 'default'")
        assert page.evaluate("document.documentElement.style.getPropertyValue('--ui-font')") == ""
        assert page.evaluate("document.documentElement.style.getPropertyValue('--code-font')") == ""

        step("themes: drop-in actions, reload, export, and BiDi-safe warnings")
        page.keyboard.press("Control+,")
        expect(page.locator(".modal > h3")).to_have_text("Preferences")
        page.click(".prefs-cat[data-cat='appearance']")
        expect(page.locator("#btn-themes-open-folder")).to_be_visible()
        expect(page.locator("#btn-themes-export")).to_be_visible()
        expect(page.locator("#btn-themes-reload")).to_be_visible()
        n_theme_open = len(calls(page, "themes_open_folder"))
        page.click("#btn-themes-open-folder")
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'themes_open_folder').length === {n_theme_open + 1}")
        page.evaluate("""() => {
            window.__MOCK.themes.push({
                id: 'dropin-ocean',
                name: 'Drop-in Ocean',
                is_user: true,
                css: 'html[data-theme="dark"] { --bg: #020810; }'
            });
            window.__MOCK.themeWarnings = [
                { file: 'shared/bad\\u202Ename\\u2066.txt', message: 'Unsupported file extension (allowed: .css).' }
            ];
            window.__MOCK.nextThemeExport = 'default-custom.css';
        }""")
        n_theme_reload = len(calls(page, "themes_reload"))
        page.click("#btn-themes-reload")
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'themes_reload').length === {n_theme_reload + 1}")
        wait_js(page, "Array.from(document.querySelectorAll('#set-color-theme option')).some(o => o.value === 'dropin-ocean')")
        expect(page.locator("#pref-themes-status")).to_have_text("Themes reloaded.")
        expect(page.locator("#pref-themes-warnings")).to_be_visible()
        warn_text = page.locator("#pref-themes-warnings").inner_text()
        assert "\\u202e" not in warn_text.lower() and "\u202e" not in warn_text and "\u2066" not in warn_text, repr(warn_text)
        assert "shared/badname.txt" in warn_text, repr(warn_text)
        n_theme_export = len(calls(page, "themes_export_current"))
        page.click("#btn-themes-export")
        wait_js(page, f"window.__MOCK.calls.filter(c => c.cmd === 'themes_export_current').length === {n_theme_export + 1}")
        wait_js(page, "(document.getElementById('pref-themes-status')?.textContent || '').includes('default-custom.css')")
        page.click(".modal button:has-text('Cancel')")
        expect(page.locator(".modal")).to_have_count(0)

        step("tier 2 conformance: shared cael_ui_conformance assertions")
        conf.assert_standard_toolbar(
            page,
            expect_standard_actions=False,
            expect_zoom=True,
            expect_save_absent=True,
        )
        conf.assert_atkinson_fonts_loaded(
            page,
            ui_selector="#toolbar",
            mono_selector="#log-list",
            expect_mono=True,
        )
        conf.assert_no_raw_i18n_leaks(page, extra_prefixes=("caelbit",))
        conf.assert_no_bidi_override_leaks(page)
        conf.assert_forced_colors_and_reduced_motion(page)

        page.keyboard.press("Control+,")
        expect(page.locator(".modal > h3")).to_have_text("Preferences")
        conf.assert_prefs_categories_sorted(page, tab_selector=".prefs-cat")
        page.click(".prefs-cat[data-cat='appearance']")
        conf.assert_12_themes_and_localized_names(
            page,
            select_selector="#set-color-theme",
            expect_localized_default_diff=False,
        )
        page.click(".prefs-cat[data-cat='language']")
        expect(page.locator("#pref-language-select")).to_be_visible()
        conf.assert_66_locale_selector(
            page,
            select_selector="#pref-language-select",
            lang_tab_selector=".prefs-cat[data-cat='language']",
        )

        def switch_locale(code):
            page.select_option("#pref-language-select", code)
            wait_js(page, f"document.documentElement.lang === {json.dumps(code)}")

        switch_locale("ar")
        conf.assert_prefs_categories_sorted(page, tab_selector=".prefs-cat")
        conf.assert_66_locale_selector(
            page,
            select_selector="#pref-language-select",
            lang_tab_selector=".prefs-cat[data-cat='language']",
        )
        conf.assert_rtl_chrome_and_ltr_isolates(
            page,
            ltr_selectors=("#res-wrap", "#entry-table", "#ptr-table", ".mem-main", "#log-list"),
            expected_lang="ar",
        )
        switch_locale("ur")
        conf.assert_prefs_categories_sorted(page, tab_selector=".prefs-cat")
        conf.assert_66_locale_selector(
            page,
            select_selector="#pref-language-select",
            lang_tab_selector=".prefs-cat[data-cat='language']",
        )
        conf.assert_rtl_chrome_and_ltr_isolates(
            page,
            ltr_selectors=("#res-wrap", "#entry-table", "#ptr-table", ".mem-main", "#log-list"),
            expected_lang="ur",
        )
        conf.assert_cldr_plurals(page, "caelbit.count.entries", switch_locale)
        switch_locale("de-CH")
        conf.assert_prefs_categories_sorted(page, tab_selector=".prefs-cat")
        conf.assert_66_locale_selector(
            page,
            select_selector="#pref-language-select",
            lang_tab_selector=".prefs-cat[data-cat='language']",
        )
        merged_de_ch = {**MOCK_LOCALES.get("de-DE", {}), **MOCK_LOCALES.get("de-CH", {})}
        conf.assert_de_ch_zero_eszett(page, merged_de_ch)
        page.select_option("#pref-language-select", "system")
        wait_js(page, "document.documentElement.lang === 'en-US' && document.documentElement.dir === 'ltr'")
        page.click(".modal button:has-text('Cancel')")
        expect(page.locator(".modal")).to_have_count(0)

        page.locator("#btn-menu-commands").focus()
        page.keyboard.press("Control+k")
        expect(page.locator(".modal > h3")).to_have_text("Command Palette")
        conf.assert_modal_a11y_and_focus_trap(
            page,
            ".modal",
            "#app",
            trigger_selector="#btn-menu-commands",
            expected_role="dialog",
            press_escape_to_close=True,
        )
        conf.assert_no_raw_i18n_leaks(page, extra_prefixes=("caelbit",))
        conf.assert_no_bidi_override_leaks(page)
        browser.close()
finally:
    srv.terminate()

bad = [p for p in problems if "favicon" not in p and "404 (File not found)" not in p]
if bad:
    print("PROBLEMS:")
    for b in bad: print("  ", b)
    sys.exit(1)
print("ALL UI CHECKS PASSED")
