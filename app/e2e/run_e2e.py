"""End-to-end test of the real app (Rust + Tauri + the window) on Linux, driven through tauri-driver.

Needs: the app built for Linux (cargo build -p caelbit), the stand-in game
(cargo build -p caelbit-core --bin testtarget), the helper for Claude
(cargo build -p caelbit-mcp --bin caelbit-claude), tauri-driver, WebKitWebDriver, Xvfb, selenium.
"""
import json, os, subprocess, sys, tempfile, time, zipfile
from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys
from selenium.webdriver.common.action_chains import ActionChains
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.support.ui import WebDriverWait, Select

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
# where cargo puts what it builds (CARGO_TARGET_DIR moves it)
DEBUG = os.path.join(os.environ.get("CARGO_TARGET_DIR") or os.path.join(ROOT, "target"), "debug")
APP = os.path.join(DEBUG, "caelbit")
TARGET = os.path.join(DEBUG, "testtarget")
HELPER = os.path.join(DEBUG, "caelbit-claude")  # the program the Claude desktop app starts
SHOTS = "/tmp/caelbit-e2e-shots"
os.makedirs(SHOTS, exist_ok=True)

game = subprocess.Popen([TARGET], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)
info = json.loads(game.stdout.readline())
def gcmd(c):
    game.stdin.write(c + "\n"); game.stdin.flush()
    out = []
    while True:
        line = game.stdout.readline().strip()
        if line == "ok": return "\n".join(out)
        out.append(line)
def gold():
    return json.loads(gcmd("get"))["gold"]
def gold_and_copy():
    v = json.loads(gcmd("get"))
    return v["gold"], v["gold_copy"]

# Start from default settings (they live in the app's config folder), with one thing a fresh
# CaelBit can't know: that the example table is the stand-in game's table. That lets the test
# open a table without the file picker, the way a user does who accepts the table CaelBit offers
# for a game.
#
# The table it remembers is a one-file table: the example table, its extension and their two
# readmes in one zip, made here with Python's own zip code (the way a table's author can make one
# without CaelBit).
# So everything the test does with that table and its extension goes through the zip, which
# CaelBit reads where it is.
SETTINGS = os.path.expanduser("~/.config/cael/caelbit/settings.json")
EXAMPLES = os.path.join(ROOT, "examples")
EXAMPLE_TABLE = os.path.join(tempfile.mkdtemp(prefix="caelbit-e2e-table-"), "example-table-v1.zip")
with zipfile.ZipFile(EXAMPLE_TABLE, "w", zipfile.ZIP_DEFLATED) as z:
    for name in ("example-table.toml", "example-extension.rhai", "example-table.md", "example-extension.md"):
        z.write(os.path.join(EXAMPLES, name), name)
assert os.path.isfile(EXAMPLE_TABLE), EXAMPLE_TABLE
os.makedirs(os.path.dirname(SETTINGS), exist_ok=True)
with open(SETTINGS, "w") as f:
    json.dump({"tables": {"testtarget": EXAMPLE_TABLE}}, f)

env = dict(os.environ)
xvfb = subprocess.Popen(["Xvfb", ":88", "-screen", "0", "1600x1000x24"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
time.sleep(1)
env["DISPLAY"] = ":88"
driver_proc = subprocess.Popen([os.path.expanduser("~/.cargo/bin/tauri-driver"), "--port", "4444"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
time.sleep(1.5)

step_no = [0]
def step(name):
    step_no[0] += 1
    print(f"[{step_no[0]:02d}] {name}", flush=True)

driver = None
ok = False
try:
    opts = ArgOptions()
    opts.set_capability("browserName", "wry")
    opts.set_capability("tauri:options", {"application": APP})
    driver = webdriver.Remote(command_executor="http://127.0.0.1:4444", options=opts)
    wait = WebDriverWait(driver, 20)
    q = lambda css: driver.find_element(By.CSS_SELECTOR, css)
    qa = lambda css: driver.find_elements(By.CSS_SELECTOR, css)
    # textContent instead of .text: WebKitWebDriver's visibility rules can hide text in ellipsis boxes
    tc = lambda el: (el.get_attribute("textContent") or "").strip()
    def until_text(css, pred, timeout=20):
        WebDriverWait(driver, timeout).until(lambda d: pred(tc(d.find_element(By.CSS_SELECTOR, css))))
        return tc(q(css))

    step("window loads with the real back end")
    wait.until(lambda d: d.find_element(By.CSS_SELECTOR, "#btn-proc"))
    assert driver.execute_script("return typeof window.__TAURI__.core.invoke") == "function"
    until_text("#status-text", lambda t: "CaelBit started" in t)
    driver.save_screenshot(f"{SHOTS}/01_start.png")

    def modal_title():
        # (asked in one go: dialogs come and go, and an element found a moment ago may be gone)
        # (the title is the h3 right inside the dialog; a readme that is shown has headings of its own)
        return driver.execute_script("const h = [...document.querySelectorAll('.modal > h3')].pop(); return h ? h.textContent.trim() : null;")
    def modal_button(label):
        [b for b in qa(".modal button") if tc(b) == label][0].click()
    def no_modal():
        WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, ".modal"))
    def dialog_at_rest():
        # Two things move what is in a dialog just after it opens, and a click between them and the
        # next look at where a button is lands beside it. It puts the keyboard into its first box,
        # and WebKit scrolls to that box only when it next draws the window, about 15 ms later. And
        # the entry editor's preview answers after a third of a second, with more lines than it had.
        # So wait for the keyboard and the answer, and then until the window was drawn twice.
        wait.until(lambda d: d.execute_script("""const m = [...document.querySelectorAll('.modal')].pop();
            if (!m || (m.querySelector('input:not([type=checkbox]), select, textarea') && !m.contains(document.activeElement))) return false;
            const preview = m.querySelector('.preview');
            return !preview || preview.textContent !== 'Checking…';"""))
        driver.execute_async_script("const done = arguments[0]; requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, 0)));")
    def save_dialog():
        # What Save writes is in the settings file, or on the screen, a moment before the dialog
        # closes, and until then the dialog covers the whole window. A click right after it would
        # land on the dialog (that made one pipeline run in many fail), so wait until it is gone.
        modal_button("Save")
        no_modal()
    def choose_game():
        q("#btn-proc").click()
        wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR, ".proc-item")) > 3)
        flt = q(".modal input[type=text]")
        flt.send_keys("testtarget")
        WebDriverWait(driver, 5).until(lambda d: len(d.find_elements(By.CSS_SELECTOR, ".proc-item")) >= 1)
        items = qa(".proc-item")
        pid_items = [i for i in items if f"pid {info['pid']}" in tc(i)]
        assert pid_items, [tc(i) for i in items]
        ActionChains(driver).double_click(pid_items[0]).perform()
        until_text("#proc-label", lambda t: "testtarget" in t)
        # CaelBit remembers a table for this game (the settings file above) and offers it
        wait.until(lambda d: modal_title() == "Open the table for this game?")

    step("choose the stand-in game")
    choose_game()
    modal_button("Cancel")  # the table it offers: not yet
    no_modal()

    step("first and next scan")
    v = q("#scan-value")
    v.send_keys("734551", Keys.ENTER)
    until_text("#res-count", lambda t: t.startswith("Found:"), 60)
    gcmd("gold 734600")
    v.clear(); v.send_keys("734600")
    q("#btn-next").click()
    until_text("#res-count", lambda t: t == "Found: 1", 60)
    driver.save_screenshot(f"{SHOTS}/02_found.png")
    row = q("#res-table tbody tr[data-addr]")
    assert int(row.get_attribute("data-addr")) == info["gold"], row.get_attribute("data-addr")

    step("undo the last scan, then scan again")
    WebDriverWait(driver, 5).until(lambda d: d.find_element(By.CSS_SELECTOR, "#btn-undo-scan").is_displayed())
    q("#btn-undo-scan").click()
    until_text("#res-count", lambda t: t.startswith("Found:") and t != "Found: 1", 20)
    assert not q("#btn-undo-scan").is_displayed()
    q("#btn-next").click()
    until_text("#res-count", lambda t: t == "Found: 1", 60)
    row = q("#res-table tbody tr[data-addr]")
    assert int(row.get_attribute("data-addr")) == info["gold"], row.get_attribute("data-addr")

    step("add to table, change the value")
    ActionChains(driver).double_click(row.find_element(By.CSS_SELECTOR, "td.addr")).perform()
    wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR, "#entry-table tbody tr[data-id]")) == 1)
    entry = q("#entry-table tbody tr[data-id]")
    WebDriverWait(driver, 5).until(lambda d: tc(entry.find_element(By.CSS_SELECTOR, "td.val")) == "734600")
    entry.find_element(By.CSS_SELECTOR, "td.val").click()
    inp = entry.find_element(By.CSS_SELECTOR, "td.val input")
    inp.send_keys(Keys.CONTROL, "a"); inp.send_keys("4242", Keys.ENTER)
    WebDriverWait(driver, 5).until(lambda d: gold() == 4242)

    step("restore the previous value")
    def mi(label):
        WebDriverWait(driver, 5).until(lambda d: d.find_elements(By.CSS_SELECTOR, ".ctx-menu"))
        found = [i for i in qa(".ctx-menu .ctx-item") if tc(i.find_element(By.CSS_SELECTOR, ".lb")) == label]
        assert found, [tc(i) for i in qa(".ctx-menu .ctx-item")]
        return found[0]
    ActionChains(driver).context_click(entry.find_element(By.CSS_SELECTOR, "td.name")).perform()
    item = mi("Restore previous value")
    assert "disabled" not in item.get_attribute("class")
    item.click()
    WebDriverWait(driver, 5).until(lambda d: gold() == 734600)
    WebDriverWait(driver, 5).until(lambda d: tc(entry.find_element(By.CSS_SELECTOR, "td.val")) == "734600")
    entry.find_element(By.CSS_SELECTOR, "td.val").click()
    inp = entry.find_element(By.CSS_SELECTOR, "td.val input")
    inp.send_keys(Keys.CONTROL, "a"); inp.send_keys("4242", Keys.ENTER)
    WebDriverWait(driver, 5).until(lambda d: gold() == 4242)

    step("freeze holds the value")
    entry.find_element(By.CSS_SELECTOR, "td.c-frz input").click()
    time.sleep(0.3)
    gcmd("gold 5")
    time.sleep(0.5)
    assert gold() == 4242, gold()
    entry.find_element(By.CSS_SELECTOR, "td.c-frz input").click()
    time.sleep(0.3)
    gcmd("gold 6")
    time.sleep(0.4)
    assert gold() == 6

    step("one-way freeze: the value may rise but not fall")
    way_marks = lambda: driver.execute_script("return [...document.querySelectorAll('#entry-table tbody tr[data-id] td.c-frz .frz-way')].map(e => e.textContent)")
    def when_frozen(label):
        row = q("#entry-table tbody tr[data-id]")
        ActionChains(driver).context_click(row.find_element(By.CSS_SELECTOR, "td.name")).perform()
        ActionChains(driver).move_to_element(mi("When frozen")).perform()
        WebDriverWait(driver, 5).until(lambda d: len(d.find_elements(By.CSS_SELECTOR, ".ctx-menu")) == 2)
        mi(label).click()
    when_frozen("Don't let it drop")
    WebDriverWait(driver, 5).until(lambda d: way_marks() == ["↑"])
    entry = q("#entry-table tbody tr[data-id]")  # the table was redrawn
    entry.find_element(By.CSS_SELECTOR, "td.c-frz input").click()
    time.sleep(0.3)
    gcmd("gold 50")
    time.sleep(0.5)
    assert gold() == 50, gold()  # a rise is left alone
    gcmd("gold 7")
    time.sleep(0.5)
    assert gold() == 50, gold()  # a fall is put back, to the highest value seen
    driver.save_screenshot(f"{SHOTS}/02a_one_way.png")
    entry.find_element(By.CSS_SELECTOR, "td.c-frz input").click()
    time.sleep(0.3)
    gcmd("gold 6")
    time.sleep(0.4)
    assert gold() == 6, gold()  # unfrozen: nothing is put back
    when_frozen("Hold at one value")
    WebDriverWait(driver, 5).until(lambda d: way_marks() == [""])
    entry = q("#entry-table tbody tr[data-id]")

    step("edit entry and add a hotkey through the editor")
    entry.find_element(By.CSS_SELECTOR, "td.name").click()
    q("#btn-entry-edit").click()
    dialog_at_rest()
    wait.until(lambda d: tc(d.find_element(By.CSS_SELECTOR, ".modal h3")) == "Edit entry")
    name = q(".modal .ed-grid label.field.wide input")
    name.send_keys(Keys.CONTROL, "a"); name.send_keys("Gold")
    WebDriverWait(driver, 5).until(lambda d: "Points to" in tc(d.find_element(By.CSS_SELECTOR, ".modal .preview")))
    preview = tc(q(".modal .preview"))
    assert "value: 6" in preview, preview
    [b for b in qa(".modal button") if tc(b) == "Save changes"][0].click()
    WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, ".modal"))
    # (case-insensitive: WebKitWebDriver sometimes drops Shift on the first key after a pointer action)
    until_text("#entry-table tbody tr[data-id] td.name", lambda t: t.lower() == "gold")

    step("memory viewer: the real game's memory")
    entry = q("#entry-table tbody tr[data-id]")
    ActionChains(driver).context_click(entry.find_element(By.CSS_SELECTOR, "td.name")).perform()
    mi("Browse memory here").click()
    until_text("#mem-table td.v.anchor", lambda t: t == "6")
    assert q("#mem-table td.v.anchor").get_attribute("data-a") == str(info["gold"])
    until_text(f'#mem-table tr[data-a="{info["gold_copy"]}"] td.v', lambda t: t == "734551")
    until_text(f'#mem-table tr[data-a="{info["health"]}"] td.v', lambda t: t == "1120403456")  # 100.0 read as a whole number
    q(f'#mem-table tr[data-a="{info["health"]}"] td.v').click()
    rows_insp = lambda: {tc(r.find_element(By.CSS_SELECTOR, ".k")): tc(r.find_element(By.CSS_SELECTOR, ".v")) for r in qa("#mem-inspect .insp-row")}
    WebDriverWait(driver, 5).until(lambda d: rows_insp().get("Float") == "100")
    q(f'#mem-table tr[data-a="{info["name"]}"] td.v').click()
    WebDriverWait(driver, 5).until(lambda d: rows_insp().get("Text") == '"Kliff"')
    driver.save_screenshot(f"{SHOTS}/02b_memory.png")

    step("memory viewer: changes in the game show up and flash")
    gcmd("gold 77")
    until_text("#mem-table td.v.anchor", lambda t: t == "77", 5)
    assert "chg" in q("#mem-table td.v.anchor").get_attribute("class")

    step("memory viewer: change a value, undo it")
    ActionChains(driver).double_click(q("#mem-table td.v.anchor")).perform()
    minp = q("#mem-table td.v input")
    minp.send_keys(Keys.CONTROL, "a"); minp.send_keys("5151", Keys.ENTER)
    WebDriverWait(driver, 5).until(lambda d: gold() == 5151)
    WebDriverWait(driver, 5).until(lambda d: any(tc(b) == "Undo" for b in d.find_elements(By.CSS_SELECTOR, ".toast .toast-act")))
    [b for b in qa(".toast .toast-act") if tc(b) == "Undo"][-1].click()
    WebDriverWait(driver, 5).until(lambda d: gold() == 77)
    Select(q("#mem-mode")).select_by_value("bytes")
    WebDriverWait(driver, 5).until(lambda d: len(d.find_elements(By.CSS_SELECTOR, "#mem-table td.b.anchor")) == 4)
    until_text("#mem-table td.b.anchor", lambda t: t == "4D")
    driver.save_screenshot(f"{SHOTS}/02c_memory_bytes.png")
    q(".tab[data-tab=table]").click()

    def open_prefs():
        q("#btn-menu-file").click()
        wait.until(lambda d: d.find_element(By.CSS_SELECTOR, "#menu-file-prefs")).click()

    step("preferences are saved to the config folder")
    open_prefs()
    dialog_at_rest()
    wait.until(lambda d: tc(d.find_element(By.CSS_SELECTOR, ".modal > h3")) == "Preferences")
    q(".prefs-cat[data-cat='behavior']").click()
    boxes = qa(".prefs-pane[data-pane='behavior'] input[type=checkbox]")
    assert len(boxes) == 2 and all(b.is_selected() for b in boxes)
    boxes[1].click()
    save_dialog()
    WebDriverWait(driver, 5).until(lambda d: os.path.exists(SETTINGS) and json.load(open(SETTINGS)).get("ask_open_on_attach") is False)
    open_prefs()
    dialog_at_rest()
    wait.until(lambda d: tc(d.find_element(By.CSS_SELECTOR, ".modal > h3")) == "Preferences")
    q(".prefs-cat[data-cat='behavior']").click()
    boxes = qa(".prefs-pane[data-pane='behavior'] input[type=checkbox]")
    assert boxes[0].is_selected() and not boxes[1].is_selected()
    boxes[1].click()
    save_dialog()
    WebDriverWait(driver, 5).until(lambda d: json.load(open(SETTINGS)).get("ask_open_on_attach") is True)

    step("preferences: how often frozen values are put back and the table is read")
    def speeds(freeze_ms, refresh_ms):
        open_prefs()
        dialog_at_rest()
        wait.until(lambda d: tc(d.find_element(By.CSS_SELECTOR, ".modal > h3")) == "Preferences")
        q(".prefs-cat[data-cat='performance']").click()
        shown = (Select(q("#set-freeze-speed")).first_selected_option.get_attribute("value"), Select(q("#set-refresh-speed")).first_selected_option.get_attribute("value"))
        Select(q("#set-freeze-speed")).select_by_value(str(freeze_ms))
        Select(q("#set-refresh-speed")).select_by_value(str(refresh_ms))
        save_dialog()
        saved = lambda: (json.load(open(SETTINGS)).get("freeze_ms"), json.load(open(SETTINGS)).get("refresh_ms"))
        WebDriverWait(driver, 5).until(lambda d: saved() == (freeze_ms, refresh_ms))
        return shown
    assert speeds(10, 100) == ("100", "300"), "the normal speeds are shown first"
    driver.save_screenshot(f"{SHOTS}/02d_settings_speed.png")
    assert json.load(open(SETTINGS)).get("ask_open_on_attach") is True, "the other settings stay as they were"
    assert speeds(100, 300) == ("10", "100"), "the choices made are shown the next time"
    gcmd("gold 6")

    step("pointer scan from the result")
    q("#res-table tbody tr[data-addr] td.addr").click()
    q("#btn-res-ptr").click()
    d = q("#ptr-depth"); d.clear(); d.send_keys("3")
    o = q("#ptr-offset"); o.clear(); o.send_keys("200")
    q("#btn-ptr-start").click()
    until_text("#ptr-count", lambda t: "pointer chain" in t and not t.startswith("No"), 120)
    driver.save_screenshot(f"{SHOTS}/03_pointers.png")
    rows = qa("#ptr-table tbody tr")
    assert rows, "no pointer rows"
    want_offsets = "40 → 18"
    hits = [r for r in rows if tc(r.find_elements(By.CSS_SELECTOR, "td")[1]) == want_offsets]
    assert hits, [tc(r) for r in rows[:5]]
    hits[0].find_element(By.CSS_SELECTOR, "button").click()
    q(".tab[data-tab=table]").click()
    wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR, "#entry-table tbody tr[data-id]")) == 2)
    second = qa("#entry-table tbody tr[data-id]")[1]
    WebDriverWait(driver, 5).until(lambda d: tc(second.find_element(By.CSS_SELECTOR, "td.val")) == "6")

    step("table details and the unsaved marker")
    assert q("#dirty-dot").is_displayed()
    q("#btn-table-info").click()
    nm = q(".modal input")
    nm.send_keys(Keys.CONTROL, "a"); nm.send_keys("Stand-in game")
    save_dialog()
    until_text("#table-name", lambda t: t.lower() == "stand-in game")

    step("columns: the table starts with the usual ones; a choice is kept in the settings file")
    def headings():
        return driver.execute_script("return [...document.querySelectorAll('#entry-table thead th')].filter(e => e.getBoundingClientRect().width > 0).map(e => e.textContent.trim())")
    def saved_columns():
        return json.load(open(SETTINGS)).get("columns") or {}
    usual = ["Freeze", "Name", "Type", "Value", "Notes"]
    every = ["freeze", "name", "type", "value", "address", "hotkeys", "notes"]
    assert headings() == usual, headings()
    q("#btn-columns").click()
    mi("Address").click()
    WebDriverWait(driver, 5).until(lambda d: headings() == ["Freeze", "Name", "Type", "Value", "Address", "Notes"])
    WebDriverWait(driver, 5).until(lambda d: saved_columns().get("shown") == ["freeze", "name", "type", "value", "address", "notes"])
    driver.save_screenshot(f"{SHOTS}/03a_columns.png")
    # the list is still open: the way back is in it
    mi("Back to the usual columns, order and widths").click()
    WebDriverWait(driver, 5).until(lambda d: headings() == usual)
    WebDriverWait(driver, 5).until(lambda d: saved_columns() == {"shown": ["freeze", "name", "type", "value", "notes"], "order": every, "widths": {}})
    q("#status-bar").click()  # a click somewhere else closes the list
    WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, ".ctx-menu"))

    step("linked copies change and freeze together")
    q("#btn-entry-add").click()
    dialog_at_rest()
    wait.until(lambda d: tc(d.find_element(By.CSS_SELECTOR, ".modal h3")) == "Add an entry")
    nm = q(".modal .ed-grid label.field.wide input")
    nm.send_keys(Keys.CONTROL, "a"); nm.send_keys("Gold copy")
    q(".modal input[placeholder^='e.g. Game.exe+1A2B3C']").send_keys(format(info["gold_copy"], "X"))
    [b for b in qa(".modal button") if tc(b) == "Add to table"][0].click()
    WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, ".modal"))
    wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR, "#entry-table tbody tr[data-id]")) == 3)
    ents = qa("#entry-table tbody tr[data-id]")
    ents[0].find_element(By.CSS_SELECTOR, "td.name").click()
    ActionChains(driver).key_down(Keys.CONTROL).click(ents[2].find_element(By.CSS_SELECTOR, "td.name")).key_up(Keys.CONTROL).perform()
    until_text("#entry-sel", lambda t: t.startswith("2 selected"))
    q("#btn-entry-link").click()
    wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR, "#entry-table tbody tr[data-id]")) == 2)
    main = qa("#entry-table tbody tr[data-id]")[0]
    assert tc(main.find_element(By.CSS_SELECTOR, ".copies-chip")) == "+1 copy"
    main.find_element(By.CSS_SELECTOR, "td.val").click()
    inp = main.find_element(By.CSS_SELECTOR, "td.val input")
    inp.send_keys(Keys.CONTROL, "a"); inp.send_keys("9090", Keys.ENTER)
    WebDriverWait(driver, 5).until(lambda d: gold_and_copy() == (9090, 9090))
    main.find_element(By.CSS_SELECTOR, "td.c-frz input").click()
    time.sleep(0.3)
    gcmd("gold 1"); gcmd("copy 2")
    time.sleep(0.5)
    assert gold_and_copy() == (9090, 9090), gold_and_copy()
    main.find_element(By.CSS_SELECTOR, "td.c-frz input").click()
    time.sleep(0.3)
    gcmd("copy 3")
    WebDriverWait(driver, 5).until(lambda d: "≠ 1" in tc(main.find_element(By.CSS_SELECTOR, "td.val")))
    driver.save_screenshot(f"{SHOTS}/03b_copies.png")

    step("right-click menus")
    def mi(label):
        WebDriverWait(driver, 5).until(lambda d: d.find_elements(By.CSS_SELECTOR, ".ctx-menu"))
        found = [i for i in qa(".ctx-menu .ctx-item") if tc(i.find_element(By.CSS_SELECTOR, ".lb")) == label]
        assert found, [tc(i) for i in qa(".ctx-menu .ctx-item")]
        return found[0]
    ActionChains(driver).context_click(q("#res-table tbody tr[data-addr] td.addr")).perform()
    mi("Change value…").click()
    wait.until(lambda d: tc(d.find_element(By.CSS_SELECTOR, ".modal h3")) == "Change value")
    q(".modal input").send_keys("4444", Keys.ENTER)
    WebDriverWait(driver, 5).until(lambda d: gold() == 4444)
    def right_click(row):
        # On the Type cell, where there is no button. The driver lets go of the left button after a
        # right-click, so WebKit also sends a plain click, and the middle of the Name cell can be on
        # the tag "+1 copy": that click then opens the copies and draws the table again.
        ActionChains(driver).context_click(row.find_element(By.CSS_SELECTOR, "td.type")).perform()
    main = qa("#entry-table tbody tr[data-id]")[0]
    right_click(main)
    driver.save_screenshot(f"{SHOTS}/03c_menu.png")
    mi("Freeze").click()
    time.sleep(0.3)
    gcmd("gold 5")
    time.sleep(0.4)
    assert gold() == 4444, gold()
    right_click(main)
    mi("Unfreeze").click()
    time.sleep(0.2)
    right_click(main)
    ActionChains(driver).move_to_element(mi("Group")).perform()
    WebDriverWait(driver, 5).until(lambda d: len(d.find_elements(By.CSS_SELECTOR, ".ctx-menu")) == 2)
    mi("New group…").click()
    wait.until(lambda d: tc(d.find_element(By.CSS_SELECTOR, ".modal h3")) == "New group")
    q(".modal input").send_keys("Stand-in", Keys.ENTER)
    # (WebKitWebDriver sometimes drops Shift on the first key typed after a pointer action)
    WebDriverWait(driver, 5).until(lambda d: any("stand-in" in tc(g).lower() for g in d.find_elements(By.CSS_SELECTOR, "#entry-table tr.group")))

    step("groups: folding hides what is in a group, and the group's tick box freezes what is inside")
    # (found again each time: folding a group draws the table again)
    stand_in = lambda: [g for g in qa("#entry-table tr.group") if "stand-in" in tc(g).lower()][0]
    shown = lambda: len(qa("#entry-table tbody tr[data-id]"))
    # which groups the window has folded (it writes the list on the table). Folding is the
    # window's own business: the back end is not told, and the table file keeps nothing of it.
    def folded_now():
        return [f.lower() for f in json.loads(q("#entry-table").get_attribute("data-folded") or "[]")]
    def back_end_table():
        t = driver.execute_async_script("const done = arguments[arguments.length - 1]; window.__TAURI__.core.invoke('table_get').then(done, e => done({ error: String(e) }));")
        assert "error" not in t, t
        return t
    # a group made while working starts open, so what was put in it can be seen
    assert shown() == 2 and folded_now() == []
    stand_in().find_element(By.CSS_SELECTOR, ".gname").click()
    WebDriverWait(driver, 5).until(lambda d: shown() == 1)
    WebDriverWait(driver, 5).until(lambda d: folded_now() == ["stand-in"])
    assert "folded" not in back_end_table(), back_end_table()
    assert not qa(".toast.error"), [tc(t) for t in qa(".toast.error")]
    driver.save_screenshot(f"{SHOTS}/03d_folded.png")
    stand_in().find_element(By.CSS_SELECTOR, ".gname").click()
    WebDriverWait(driver, 5).until(lambda d: shown() == 2)
    WebDriverWait(driver, 5).until(lambda d: folded_now() == [])
    # the arrow in the Name heading folds every group at once, and then unfolds them all
    fold_all = lambda: q("#btn-fold-all")
    assert fold_all().is_displayed() and fold_all().get_attribute("title") == "Collapse all groups", fold_all().get_attribute("title")
    fold_all().click()
    WebDriverWait(driver, 5).until(lambda d: shown() == 1)
    WebDriverWait(driver, 5).until(lambda d: folded_now() == ["stand-in"])
    assert fold_all().get_attribute("title") == "Expand all groups", fold_all().get_attribute("title")
    fold_all().click()
    WebDriverWait(driver, 5).until(lambda d: shown() == 2)
    WebDriverWait(driver, 5).until(lambda d: folded_now() == [])
    assert fold_all().get_attribute("title") == "Collapse all groups", fold_all().get_attribute("title")
    # the columns' headings still read as they did, with the arrow in one of them
    assert [h for h in driver.execute_script("return [...document.querySelectorAll('#entry-table thead th')].filter(e => e.getBoundingClientRect().width > 0).map(e => e.textContent.trim())") if h == "Name"] == ["Name"]
    # the tick box on the heading freezes the entry in the group (with its linked copy), and unfreezes it
    box = lambda: stand_in().find_element(By.CSS_SELECTOR, "input.grp-frz")
    kept = gold()
    box().click()
    WebDriverWait(driver, 5).until(lambda d: box().is_selected())
    time.sleep(0.3)
    gcmd("gold 5"); gcmd("copy 2")
    time.sleep(0.5)
    assert gold_and_copy() == (kept, kept), (gold_and_copy(), kept)
    box().click()
    WebDriverWait(driver, 5).until(lambda d: not box().is_selected())
    time.sleep(0.3)
    gcmd("gold 6")
    time.sleep(0.4)
    assert gold() == 6, gold()

    step("a value typed into the table is set by clicking somewhere else, too")
    main = qa("#entry-table tbody tr[data-id]")[0]
    main.find_element(By.CSS_SELECTOR, "td.val").click()
    inp = main.find_element(By.CSS_SELECTOR, "td.val input")
    inp.send_keys(Keys.CONTROL, "a"); inp.send_keys("8181")
    q("#status-bar").click()  # (the bar itself: its text can be empty, and then there is nothing to click)
    WebDriverWait(driver, 5).until(lambda d: gold_and_copy() == (8181, 8181))
    WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, "#entry-table td.val input"))

    # ---- Claude uses this CaelBit, through the helper program the Claude desktop app starts.
    # The helper gets no hints: it has to find the app's settings file, port and key by itself.
    helper = subprocess.Popen([HELPER], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, bufsize=1)
    call_no = [0]
    def claude(name, args=None):
        call_no[0] += 1
        helper.stdin.write(json.dumps({"jsonrpc": "2.0", "id": call_no[0], "method": "tools/call", "params": {"name": name, "arguments": args or {}}}) + "\n")
        helper.stdin.flush()
        answer = json.loads(helper.stdout.readline())
        assert answer["id"] == call_no[0], answer
        result = answer["result"]
        return result.get("isError", False), result.get("structuredContent"), result["content"][0]["text"]
    def claude_ok(name, args=None):
        is_error, out, text = claude(name, args)
        assert not is_error, f"{name}: {text}"
        return out
    # read texts in one go: the table is redrawn while values refresh, and elements go stale
    def texts(css):
        return driver.execute_script("return [...document.querySelectorAll(arguments[0])].map(e => (e.textContent || '').trim())", css)
    def open_settings():
        open_prefs()
        dialog_at_rest()
        wait.until(lambda d: tc(d.find_element(By.CSS_SELECTOR, ".modal > h3")) == "Preferences")
        q(".prefs-cat[data-cat='security']").click()
    def close_settings():
        [b for b in qa(".modal button") if tc(b) == "Cancel"][0].click()
        WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, ".modal"))

    step("names for values: the table shows the name for a number, and a name picked from its list reaches the game")
    first_row = lambda: qa("#entry-table tbody tr[data-id]")[0]
    first_value = "#entry-table tbody tr[data-id] td.val .v"
    def edit_first():
        first_row().find_element(By.CSS_SELECTOR, "td.name").click()
        q("#btn-entry-edit").click()
        dialog_at_rest()
        wait.until(lambda d: modal_title() == "Edit entry")
    def type_value(typed):
        first_row().find_element(By.CSS_SELECTOR, "td.val").click()
        box = q("#entry-table td.val input")
        box.send_keys(Keys.CONTROL, "a"); box.send_keys(typed); box.send_keys(Keys.ENTER)
    edit_first()
    # (names without capitals: WebKitWebDriver sometimes drops Shift on the first key after a pointer action)
    for number, name in (("8181", "plenty"), ("5", "a handful")):
        q(".modal #ed-names-add").click()
        last = qa(".modal #ed-names .vn-row")[-1]
        last.find_element(By.CSS_SELECTOR, "input.vn-num").send_keys(number)
        last.find_element(By.CSS_SELECTOR, "input.vn-name").send_keys(name)
    modal_button("Save changes")
    no_modal()
    until_text(first_value, lambda t: t == "plenty")
    assert gold_and_copy() == (8181, 8181), gold_and_copy()  # (a name is only how the number is shown)
    # a click on the value offers the names, in the order of their numbers; a click on one sets its number
    first_row().find_element(By.CSS_SELECTOR, "td.val").click()
    WebDriverWait(driver, 5).until(lambda d: texts(".val-pop .pick-row .t") == ["a handful", "plenty"])
    assert texts(".val-pop .pick-row .n") == ["5", "8181"], texts(".val-pop .pick-row .n")
    driver.save_screenshot(f"{SHOTS}/09b_names_list.png")
    [r for r in qa(".val-pop .pick-row") if "a handful" in tc(r)][0].click()
    WebDriverWait(driver, 5).until(lambda d: gold_and_copy() == (5, 5))
    WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, ".val-pop"))
    until_text(first_value, lambda t: t == "a handful")
    # a name typed into the box sets its number too, and a number that has no name is still a number
    type_value("plenty")
    WebDriverWait(driver, 5).until(lambda d: gold_and_copy() == (8181, 8181))
    until_text(first_value, lambda t: t == "plenty")
    type_value("77")
    WebDriverWait(driver, 5).until(lambda d: gold_and_copy() == (77, 77))
    until_text(first_value, lambda t: t == "77")
    # the names go again and the value is put back, so the steps that follow find the table as it was
    edit_first()
    for _ in range(2):
        qa(".modal #ed-names .vn-row button")[0].click()
    assert not qa(".modal #ed-names .vn-row")
    modal_button("Save changes")
    no_modal()
    type_value("8181")
    WebDriverWait(driver, 5).until(lambda d: gold_and_copy() == (8181, 8181))
    until_text(first_value, lambda t: t == "8181")
    WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, "#entry-table td.val input, .val-pop"))

    step("Claude can't get in until it is switched on in Settings")
    assert not json.load(open(SETTINGS)).get("claude", {}).get("enabled")
    is_error, _, text = claude("caelbit_status")
    assert is_error and "Let Claude use CaelBit" in text, text
    open_settings()
    assert texts("#claude-pill") == ["Off"]
    q("#claude-toggle").click()
    WebDriverWait(driver, 10).until(lambda d: texts("#claude-pill") == ["On"])
    saved = json.load(open(SETTINGS))["claude"]
    assert saved["enabled"] is True and len(saved["token"]) >= 32, saved
    assert saved["token"] not in texts(".modal")[0], "the key isn't shown in full"
    driver.save_screenshot(f"{SHOTS}/04a_claude_on.png")
    close_settings()

    step("Claude sees the same CaelBit as the window")
    status = claude_ok("caelbit_status")
    assert status["attached"]["pid"] == info["pid"], status
    listed = claude_ok("caelbit_table_list")
    shown = texts("#entry-table tbody tr[data-id] td.name")
    assert len(listed["entries"]) == len(shown) and all(any(e["name"] in s for s in shown) for e in listed["entries"]), (listed, shown)

    step("what Claude adds and changes appears in the window by itself")
    q(".tab[data-tab=table]").click()
    rows_before = len(texts("#entry-table tbody tr[data-id]"))
    gcmd("gold 734551")
    found = claude_ok("caelbit_scan_first", {"value_type": "u32", "scan_type": "exact", "value": "734551"})
    assert found["found"] >= 2, found
    until_text("#res-count", lambda t: t.startswith("Found:"), 30)  # the window shows Claude's scan
    gcmd("gold 734600")
    narrowed = claude_ok("caelbit_scan_next", {"scan_type": "exact", "value": "734600"})
    # (the stand-in game's stack holds a few stray copies of a number it was just told, so more
    # than one address can be left; the gold itself has to be among them)
    assert 1 <= narrowed["found"] <= found["found"], (found, narrowed)
    until_text("#res-count", lambda t: t == f"Found: {narrowed['found']}", 30)
    address = next(r["address"] for r in claude_ok("caelbit_scan_results")["rows"] if int(r["address"], 16) == info["gold"])
    new_id = claude_ok("caelbit_table_add", {"address": address, "value_type": "u32", "name": "Gold found by Claude"})["id"]
    WebDriverWait(driver, 5).until(lambda d: len(d.find_elements(By.CSS_SELECTOR, "#entry-table tbody tr[data-id]")) == rows_before + 1)
    assert any("Gold found by Claude" in t for t in texts("#entry-table tbody tr[data-id] td.name"))
    claude_ok("caelbit_table_set_value", {"ids": [new_id], "value": "4242"})
    assert gold() == 4242
    WebDriverWait(driver, 5).until(lambda d: texts(f"#entry-table tbody tr[data-id='{new_id}'] td.val") == ["4242"])
    claude_ok("caelbit_table_freeze", {"ids": [new_id], "on": True})
    gcmd("gold 5"); time.sleep(0.5)
    assert gold() == 4242, "frozen by Claude"
    claude_ok("caelbit_table_freeze", {"ids": [new_id], "on": False})
    driver.save_screenshot(f"{SHOTS}/04b_claude_entry.png")
    claude_ok("caelbit_table_delete", {"ids": [new_id]})
    WebDriverWait(driver, 5).until(lambda d: len(d.find_elements(By.CSS_SELECTOR, "#entry-table tbody tr[data-id]")) == rows_before)

    step("the Log says what Claude did")
    q(".tab[data-tab=log]").click()
    def claude_lines():
        return driver.execute_script("return [...document.querySelectorAll('.log-line')].filter(l => l.querySelector('.s').textContent === 'Claude').map(l => l.querySelector('.x').textContent)")
    WebDriverWait(driver, 5).until(lambda d: any("4242" in l for l in claude_lines()))
    lines = claude_lines()
    assert any("First scan" in l for l in lines) and any("Gold found by Claude" in l for l in lines), lines
    driver.save_screenshot(f"{SHOTS}/04c_claude_log.png")

    step("switching it off shuts Claude out again")
    open_settings()
    q("#claude-toggle").click()
    WebDriverWait(driver, 10).until(lambda d: texts("#claude-pill") == ["Off"])
    close_settings()
    is_error, _, text = claude("caelbit_status")
    assert is_error and "Let Claude use CaelBit" in text, text
    helper.stdin.close()
    assert helper.wait(timeout=5) == 0

    step("log shows what happened")
    q(".tab[data-tab=log]").click()
    WebDriverWait(driver, 5).until(lambda d: any("Attached to testtarget" in tc(l) for l in d.find_elements(By.CSS_SELECTOR, ".log-line")))
    driver.save_screenshot(f"{SHOTS}/04_log.png")

    step("the table offered for the game comes with an extension: CaelBit asks, then turns it on")
    q(".tab[data-tab=table]").click()
    q("#btn-detach").click()
    until_text("#proc-label", lambda t: t == "Choose a program…")
    choose_game()
    modal_button("Open table")
    # the table in the window has changes that aren't saved: CaelBit asks about those first
    wait.until(lambda d: modal_title() in ("Unsaved changes", "Turn on this table's extension?"))
    if modal_title() == "Unsaved changes":
        modal_button("Continue without saving")
    wait.until(lambda d: modal_title() == "Turn on this table's extension?")
    until_text("#table-name", lambda t: t.lower() == "example game")
    # the table came out of the zip: its version is shown after its name
    assert texts("#table-version") == ["· v1"], texts("#table-version")
    # the question has a row for the extension, by the name the table gives it, with a tick box
    # that is ticked and can't be unticked, because the table says it needs this one
    assert texts(".ext-ask-row b") == ["Example helpers"], texts(".ext-ask-row b")
    assert "The table needs this one." in texts(".ext-ask-row .about")[0], texts(".ext-ask-row .about")
    box = driver.execute_script("const b = document.querySelector('.ext-ask-row input'); return [b.checked, b.disabled];")
    assert box == [True, True], box
    assert texts("#tab-ext-n") == ["0/1"], "nothing is on before the answer"
    assert json.load(open(SETTINGS)).get("extensions_on_open") in (None, "ask")
    driver.save_screenshot(f"{SHOTS}/04d_ext_question.png")
    q("#ext-always").click()
    modal_button("Turn on")
    no_modal()
    until_text("#tab-ext-n", lambda t: t == "1/1")
    assert "active" in q(".tab[data-tab=table]").get_attribute("class"), "the Table tab stays in front"
    # the table opened with every group folded: its two headings, and the one entry in no group
    assert sorted(folded_now()) == ["player", "world"], folded_now()
    # (counted here in full: names such as `shown` belong to whichever step used them last)
    opened_rows = (len(qa("#entry-table tr.group")), len(qa("#entry-table tbody tr[data-id]")))
    assert opened_rows == (2, 1), opened_rows
    assert q("#btn-fold-all").get_attribute("title") == "Expand all groups"
    driver.save_screenshot(f"{SHOTS}/04d2_table_opens_folded.png")
    # the tick box changed the setting, in the settings file
    # (CaelBit writes the file once for the setting and once more for the choice; a moment in
    # which the file is half written reads as nothing yet)
    def settings_now():
        try:
            return json.load(open(SETTINGS))
        except ValueError:
            return {}
    WebDriverWait(driver, 5).until(lambda d: settings_now().get("extensions_on_open") == "on")
    # what was chosen for this table's extension is remembered there too, under the table's name
    WebDriverWait(driver, 5).until(lambda d: settings_now().get("table_extensions"))
    kept = settings_now().get("table_extensions")
    assert len(kept) == 1 and kept[0]["table"] == "Example game" and kept[0]["extensions"]["example-extension.rhai"]["on"] is True, kept
    # the Log says which file was opened and which version of the table it is, and which extension was turned on
    q(".tab[data-tab=log]").click()
    WebDriverWait(driver, 5).until(lambda d: any("Turned on the extension that came with the table: Example helpers" in t for t in texts(".log-line .x")))
    assert any(t.startswith("Opened ") and "example-table-v1.zip, version 1 (7 entries)" in t for t in texts(".log-line .x")), texts(".log-line .x")[-8:]
    # nothing was unpacked: the folder still holds the zip and nothing else
    assert os.listdir(os.path.dirname(EXAMPLE_TABLE)) == ["example-table-v1.zip"], os.listdir(os.path.dirname(EXAMPLE_TABLE))

    step("the example extension's sections are blocks of their own in the Extensions tab")
    q(".tab[data-tab=ext]").click()
    WebDriverWait(driver, 5).until(lambda d: texts(".ext-card .ext-section-title") == ["Gold", "Health"])
    assert texts(".ext-card .pill") == ["On"], texts(".ext-card .pill")
    # the card: the name the table gives the extension, its line about it, and where the script
    # is (its name inside the one-file table, and the file)
    assert texts(".ext-card .ext-head .name") == ["Example helpers"], texts(".ext-card .ext-head .name")
    assert texts(".ext-card .ext-about") == ["Finds the player, and adds buttons for gold and health. The table needs this one."], texts(".ext-card .ext-about")
    assert texts(".ext-card .ext-head .path") == ["example-extension.rhai in " + EXAMPLE_TABLE], texts(".ext-card .ext-head .path")
    # the status line comes before the first section; each section holds its own controls
    shape = driver.execute_script("""
        const card = document.querySelector('.ext-card');
        const kinds = el => [...el.children].map(c => c.matches('button') ? 'button' : c.matches('label.check') ? 'switch' : c.matches('.ctl-num') ? 'number' : c.matches('.ctl-label') ? 'line' : c.matches('.ctl-pick') ? 'picker' : c.className);
        return {
            top: [...card.children].filter(c => c.matches('.ext-controls')).map(kinds),
            sections: [...card.querySelectorAll('.ext-section')].map(s => kinds(s.querySelector('.ext-controls'))),
        };""")
    assert shape == {"top": [["line"]], "sections": [["button", "number"], ["switch", "picker"]]}, shape
    driver.save_screenshot(f"{SHOTS}/04e_ext_sections.png")

    step("readmes: the example table and its extension each come with one, shown out of the one-file table")
    # (the real reader and the real window: the Markdown in the zip becomes headings, lists and text)
    assert texts(".ext-card .ext-head button")[0] == "Readme", texts(".ext-card .ext-head button")
    q(".ext-card .ext-readme").click()
    wait.until(lambda d: modal_title() == "Readme: Example helpers")
    assert texts(".modal .readme-file") == ["example-extension.md"], texts(".modal .readme-file")
    assert texts(".modal .readme h1") == ["Example helpers"], texts(".modal .readme h1")
    assert texts(".modal .readme h2") == ["Before you use it", "Gold", "Health", "What the table needs it for"], texts(".modal .readme h2")
    assert len(qa(".modal .readme ol > li")) == 2 and len(qa(".modal .readme ul > li")) == 4, (len(qa(".modal .readme ol > li")), len(qa(".modal .readme ul > li")))
    assert 'readme = "example-extension.md"' in texts(".modal .readme pre")[-1], texts(".modal .readme pre")
    assert not qa(".modal .readme a, .modal .readme img, .modal .readme script")
    driver.save_screenshot(f"{SHOTS}/04f_readme.png")
    modal_button("Close")
    no_modal()
    # the table's own, from the button next to its name. It has a link: text, its address, and a
    # button that copies the address. Nothing in it is a link the window could follow.
    assert q("#btn-table-readme").is_displayed()
    q("#btn-table-readme").click()
    wait.until(lambda d: modal_title() == "Readme: Example game")
    assert texts(".modal .readme h1") == ["Example game"], texts(".modal .readme h1")
    assert texts(".modal .readme .rd-addr") == ["https://example.com/"], texts(".modal .readme .rd-addr")
    assert texts(".modal .readme .rd-copy") == ["Copy address"], texts(".modal .readme .rd-copy")
    assert not qa(".modal .readme a")
    modal_button("Close")
    no_modal()
    # nothing was unpacked to show them: the folder still holds the zip and nothing else
    assert os.listdir(os.path.dirname(EXAMPLE_TABLE)) == ["example-table-v1.zip"], os.listdir(os.path.dirname(EXAMPLE_TABLE))

    step("the example extension's picker: its list opens, typing narrows it, and a pick reaches the script")
    picker_shows = lambda: texts(".ext-card .pick-btn .pick-text")
    assert texts(".ext-card .ctl-pick .pick-label") == ["at"], texts(".ext-card .ctl-pick .pick-label")
    # the script has a function for what the button shows, so it says 100 before anything is picked
    WebDriverWait(driver, 5).until(lambda d: picker_shows() == ["100"])
    q(".ext-card .pick-btn").click()
    # the rows come from the script. (The stand-in game isn't the game the example is written
    # for, so the list has its three amounts and no "what it is now".)
    WebDriverWait(driver, 5).until(lambda d: texts(".pick-pop .pick-count") == ["3 to choose from"])
    assert texts(".pick-pop .pick-row .t") == ["50", "100", "200"], texts(".pick-pop .pick-row .t")
    assert texts(".pick-pop .pick-row .n") == ["half", "full", "double"], texts(".pick-pop .pick-row .n")
    assert texts(".pick-pop .pick-row.active .t") == ["100"], "the list opens at the row that is chosen"
    # the keyboard is in the search box
    WebDriverWait(driver, 5).until(lambda d: d.execute_script("return document.activeElement ? document.activeElement.className : ''") == "pick-search")
    # a word typed is looked for in the notes too
    q(".pick-pop .pick-search").send_keys("dou")
    WebDriverWait(driver, 5).until(lambda d: texts(".pick-pop .pick-count") == ["1 of 3 matches"])
    assert texts(".pick-pop .pick-row .t") == ["200"]
    driver.save_screenshot(f"{SHOTS}/04f_ext_picker.png")
    q(".pick-pop .pick-search").send_keys(Keys.ENTER)
    WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, ".pick-pop"))
    # the script was handed the row's key, and says what the button shows now
    WebDriverWait(driver, 5).until(lambda d: picker_shows() == ["200"])
    # with the mouse: open the list again and click a row
    q(".ext-card .pick-btn").click()
    WebDriverWait(driver, 5).until(lambda d: texts(".pick-pop .pick-count") == ["3 to choose from"])
    [r for r in qa(".pick-pop .pick-row") if tc(r).startswith("50")][0].click()
    WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, ".pick-pop"))
    WebDriverWait(driver, 5).until(lambda d: picker_shows() == ["50"])
    # Esc closes the list without picking
    q(".ext-card .pick-btn").click()
    WebDriverWait(driver, 5).until(lambda d: texts(".pick-pop .pick-count") == ["3 to choose from"])
    q(".pick-pop .pick-search").send_keys(Keys.ESCAPE)
    WebDriverWait(driver, 5).until(lambda d: not d.find_elements(By.CSS_SELECTOR, ".pick-pop"))
    assert picker_shows() == ["50"]
    # the script wrote a line for each of the two picks
    q(".tab[data-tab=log]").click()
    WebDriverWait(driver, 5).until(lambda d: [t for t in texts(".log-line .x") if t.startswith("Health will be held at")] == ["Health will be held at 200", "Health will be held at 50"])
    q(".tab[data-tab=table]").click()

    step("the game closing detaches")
    game.stdin.write("quit\n"); game.stdin.flush(); game.wait(timeout=5)
    until_text("#proc-label", lambda t: t == "Choose a program…", 10)
    q(".tab[data-tab=table]").click()
    WebDriverWait(driver, 5).until(lambda d: tc(d.find_element(By.CSS_SELECTOR, "#entry-table tbody tr[data-id] td.val")) == "—")
    driver.save_screenshot(f"{SHOTS}/05_detached.png")
    ok = True
except Exception:
    if driver:
        try:
            driver.save_screenshot(f"{SHOTS}/failure.png")
            print("log:", driver.execute_script("return [...document.querySelectorAll('.log-line')].slice(-5).map(l => l.textContent)"))
            print("toasts:", driver.execute_script("return [...document.querySelectorAll('.toast')].map(t => t.textContent)"))
        except Exception as e2:
            print("could not capture failure details:", e2)
    raise
finally:
    if driver:
        try:
            driver.quit()
        except Exception:
            pass
    driver_proc.terminate()
    xvfb.terminate()
    if "helper" in globals() and helper.poll() is None:
        helper.kill()
    if game.poll() is None:
        game.kill()
print("E2E PASSED" if ok else "E2E FAILED")
sys.exit(0 if ok else 1)
