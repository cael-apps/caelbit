// A stand-in for the Rust side so the window can be tested in a normal browser.
(() => {
  const listeners = {};
  const logLines = [];
  let logSeq = 0;
  const log = (level, text, source = 'CaelBit') => logLines.push({ seq: ++logSeq, time_ms: Date.now(), source, level, text });
  log('info', 'CaelBit started');

  const M = {
    attached: null,
    job: null,
    jobSeq: 0,
    scan: null, // {vt, count, passes, base}
    table: { name: 'Untitled table', version: null, process: null, notes: null, path: null, one_file: false, dirty: false, lists: [], entries: [] },
    nextId: 1,
    // which file "the user picks" in table_open: null = Crimson Desert, 'party' = groups inside
    // groups, 'packed' = a one-file table (a zip) with three extensions, 'packed4' = the next
    // version of that table, in a file of another name, with one script changed
    openFile: null,
    pointers: { paths: [], target: null, vt: 'u32' },
    exts: [],
    gold: 734551,
    calls: [],
    journal: [], // changes that can be undone: { id, items: [{ entry, addr, old }] }
    changeSeq: 0,
    mem: new Map(), // bytes written through the memory viewer / scan results
    ptrDirty: false,
    // table_extensions: for each table (by its name and program), what was last chosen for each
    // of its extensions, by the file the table lists it under: { on, text }
    settings: { ask_attach_on_open: true, ask_open_on_attach: true, tables: {}, freeze_ms: 100, refresh_ms: 300, extensions_on_open: 'ask', columns: null, on_top: localStorage.getItem('caelbit-mock-settings-on-top') === 'true', table_extensions: [], theme_mode: 'system', color_theme: 'default', ui_font: 'default', mono_font: 'default', boost_contrast: false, backdrop_blur: false, gpu_acceleration: false, show_ram_metrics: false, language: 'system', zoom_percent: 100 },
    systemLocale: 'en-US',
    i18nStrings: null,
    i18nWarnings: [],
    i18nExportCancel: false,
    systemDark: null,
    fullscreen: false,
    windowTitle: 'CaelBit',
    themes: [
      { id: 'default', name: 'Default', is_user: false, css: null },
      { id: 'catppuccin', name: 'Catppuccin', is_user: false, css: null },
      { id: 'dracula', name: 'Dracula', is_user: false, css: null },
      { id: 'github', name: 'GitHub', is_user: false, css: null },
      { id: 'gruvbox', name: 'Gruvbox', is_user: false, css: null },
      { id: 'high-contrast', name: 'High Contrast', is_user: false, css: null },
      { id: 'nord', name: 'Nord', is_user: false, css: null },
      { id: 'one-dark', name: 'One Dark', is_user: false, css: null },
      { id: 'paper', name: 'Paper', is_user: false, css: null },
      { id: 'sepia', name: 'Sepia', is_user: false, css: null },
      { id: 'solarized', name: 'Solarized', is_user: false, css: null },
      { id: 'tokyo-night', name: 'Tokyo Night', is_user: false, css: null },
    ],
    customCss: '',
    ram: { app_bytes: 14 * 1024 * 1024, webview_bytes: 28 * 1024 * 1024, total_bytes: 42 * 1024 * 1024, webview_processes: 3 },
    updateResult: { status: 'up_to_date', current_version: '0.19.0', latest_version: 'v0.19.0', release_url: 'https://github.com/cael-apps/caelbit/releases/tag/v0.19.0', message: 'You are up to date (v0.19.0).', retry_after_secs: 300 },
    pendingDrop: null,
    tableOpenFails: false,
    extBroken: false, // true: the Crimson Desert table also lists a script that can't be read
    valueReads: 0, // how many times the window asked for the table's values
    savedPtr: null, // what pointer_save wrote
    reads: 0,
    claude: { enabled: false, port: 47821, token: '' }, // the "Let Claude use CaelBit" settings
    extRev: 0, // counts changes made from outside the window (by Claude)
    tablesOpened: 0, // counts tables opened from outside the window
    windowBusy: false, // what the window said last: a dialog is open, or a value is being typed
  };
  window.__MOCK = M;
  M.log = log; // (a test writes a line to the Log with it)

  // ---- which columns the table of entries shows, in which order, and how wide the user dragged
  // them. Like the real back end: names that aren't columns are dropped, Name is always shown, the
  // order has every column once (one it doesn't name goes behind its usual neighbour), and widths
  // are whole pixels between 40 and 2000 (none for Freeze).
  // The browser's localStorage plays the settings file here, so that loading the page again is
  // "CaelBit starts again" for the columns. Whatever is in there is read the way the real back end
  // reads the file: as far as it makes sense.
  const COLUMNS = ['freeze', 'name', 'type', 'value', 'address', 'hotkeys', 'notes'];
  const USUAL_COLUMNS = ['freeze', 'name', 'type', 'value', 'notes'];
  const USUAL_BEFORE = ['freeze', 'name', 'value', 'notes']; // until 0.12.1, when there was no order
  const COLUMNS_FILE = 'caelbit-mock-settings-columns';
  function tidyColumns(shown, order, widths) {
    const all = [...new Set(order.filter(c => COLUMNS.includes(c)))];
    COLUMNS.forEach((c, i) => { if (!all.includes(c)) all.splice(i ? all.indexOf(COLUMNS[i - 1]) + 1 : 0, 0, c); });
    const out = { shown: all.filter(c => c === 'name' || shown.includes(c)), order: all, widths: {} };
    for (const [name, w] of Object.entries(widths)) {
      if (name !== 'freeze' && COLUMNS.includes(name) && typeof w === 'number' && Number.isFinite(w)) out.widths[name] = Math.max(40, Math.min(2000, Math.round(w)));
    }
    return out;
  }
  function readColumns(text) {
    let any = null;
    try { any = JSON.parse(text); } catch (e) { /* not there, or not JSON */ }
    const obj = any && typeof any === 'object' && !Array.isArray(any) ? any : {};
    let shown = Array.isArray(obj.shown) ? obj.shown.filter(n => typeof n === 'string') : USUAL_COLUMNS;
    if (!Array.isArray(obj.order) && shown.join() === USUAL_BEFORE.join()) shown = USUAL_COLUMNS;
    const widths = obj.widths && typeof obj.widths === 'object' && !Array.isArray(obj.widths) ? obj.widths : {};
    return tidyColumns(shown, Array.isArray(obj.order) ? obj.order : [], widths);
  }
  M.settings.columns = readColumns(localStorage.getItem(COLUMNS_FILE));

  // Port 47822 plays "another program is already using this port".
  const CLAUDE_BUSY_PORT = 47822;
  const newKey = () => Array.from({ length: 48 }, () => '0123456789abcdef'[Math.floor(Math.random() * 16)]).join('');
  const claudeInfo = () => {
    const c = M.claude;
    const busy = c.enabled && c.port === CLAUDE_BUSY_PORT;
    const address = `http://127.0.0.1:${c.port}/mcp`;
    return {
      enabled: c.enabled, running: c.enabled && !busy, port: c.port, token: c.token, address,
      command: c.token ? `claude mcp add --scope user --transport http caelbit ${address} --header "Authorization: Bearer ${c.token}"` : '',
      error: busy ? `CaelBit couldn't listen for Claude on port ${c.port}: Address already in use. Another program may be using that port; choose a different one in Settings.` : null,
    };
  };
  // What the Claude connection does when Claude adds an entry: the table changes without the
  // window having asked for it, a line goes to the Log, and the status counts the change.
  M.claudeDoes = () => {
    M.table.entries.push({ id: M.nextId++, entry: { name: 'Found by Claude', type: 'u32', address: '1F2A3B4C5D0' }, frozen: false });
    M.table.dirty = true;
    log('info', 'Added "Found by Claude" to the table', 'Claude');
    M.extRev++;
  };

  // Claude opens a table: the one M.openFile names. What is chosen for its extensions stays with
  // the person, so none is turned on here.
  M.claudeOpens = () => {
    if (M.windowBusy) return false;
    CMD.table_open();
    for (const x of M.exts) x.enabled = false;
    log('info', `Opened the table "${M.table.name}"`, 'Claude');
    M.tablesOpened++;
    M.extRev++;
    return true;
  };
  // Claude turns an extension on or off
  M.claudeSwitches = (index, on) => {
    M.exts[index].enabled = on;
    log('info', `Turned ${on ? 'on' : 'off'} the extension "${M.exts[index].name}"`, 'Claude');
    M.extRev++;
  };

  const procs = [
    { pid: 4120, name: 'CrimsonDesert.exe' }, { pid: 880, name: 'explorer.exe' },
    { pid: 9932, name: 'notepad.exe' }, { pid: 15012, name: 'steam.exe' },
    { pid: 7001, name: 'Wrath.exe', engine: 'Unity (Mono)' }, // a game whose engine CaelBit recognises
  ];

  function runJob(kind, ms, total, done) {
    const seq = ++M.jobSeq;
    const started = Date.now();
    M.job = { kind, running: true, done: 0, total, stage: kind === 'scan' ? 'Scanning' : 'Reading memory for pointers', error: null, message: null, elapsed_ms: 0, seq, started, cancel: false };
    const tick = () => {
      const j = M.job;
      if (!j || j.seq !== seq) return;
      const t = Date.now() - started;
      j.elapsed_ms = t;
      j.done = Math.min(total, Math.round(total * t / ms));
      if (j.cancel) { j.running = false; j.error = 'Cancelled'; return; }
      if (t >= ms) { j.running = false; j.message = done(); return; }
      setTimeout(tick, 50);
    };
    setTimeout(tick, 50);
  }

  const BASE = 0x1F2A3B4C000;
  function rowsFor(start, count) {
    const out = [];
    const n = Math.min(count, M.scan.count - start);
    for (let i = 0; i < n; i++) {
      const addr = (i + start) < 3 ? 0x7FF6A1000000 + 0x1234 + (i + start) * 0x10 : BASE + (i + start) * 0x40;
      const inMod = addr >= 0x7FF6A1000000 && addr < 0x7FF6A2000000;
      const prev = String(M.scan.prevVal);
      const value = (i + start) % 7 === 0 ? String(M.scan.prevVal + 1) : prev;
      out.push({ addr, place: inMod ? `CrimsonDesert.exe+0x${(addr - 0x7FF6A1000000).toString(16).toUpperCase()}` : '0x' + addr.toString(16).toUpperCase(), value, prev });
    }
    return out;
  }

  // ---- fake memory: two readable areas; the table entries' values live at 1F2A3B4C5D0 + id*8
  const MOD = { name: 'CrimsonDesert.exe', base: 0x7FF6A1000000, size: 0x1000000 };
  const HEAP = [0x1F2A3B40000, 0x1F2A3B60000];
  const ENTRY_BASE = 0x1F2A3B4C5D0;
  const TIMER = 0x1F2A3B4C700; // a u32 that keeps counting (to see changes flash)
  const PTR = 0x1F2A3B4C710; // 8 bytes: an address in the game file
  const PTR_TO = MOD.base + 0x1234;
  const readable = a => (a >= HEAP[0] && a < HEAP[1]) || (a >= MOD.base && a < MOD.base + MOD.size);
  const u32le = v => [v & 255, (v >>> 8) & 255, (v >>> 16) & 255, (v >>> 24) & 255];
  function memByte(a) {
    if (M.mem.has(a)) return M.mem.get(a);
    const d = a - ENTRY_BASE;
    if (d >= 0 && d % 8 < 4) {
      const e = M.table.entries.find(x => x.id === Math.floor(d / 8));
      if (e) { const n = Number(e.value ?? M.gold); if (Number.isFinite(n)) return u32le(n >>> 0)[d % 8]; }
    }
    if (a >= TIMER && a < TIMER + 4) return u32le(Math.floor(Date.now() / 400))[a - TIMER];
    if (a >= PTR && a < PTR + 8) { const v = BigInt(PTR_TO); return Number((v >> BigInt(8 * (a - PTR))) & 255n); }
    if (a >= MOD.base && a < MOD.base + 0x40) return [0x4D, 0x5A, 0x90, 0, 3, 0, 0, 0][(a - MOD.base) % 8]; // "MZ" header
    return (a % 64) === 32 ? 0x48 : 0; // mostly zeros, with a little texture
  }
  const placeOf = a => (a >= MOD.base && a < MOD.base + MOD.size) ? `CrimsonDesert.exe+0x${(a - MOD.base).toString(16).toUpperCase()}` : '0x' + a.toString(16).toUpperCase();
  function parseHexBytes(text) {
    const out = [];
    for (const tok of String(text).trim().split(/\s+/)) {
      const t = tok.replace(/^0x/i, '');
      if (!t || t.length % 2 || !/^[0-9a-f]+$/i.test(t)) throw `"${tok}" isn't a list of hex bytes`;
      for (let i = 0; i < t.length; i += 2) out.push(parseInt(t.slice(i, i + 2), 16));
    }
    return out;
  }
  function encode(vt, text) {
    if (vt === 'bytes') return parseHexBytes(text);
    const n = Number(String(text).replace(/,/g, ''));
    if (!Number.isFinite(n)) throw `"${text}" isn't a number`;
    const size = { u8: 1, i8: 1, u16: 2, i16: 2, u32: 4, i32: 4, f32: 4, u64: 8, i64: 8, f64: 8 }[vt] || 4;
    const dv = new DataView(new ArrayBuffer(8));
    if (vt === 'f32') dv.setFloat32(0, n, true);
    else if (vt === 'f64') dv.setFloat64(0, n, true);
    else if (size === 8) dv.setBigUint64(0, BigInt.asUintN(64, BigInt(Math.trunc(n))), true);
    else if (!Number.isInteger(n)) throw `"${text}" isn't a whole number`;
    else dv.setUint32(0, n >>> 0, true);
    return Array.from(new Uint8Array(dv.buffer, 0, size));
  }
  function record(items) {
    if (!items.length) return null;
    const id = ++M.changeSeq;
    M.journal.push({ id, items });
    return id;
  }
  function writeBack(items) {
    for (const it of [...items].reverse()) {
      if (it.entry != null) { const e = M.table.entries.find(x => x.id === it.entry); if (e) e.value = it.old; }
      else it.old.forEach((b, i) => M.mem.set(it.addr + i, b));
    }
    return null;
  }

  function remember() {
    if (!M.table.path) return;
    for (const prog of [M.table.process, M.attached && M.attached.name]) if (prog) M.settings.tables[prog.toLowerCase()] = M.table.path;
  }

  // A group name is a path, like the real back end reads it: parts separated by "/", spaces around
  // a part ignored, empty parts dropped; written the usual way it is "Character 1 / Abilities".
  const groupPath = name => String(name || '').split('/').map(s => s.trim()).filter(Boolean).join(' / ');

  // ---- what the script with pickers works on: the items the game has, and the ones the player has.
  // 5,000 items to get, each with a name and a note (its kind and how rare it is)...
  const ITEM_KINDS = ['Potion', 'Scroll', 'Wand', 'Oil', 'Elixir'];
  const ITEM_POWERS = ['Greater', 'Lesser', 'Mass', 'Quick', 'Lasting', 'Hidden', 'Bright', 'Silent', 'Iron', 'Swift'];
  const ITEM_EFFECTS = ['Healing', 'Strength', 'Flight', 'Shielding', 'Fire'];
  const ITEM_GRADES = ['I', 'II', 'III', 'IV', 'V', 'VI', 'VII', 'VIII', 'IX', 'X', 'XI', 'XII', 'XIII', 'XIV', 'XV', 'XVI', 'XVII', 'XVIII', 'XIX', 'XX'];
  const ITEM_RARITY = ['common', 'uncommon', 'rare', 'epic'];
  const GAME_ITEMS = [];
  // Rows with a second line: more of them than fit, one that can't be picked, one with no second
  // line, and one whose second line is too long for the list.
  const LEVELS_EXPLAINED = [
    ['Story', 'Story', 'easy', 'Half the damage, no traps'],
    ['Normal', 'Normal', '', 'The game as it was meant'],
    ['Hard', false, 'after the first win', 'Twice the damage'],
    ['Custom', 'Custom'],
    ['Unfair', 'Unfair', 'hard', 'Three times the damage, more enemies in every fight, traps that nobody sees, no saving in a dungeon, and shops that ask double'],
    ...Array.from({ length: 30 }, (_, i) => [`Level ${i + 1}`, `Level ${i + 1}`, 'made by players', `Enemies have ${(i + 1) * 10} more health`]),
  ];
  for (const kind of ITEM_KINDS) for (const power of ITEM_POWERS) for (const effect of ITEM_EFFECTS) {
    ITEM_GRADES.forEach((grade, g) => GAME_ITEMS.push({ name: `${kind} of ${power} ${effect} ${grade}`, note: `${kind.toLowerCase()} · ${ITEM_RARITY[g % 4]}` }));
  }
  // ...and 300 of them in the player's bags, each a stack of a few
  const newBags = () => Array.from({ length: 300 }, (_, i) => ({ name: GAME_ITEMS[i * 16 + 3].name, count: 1 + (i % 9) }));
  const MAX_PICKER_ROWS = 20000; // the most rows a list shows, as in the real back end

  // The functions of the script with pickers, by the names the script gave them. Rows are what a
  // script returns: a text, or [text, key], or [text, key, note].
  const PICKER_SCRIPT = {
    // every time the list is opened: what is in the bags at that moment
    yours: x => x.bags.map((it, i) => [it.name, i, `x${it.count}`]),
    // (with x.manyRows the game has more items than a list shows)
    to_get: x => (x.manyRows ? Array.from({ length: 20003 }, (_, i) => [`Trinket ${i + 1}`, i]) : GAME_ITEMS.map((it, i) => [it.name, i, it.note])),
    // (x.noLevels: a list with nothing in it. x.someOff: a list with rows that can't be picked,
    // the first one among them: they have false for their key.
    // x.twoLines: a list whose rows have a second line.)
    levels: x => (x.noLevels ? [] : x.twoLines ? LEVELS_EXPLAINED : x.someOff ? [['Easy', false, 'too late for that'], 'Story', ['Normal', false, 'Story is on'], ['Hard', false], 'Unfair'] : ['Story', 'Normal', 'Hard']),
    chose_yours: (x, key) => { x.have = key; },
    chose_to_get: (x, key) => { x.want = key; },
    chose_level: (x, key) => { x.level = key; log('info', `Difficulty is now ${key}`, extName(x)); },
    // what the first picker shows: the item in that place of the bags, whatever it is now
    yours_text: x => (x.have == null ? '' : x.bags[x.have].name),
    replace: x => {
      if (x.have == null || x.want == null) { log('warn', 'Choose an item of yours and an item to get first.', extName(x)); return; }
      const was = x.bags[x.have].name;
      x.bags[x.have].name = (x.manyRows ? `Trinket ${x.want + 1}` : GAME_ITEMS[x.want].name);
      log('info', `Replaced ${was} with ${x.bags[x.have].name}`, extName(x));
    },
  };
  // how the real back end calls a picker in an error line
  const pickerName = c => (c.label.trim() ? `the list for "${c.label.trim()}"` : `list #${c.id}`);

  // The controls an extension that is on has added, in the order its script added them; a
  // control's id is its place in the list, as in the real back end. With `x.sections` the script
  // is one that calls ui_section: a line before the first section, then two sections. With
  // `x.pickers` it is one that calls ui_picker: "Replace [an item of yours] with [an item to
  // get]" and a button in one section, and a small choice next to a switch in another.
  function controlsOf(x) {
    const button = { kind: 'button', label: 'Max silver', callback: 'max_silver' };
    const toggle = { kind: 'toggle', label: 'Infinite stamina', callback: 'set_stamina', on: x.on };
    const number = { kind: 'number', label: 'Silver', callback: 'set_silver', value: String(M.gold) };
    const label = { kind: 'label', label: 'Presses', getter: 'presses', text: String(x.count) };
    const section = title => ({ kind: 'section', label: title });
    // a picker with a text function shows what that says; one without, the row picked last
    const picker = (label, rows, callback, getter) => ({ kind: 'picker', label, rows, callback, getter: getter || null, text: getter ? String(PICKER_SCRIPT[getter](x)) : (x.picked[callback] || '') });
    let list = [button, toggle, number, label];
    if (x.sections) list = [label, section('Silver'), button, number, section('Stamina'), toggle];
    if (x.pickers) {
      list = [label, section('Replace an item'), picker('Replace', 'yours', 'chose_yours', 'yours_text'), picker('with', 'to_get', 'chose_to_get'),
        { kind: 'button', label: 'Replace', callback: 'replace' }, section('Game'), toggle, picker('Difficulty', 'levels', 'chose_level')];
    }
    return list.map((c, id) => Object.assign({ id }, c));
  }

  // ---- extensions. The script "my_script.rhai" plays one that can't be read (a syntax error).
  // An extension is called by the name the table gives it, or else by its file's name without
  // the ending. `text` plays the script's text (the real back end keeps a fingerprint of it with
  // a choice; here the text itself is kept). `gives`: the names the script gives CaelBit while it
  // is on (register_symbol), which table entries can start from.
  const extName = x => x.name || x.file.replace(/\.rhai$/, '');
  // Sample readmes, each with the pieces the real back end reads its Markdown into. They are
  // made by the real reader and kept in readme-samples.json (a Rust test fails when they are no
  // longer what the reader gives); the test's runner hands them to the page.
  const sanitizeColorTheme = raw => {
    const clean = String(raw || '').trim().toLowerCase();
    return /^[a-z0-9_-]{1,64}$/.test(clean) ? clean : 'default';
  };
  const DEFAULT_MOCK_LOCALES = [
    { code: 'en-US', name: 'English (US)', native_name: 'English (US)', dir: 'ltr', fallback: null, source: 'builtin' },
    { code: 'en-GB', name: 'English (UK)', native_name: 'English (UK)', dir: 'ltr', fallback: 'en-US', source: 'builtin' },
    { code: 'ar', name: 'Arabic', native_name: 'العربية', dir: 'rtl', fallback: 'en-US', source: 'builtin' },
    { code: 'uk', name: 'Ukrainian', native_name: 'Українська', dir: 'ltr', fallback: 'en-US', source: 'builtin' },
    { code: 'ja', name: 'Japanese', native_name: '日本語', dir: 'ltr', fallback: 'en-US', source: 'builtin' },
  ];
  const MOCK_LOCALES = Array.isArray(window.__MOCK_LOCALES_META) && window.__MOCK_LOCALES_META.length
    ? window.__MOCK_LOCALES_META
    : DEFAULT_MOCK_LOCALES;
  function localeFallbackChain(code, allMeta) {
    const byCode = new Map(allMeta.map(l => [l.code, l]));
    const chain = [];
    const seen = new Set();
    let cur = code;
    while (cur && !seen.has(cur) && chain.length < 8) {
      seen.add(cur);
      chain.push(cur);
      const entry = byCode.get(cur);
      cur = entry && entry.fallback ? entry.fallback : null;
    }
    if (!seen.has('en-US')) chain.push('en-US');
    return chain.reverse();
  }
  function sanitizeConfigLanguage(raw) {
    if (typeof raw !== 'string') return 'system';
    const trimmed = raw.trim();
    if (!trimmed || trimmed.length > 35) return 'system';
    if (trimmed.toLowerCase() === 'system') return 'system';
    const normalized = trimmed.replace(/_/g, '-');
    if (!/^[A-Za-z]{2,3}(?:-[A-Za-z0-9]{2,8})*$/.test(normalized)) return 'system';
    const canonical = normalized
      .split('-')
      .map((p, i) => (i === 0 ? p.toLowerCase() : p.length === 2 ? p.toUpperCase() : p.length === 4 ? p[0].toUpperCase() + p.slice(1).toLowerCase() : p.toLowerCase()))
      .join('-');
    const lower = canonical.toLowerCase();
    if (lower === 'no') return 'nb';
    if (lower === 'zh-hans') return 'zh-CN';
    if (lower === 'zh-hk' || lower === 'zh-hant') return 'zh-TW';
    return canonical;
  }
  function i18nBootPayload() {
    const config_language = sanitizeConfigLanguage(M.settings.language);
    const system_locale = sanitizeConfigLanguage(M.systemLocale) === 'system' ? 'en-US' : sanitizeConfigLanguage(M.systemLocale);
    const requested = config_language === 'system' ? system_locale : config_language;
    const match = MOCK_LOCALES.find(l => l.code === requested) || MOCK_LOCALES[0];
    const baseStrings = {
      'common.prefs.title': 'Preferences',
      'common.prefs.language.tab': 'Language',
      'common.prefs.language.heading': 'Language',
      'common.prefs.language.label': 'Display language',
      'common.prefs.language.system_default': 'System default ({locale})',
      'common.prefs.language.badge_custom': 'Custom',
      'common.prefs.language.badge_modified': 'Modified',
      'common.prefs.language.description': 'Changes apply immediately. Drop customized .json catalogs into your locales folder to override or add languages.',
      'common.prefs.language.open_folder': 'Open Locales Folder',
      'common.prefs.language.export_template': 'Export Translation Template…',
      'common.prefs.language.export_current': 'Export Current Locale…',
      'common.prefs.language.reload': 'Reload Locales',
      'common.prefs.language.warnings_title': 'Locale warnings',
      'common.prefs.language.reloaded': 'Locales reloaded.',
      'common.prefs.language.changed': 'Language updated to {language}.',
      'caelbit.toolbar.file': 'File',
      'caelbit.toolbar.edit': 'Edit',
      'caelbit.toolbar.view': 'View',
      'caelbit.tabs.table': 'Table',
      'caelbit.tabs.extensions': 'Extensions',
      'caelbit.tabs.pointer_scan': 'Pointer scan',
      'caelbit.tabs.memory': 'Memory',
      'caelbit.tabs.log': 'Log',
    };
    const allLocales = window.__MOCK_LOCALES && typeof window.__MOCK_LOCALES === 'object' ? window.__MOCK_LOCALES : null;
    const mergedCatalog = {};
    if (allLocales) {
      for (const code of localeFallbackChain(match.code, MOCK_LOCALES)) {
        if (allLocales[code] && typeof allLocales[code] === 'object') {
          Object.assign(mergedCatalog, allLocales[code]);
        }
      }
    }
    const overrides = M.i18nStrings && typeof M.i18nStrings === 'object' ? M.i18nStrings : {};
    return {
      config_language,
      active_locale: match.code,
      system_locale,
      dir: match.dir,
      available_locales: MOCK_LOCALES.map(l => ({ ...l })),
      strings: Object.assign({}, baseStrings, mergedCatalog, overrides),
      locales_dir_display: '%APPDATA%\\Cael\\CaelBit\\locales',
      shared_locales_dir_display: '%APPDATA%\\Cael\\locales',
      load_warnings: Array.isArray(M.i18nWarnings) ? M.i18nWarnings.map(w => ({ ...w })) : [],
    };
  }
  function appearanceSyncOut() {
    const system_dark = typeof M.systemDark === 'boolean'
      ? M.systemDark
      : !!(window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
    const mode = ['system', 'light', 'dark'].includes(M.settings.theme_mode) ? M.settings.theme_mode : 'system';
    const dark = mode === 'dark' ? true : mode === 'light' ? false : system_dark;
    return {
      theme_mode: mode,
      color_theme: sanitizeColorTheme(M.settings.color_theme),
      ui_font: M.settings.ui_font || 'default',
      mono_font: M.settings.mono_font || 'default',
      boost_contrast: !!M.settings.boost_contrast,
      backdrop_blur: !!M.settings.backdrop_blur,
      resolved_theme: dark ? 'dark' : 'light',
      system_dark,
    };
  }

  const README_SAMPLES = window.__README_SAMPLES || [];
  const newExt = (file, folder = 'D:\\Tables\\CaelBit\\', more = {}) => Object.assign(
    { file, path: folder + file, name: null, about: null, needed: false, readme: null, inside: false, text: 'the text of ' + file, gives: [], enabled: false, error: null, on: false, count: 0 },
    freshScript(), more);
  // What a script holds from the moment it is turned on: nothing is chosen, no list is open.
  // (`lists`: for each picker the list it was last opened with, as the real back end keeps it.)
  const freshScript = () => ({ bags: newBags(), have: null, want: null, level: null, picked: {}, lists: {} });
  function enableExt(x, on) {
    if (on && x.file === 'my_script.rhai') { x.error = 'Syntax error: Expecting \';\' to terminate this statement (line 3, position 9)'; throw x.error; }
    if (on && !x.enabled) Object.assign(x, freshScript()); // turned on: the script starts from the top
    x.enabled = on; x.error = null; log('info', on ? 'Turned on' : 'Turned off', extName(x));
  }

  // ---- what was chosen for a table's extensions, like the real back end keeps it: by the
  // table's name and the program it is for (not by where its file is), the table used last at the
  // end. Nothing is remembered for a table that has no file yet.
  const tableKey = () => (M.table.path ? [String(M.table.name).trim(), String(M.table.process || '').trim().toLowerCase()] : null);
  function chosenFor() {
    const k = tableKey();
    return (k && M.settings.table_extensions.find(t => t.table === k[0] && t.program === k[1])) || null;
  }
  function rememberExt(x, on) {
    const k = tableKey();
    if (!k) return;
    let t = chosenFor();
    if (t) M.settings.table_extensions.splice(M.settings.table_extensions.indexOf(t), 1);
    else t = { table: k[0], program: k[1], extensions: {} };
    t.extensions[x.file] = on ? { on: true, text: x.text } : { on: false };
    M.settings.table_extensions.push(t);
  }
  /** What is remembered about an extension: 'new', 'on', 'off', or 'changed' (on, but its text is another now). */
  function extWas(x) {
    const t = chosenFor();
    const c = t && t.extensions[x.file];
    if (!c) return 'new';
    if (!c.on) return 'off';
    return c.text === x.text ? 'on' : 'changed';
  }
  /** Like the real one: turn on the extensions at these places, in the table's order, and say in the Log what happened. */
  function turnOnThese(which) {
    const out = { turned_on: [], failed: [] };
    const turned = [];
    for (const i of [...new Set(which)].sort((a, b) => a - b)) {
      const x = M.exts[i];
      if (!x || x.enabled) continue;
      try { enableExt(x, true); out.turned_on.push(extName(x)); turned.push(i); } catch (error) {
        log('error', `Couldn't turn on "${extName(x)}", an extension that came with the table: ${error}`);
        out.failed.push({ name: extName(x), error: String(error) });
      }
    }
    if (out.turned_on.length === 1) log('info', `Turned on the extension that came with the table: ${out.turned_on[0]}`);
    else if (out.turned_on.length) log('info', `Turned on ${out.turned_on.length} extensions that came with the table: ${out.turned_on.join(', ')}`);
    return [out, turned];
  }
  /**
   * Like the real one: a table was opened just now, so do with its extensions what Settings says.
   * "ask": the ones chosen for before are put back; but when one is new or has changed, nothing
   * is turned on and the window asks (`ask`). "on": all but the ones turned off for this table.
   */
  function extensionsOnOpen() {
    if (!M.exts.length) return null;
    const choice = M.settings.extensions_on_open;
    const were = M.exts.map(extWas);
    const extensions = M.exts.map((x, index) => ({ index, name: extName(x), about: x.about || null, needed: !!x.needed, path: x.path, readme: !!x.readme, was: were[index] }));
    const ask = choice === 'ask' && were.some(w => w === 'new' || w === 'changed');
    const places = keep => were.map((w, i) => (keep(w) ? i : -1)).filter(i => i >= 0);
    const which = choice === 'on' ? places(w => w !== 'off') : (choice === 'ask' && !ask ? places(w => w === 'on') : []);
    const [done] = turnOnThese(which);
    return { choice, extensions, table_readme: !!M.table.readme, ask, turned_on: done.turned_on, failed: done.failed };
  }
  /** The extension and its picker for a picker call, or the error the real back end gives. */
  function pickerOf(index, control) {
    const x = M.exts[index];
    if (!x) throw 'No such extension';
    if (!x.enabled) throw 'Turn the extension on first';
    const c = controlsOf(x)[control];
    if (!c || c.kind !== 'picker') { const e = `${extName(x)}: Control #${control} isn't a list to pick from`; log('error', e, extName(x)); throw e; }
    return { x, c };
  }
  /** An error of a picker: a line in the Log under the extension's name, and the answer to the call. */
  function pickerFail(x, text) {
    const e = `${extName(x)}: ${text}`;
    log('error', e, extName(x));
    throw e;
  }
  // ---- names for values, like the real back end. An entry's own names (entry.values, a map
  // from number to name) come before the table's list it names (entry.list); only numbers have
  // names. A number on a list is an ordinary number; a name is found whatever its capitals.
  const isNumber = e => !['string', 'utf16', 'bytes'].includes(e.entry.type);
  function namesOf(e) {
    if (!isNumber(e)) return null;
    const own = e.entry.values && Object.keys(e.entry.values).length ? e.entry.values : null;
    const list = own ? null : (M.table.lists || []).find(l => l.name === String(e.entry.list || '').trim());
    const names = own || (list && list.values);
    return names && Object.keys(names).length ? names : null;
  }
  const byNumber = names => Object.keys(names).sort((a, b) => Number(a) - Number(b));
  function nameOfValue(e, value) {
    const names = namesOf(e);
    const key = names ? byNumber(names).find(k => Number(k) === Number(value)) : null;
    return key == null ? null : names[key];
  }
  function numberOfName(e, text) {
    const names = namesOf(e);
    const key = names ? byNumber(names).find(k => names[k].toLowerCase() === String(text).trim().toLowerCase()) : null;
    return key == null ? null : key;
  }
  // ---- a multiplier, like the real back end: e.value is what is in memory, and the table shows
  // and takes that number divided by the entry's multiplier
  const MULT_WRONG = 'The multiplier has to be a number above 0, with at most 15 digits.';
  const timesOf = en => (en.multiplier != null && !['string', 'utf16', 'bytes'].includes(en.type) ? Number(en.multiplier) : null);
  const shownFor = (en, raw) => (timesOf(en) ? String(Number((Number(raw) / timesOf(en)).toPrecision(15))) : raw);
  const inMemoryFor = (en, raw) => (timesOf(en) ? raw : null);
  const rawFor = (en, shown) => {
    if (!timesOf(en)) return String(Number(shown));
    const n = Number((Number(shown) * timesOf(en)).toPrecision(15));
    return String(['f32', 'f64'].includes(en.type) ? n : Math.round(n));
  };
  /** An entry as the real one keeps it: no multiplier for text, and none of 1; no hex with one. */
  function tidyEntry(en) {
    const m = en.multiplier == null || en.multiplier === '' ? null : Number(en.multiplier);
    if (m != null && !(m > 0)) throw MULT_WRONG;
    const multiplier = m === 1 || ['string', 'utf16', 'bytes'].includes(en.type) ? null : m;
    return Object.assign({}, en, { multiplier, hex: !!en.hex && multiplier == null });
  }
  /** Like the real one at Save: the lists that hold nothing or that no entry names are dropped. */
  const tidyLists = () => (M.table.lists || []).filter(l => Object.keys(l.values).length && M.table.entries.some(e => String(e.entry.list || '').trim() === l.name));

  function entryOut(e) { return { id: e.id, entry: e.entry, frozen: e.frozen }; }
  // (extensions_on_open is only filled in by the answer to opening a table)
  function tableOut() { return { name: M.table.name, version: M.table.version || null, process: M.table.process, notes: M.table.notes, readme: M.table.readme || null, path: M.table.path, dirty: M.table.dirty, lists: (M.table.lists || []).map(l => ({ name: l.name, values: Object.assign({}, l.values) })), entries: M.table.entries.map(entryOut), extensions_on_open: null }; }
  const openedOut = () => Object.assign(tableOut(), { extensions_on_open: extensionsOnOpen() });

  // ---- entries the fake game doesn't have right now: the ones listed in M.gone, and the ones
  // whose address can't be worked out
  M.gone = [];
  /** Why an entry can't be read, or null when it can. */
  const whyNotThere = e => {
    if (M.gone.includes(e.id)) return "Couldn't read memory at 0x0";
    const address = e.entry.address || '';
    if (address.startsWith('bad')) return 'Unknown module "bad.exe"';
    // an entry that starts from a name an extension gives: only while that extension is on
    const name = M.exts.flatMap(x => x.gives || []).find(n => address.includes(n));
    return name && !M.exts.some(x => x.enabled && (x.gives || []).includes(name)) ? `Unknown name "${name}" (not a module, a registered symbol, or a hex number)` : null;
  };

  const CMD = {
    list_processes: () => procs,
    attach: ({ pid }) => {
      const p = procs.find(x => x.pid === pid);
      if (!p) throw 'No such process';
      if (pid === 880) throw "Windows refused access to explorer.exe. Try running CaelBit as administrator.";
      M.attached = { pid, name: p.name, bits: 64, modules: 143, engine: p.engine || null };
      log('info', `Attached to ${p.name} (pid ${pid}, 64-bit)${p.engine ? '. Game engine: ' + p.engine : ''}`);
      return M.attached;
    },
    // (nothing stays frozen without its program)
    detach: () => {
      const n = M.table.entries.filter(e => e.frozen).length;
      for (const e of M.table.entries) e.frozen = false;
      M.attached = null; M.scan = null;
      log('warn', 'Detached' + (n ? `. ${n === 1 ? '1 entry is' : n + ' entries are'} no longer frozen.` : ''));
    },
    status: ({ busy } = {}) => (busy == null || (M.windowBusy = busy), {
      attached: M.attached,
      job: M.job && { kind: M.job.kind, running: M.job.running, done: M.job.done, total: M.job.total, stage: M.job.stage, error: M.job.error, message: M.job.message, elapsed_ms: M.job.elapsed_ms, seq: M.job.seq },
      log_seq: logSeq, table_dirty: M.table.dirty, table_name: M.table.name, table_version: M.table.version || null,
      scan_count: M.scan && !(M.job && M.job.running && M.job.kind === 'scan') ? M.scan.count : (M.scan ? M.scan.count : null),
      scan_passes: M.scan ? M.scan.passes : 0, scan_busy: !!(M.job && M.job.running && M.job.kind === 'scan'),
      pointer_count: M.pointers.paths.length,
      scan_can_undo: !!(M.scan && M.scan.undo),
      pointer_dirty: M.ptrDirty && M.pointers.paths.length > 0,
      external_rev: M.extRev, tables_opened: M.tablesOpened,
    }),
    scan_start: ({ first, options, kind }) => {
      if (!M.attached) throw 'Choose a program first (the button at the top left).';
      if (M.job && M.job.running) throw 'Wait for the current scan to finish (or cancel it).';
      if (!first && !M.scan) throw 'Do a first scan before a next scan';
      if (kind.kind === 'exact' && options.value_type !== 'string' && options.value_type !== 'bytes' && isNaN(Number(String(kind.value).replace(/,/g, '')))) throw `"${kind.value}" isn't a number`;
      M.calls.push({ cmd: 'scan_start', first, options, kind });
      runJob('scan', first ? 900 : 500, 4.2e9, () => {
        if (first) M.scan = { vt: options.value_type, count: kind.kind === 'unknown' ? 812345678 : 1532, passes: 1, prevVal: Number(kind.value) || 100 };
        else {
          M.scan.undo = { count: M.scan.count, passes: M.scan.passes, prevVal: M.scan.prevVal };
          M.scan.count = Math.max(1, Math.floor(M.scan.count / 40)); M.scan.passes++; M.scan.prevVal = Number(kind.value) || M.scan.prevVal;
        }
        return `${M.scan.count} results`;
      });
    },
    scan_reset: () => { M.scan = null; },
    scan_undo: () => {
      if (!M.scan || !M.scan.undo) throw "There's no scan to undo";
      Object.assign(M.scan, M.scan.undo);
      M.scan.undo = null;
      M.calls.push({ cmd: 'scan_undo' });
      return `${M.scan.count.toLocaleString('en-US')} results`;
    },
    job_cancel: () => { if (M.job) M.job.cancel = true; },
    scan_results: ({ start, count }) => M.scan ? { total: M.scan.count, value_type: M.scan.vt, rows: rowsFor(start, count) } : { total: 0, value_type: null, rows: [] },
    write_address: () => null,
    table_get: () => tableOut(),
    // a list of names for values that entries can share: set, replaced, or (with nothing in it) taken away
    table_set_list: ({ name, values }) => {
      const key = String(name).trim();
      if (!key) throw 'Give the list a name';
      M.calls.push({ cmd: 'table_set_list', name, values: Object.assign({}, values) });
      const at = M.table.lists.findIndex(l => l.name === key);
      const any = Object.keys(values).length > 0;
      if (at >= 0 && any) M.table.lists[at].values = Object.assign({}, values);
      else if (at >= 0) M.table.lists.splice(at, 1);
      else if (any) M.table.lists.push({ name: key, values: Object.assign({}, values) });
      M.table.dirty = true;
    },
    table_values: () => (M.valueReads++, M.table.entries).map(e => {
      if (!M.attached) return { id: e.id, addr: null, value: null, value_name: null, error: null, frozen: e.frozen, copies: [] };
      const why = whyNotThere(e);
      if (why) return { id: e.id, addr: M.gone.includes(e.id) ? 0 : null, value: null, value_name: null, error: why, frozen: e.frozen, copies: [] };
      const raw = e.value ?? String(M.gold);
      const value = shownFor(e.entry, raw);
      const copies = (e.entry.copies || []).map((expr, k) => {
        if (expr.startsWith('bad')) return { expr, addr: null, value: null, error: 'Unknown module "bad.exe"', same: false };
        const differ = M.copyDiffer && k === 0;
        return { expr, addr: parseInt(expr.replace(/^0x/i, ''), 16) || 0x1F2A0000 + k, value: differ ? '1' : value, error: null, same: !differ };
      });
      const restorable = M.journal.some(c => c.items.some(it => it.entry === e.id));
      return { id: e.id, addr: ENTRY_BASE + e.id * 8, value, value_name: nameOfValue(e, value), in_memory: inMemoryFor(e.entry, raw), error: null, frozen: e.frozen, copies, restorable };
    }),
    // `named`: the text was typed, so each entry first looks for it among the names on its list
    entries_set_value: ({ ids, text }, named = true) => {
      if (!M.attached) throw 'Choose a program first (the button at the top left).';
      if (named) M.calls.push({ cmd: 'entries_set_value', ids, text });
      const problems = [];
      const items = [];
      let ok = 0;
      for (const id of ids) {
        const e = M.table.entries.find(x => x.id === id);
        if (!e) continue;
        const why = whyNotThere(e);
        if (why) {
          problems.push(`${e.entry.name}: it can't be read right now, so it wasn't changed. ${why}.`);
          continue;
        }
        const numeric = isNumber(e);
        const number = named ? numberOfName(e, text) : null;
        const t = number != null ? number : text;
        if (numeric && isNaN(Number(t))) {
          problems.push(named && namesOf(e) ? `${e.entry.name}: "${String(text).trim()}" isn't a number or one of the names on this entry's list` : `${e.entry.name}: "${text}" isn't a whole number`);
          continue;
        }
        items.push({ entry: id, old: e.value });
        e.value = numeric ? rawFor(e.entry, t) : t;
        ok++;
      }
      if (!ok) throw problems.join('\n');
      return { warning: problems.length ? "Some places couldn't be changed:\n" + problems.join('\n') : null, change: record(items) };
    },
    // a row picked from a list of names: its number, never read as a name
    entries_set_number: ({ ids, number }) => {
      M.calls.push({ cmd: 'entries_set_number', ids, number });
      return CMD.entries_set_value({ ids, text: number }, false);
    },
    undo_change: ({ change }) => {
      const i = M.journal.findIndex(c => c.id === change);
      if (i < 0) throw "That change can't be undone any more";
      const [c] = M.journal.splice(i, 1);
      M.calls.push({ cmd: 'undo_change', change });
      return writeBack(c.items);
    },
    entry_restore: ({ id }) => {
      let ci = -1;
      M.journal.forEach((c, i) => { if (c.items.some(it => it.entry === id)) ci = i; });
      if (ci < 0) throw "There's no earlier value to restore for this entry";
      const c = M.journal[ci];
      const mine = c.items.filter(it => it.entry === id);
      c.items = c.items.filter(it => it.entry !== id);
      if (!c.items.length) M.journal.splice(ci, 1);
      M.calls.push({ cmd: 'entry_restore', id });
      return writeBack(mine);
    },
    entries_freeze: ({ ids, on }) => {
      if (on && !M.attached) throw 'Choose a program first';
      M.calls.push({ cmd: 'entries_freeze', ids, on });
      const problems = [];
      for (const id of ids) {
        const e = M.table.entries.find(x => x.id === id);
        if (!e) continue;
        const why = on && whyNotThere(e);
        if (why) problems.push(`${e.entry.name}: it can't be read right now, so it wasn't frozen. ${why}.`);
        else e.frozen = on;
      }
      if (problems.length && problems.length === ids.length) throw problems.join('\n');
      return problems.length ? "Some entries couldn't be frozen:\n" + problems.join('\n') : null;
    },
    entries_link: ({ ids }) => {
      const idx = ids.map(id => M.table.entries.findIndex(e => e.id === id)).filter(i => i >= 0).sort((a, b) => a - b);
      if (idx.length < 2) throw 'Select two or more entries to link as copies.';
      const main = M.table.entries[idx[0]];
      const copies = [...(main.entry.copies || [])];
      for (const i of idx.slice(1)) {
        const e = M.table.entries[i];
        if (e.entry.type !== main.entry.type) throw `"${e.entry.name}" has a different value type than "${main.entry.name}". Only entries of the same type can be linked.`;
        if (timesOf(e.entry) !== timesOf(main.entry)) throw `"${e.entry.name}" has a different multiplier than "${main.entry.name}". Linked copies are all written with the same number, so give both the same multiplier first.`;
        let expr = e.entry.address;
        for (const o of e.entry.offsets || []) expr = `[${expr}]+${String(o).replace(/^0x/i, '')}`;
        copies.push(expr, ...(e.entry.copies || []));
      }
      for (const i of idx.slice(1).reverse()) M.table.entries.splice(i, 1);
      main.entry = Object.assign({}, main.entry, { copies });
      M.table.dirty = true;
      M.calls.push({ cmd: 'entries_link', ids });
      return main.id;
    },
    entry_unlink: ({ id }) => {
      const i = M.table.entries.findIndex(e => e.id === id);
      const main = M.table.entries[i];
      const copies = main.entry.copies || [];
      if (!copies.length) throw 'This entry has no linked copies.';
      main.entry = Object.assign({}, main.entry, { copies: [] });
      const ids = copies.map((c, k) => {
        const nid = M.nextId++;
        M.table.entries.splice(i + 1 + k, 0, { id: nid, entry: { name: `${main.entry.name} (copy ${k + 1})`, type: main.entry.type, address: c, group: main.entry.group, multiplier: main.entry.multiplier }, frozen: false });
        return nid;
      });
      M.table.dirty = true;
      return ids;
    },
    entries_patch: ({ ids, patch }) => {
      M.calls.push({ cmd: 'entries_patch', ids, patch });
      if (patch.multiplier !== undefined) tidyEntry({ type: 'i64', multiplier: patch.multiplier }); // (refused before anything is changed)
      for (const id of ids) {
        const e = M.table.entries.find(x => x.id === id);
        if (!e) continue;
        const en = Object.assign({}, e.entry);
        if (patch.group !== undefined) en.group = groupPath(patch.group) || null; // kept written the usual way
        if (patch.value_type) { if (en.type !== patch.value_type) e.frozen = false; en.type = patch.value_type; }
        if (patch.hex !== undefined) en.hex = patch.hex;
        if (patch.freeze) en.freeze = patch.freeze;
        if (patch.multiplier !== undefined) en.multiplier = patch.multiplier;
        e.entry = tidyEntry(en);
      }
      M.table.dirty = true;
    },
    entries_duplicate: ({ ids }) => {
      const out = [];
      const idx = ids.map(id => M.table.entries.findIndex(e => e.id === id)).filter(i => i >= 0).sort((a, b) => b - a);
      for (const i of idx) {
        const src = M.table.entries[i];
        const nid = M.nextId++;
        M.table.entries.splice(i + 1, 0, { id: nid, entry: Object.assign({}, src.entry, { name: src.entry.name + ' (2)' }), frozen: false });
        out.unshift(nid);
      }
      M.table.dirty = true;
      M.calls.push({ cmd: 'entries_duplicate', ids });
      return out;
    },
    entry_copy_action: ({ id, k, action }) => {
      const i = M.table.entries.findIndex(e => e.id === id);
      const e = M.table.entries[i];
      const copies = [...(e.entry.copies || [])];
      if (k >= copies.length) throw 'That copy no longer exists';
      M.calls.push({ cmd: 'entry_copy_action', id, k, action });
      let result = null;
      if (action === 'remove') copies.splice(k, 1);
      else if (action === 'split') {
        const [expr] = copies.splice(k, 1);
        result = M.nextId++;
        M.table.entries.splice(i + 1, 0, { id: result, entry: { name: `${e.entry.name} (copy ${k + 1})`, type: e.entry.type, address: expr, group: e.entry.group }, frozen: false });
      } else if (action === 'make_main') {
        // like the real one: the old main place (with its offsets) becomes a copy expression
        let old = e.entry.address;
        for (const o of e.entry.offsets || []) old = `[${old}]+${String(o).replace(/^0x/i, '')}`;
        e.entry = Object.assign({}, e.entry, { address: copies[k], offsets: [] });
        copies[k] = old;
      } else throw `Unknown copy action "${action}"`;
      e.entry = Object.assign({}, e.entry, { copies });
      M.table.dirty = true;
      return result;
    },
    write_addresses: ({ addrs, value_type, text }) => {
      if (!M.attached) throw 'Choose a program first';
      const bytes = encode(value_type, text);
      M.calls.push({ cmd: 'write_addresses', addrs, value_type, text });
      const items = [];
      for (const a of addrs) {
        if (!readable(a)) continue;
        items.push({ entry: null, addr: a, old: bytes.map((_, i) => memByte(a + i)) });
        bytes.forEach((b, i) => M.mem.set(a + i, b));
      }
      return { warning: null, change: record(items) };
    },
    read_memory: ({ addr, len }) => {
      if (!M.attached) throw 'Choose a program first';
      M.reads++;
      len = Math.max(1, Math.min(65536, len));
      const bytes = new Array(len);
      const ok = [];
      for (let i = 0; i < len; i++) {
        const r = readable(addr + i);
        bytes[i] = r ? memByte(addr + i) : 0;
        if (r) { const last = ok[ok.length - 1]; if (last && last[1] === i) last[1] = i + 1; else ok.push([i, i + 1]); }
      }
      const module = addr >= MOD.base && addr < MOD.base + MOD.size ? MOD : null;
      return { addr, bytes, ok, module };
    },
    resolve_address: ({ expr }) => {
      if (!M.attached) throw 'Choose a program first';
      const t = expr.trim();
      const m = /^crimsondesert\.exe\s*\+\s*(?:0x)?([0-9a-f]+)$/i.exec(t);
      if (m) return MOD.base + parseInt(m[1], 16);
      if (/^(0x)?[0-9a-f]+$/i.test(t)) return parseInt(t.replace(/^0x/i, ''), 16);
      throw `Can't read "${t}" as an address`;
    },
    describe_address: ({ addr }) => ({ place: placeOf(addr), readable: !!M.attached && readable(addr) }),
    entry_add_linked: ({ addrs, value_type, name }) => {
      const id = M.nextId++;
      const fmt = a => (a >= 0x7FF6A1000000 && a < 0x7FF6A2000000) ? `CrimsonDesert.exe+0x${(a - 0x7FF6A1000000).toString(16).toUpperCase()}` : '0x' + a.toString(16).toUpperCase();
      M.table.entries.push({ id, entry: { name: name || 'New entry', type: value_type, address: fmt(addrs[0]), copies: addrs.slice(1).map(fmt) }, frozen: false });
      M.table.dirty = true;
      M.calls.push({ cmd: 'entry_add_linked', addrs, value_type });
      return id;
    },
    entry_add: ({ entry }) => { const id = M.nextId++; M.table.entries.push({ id, entry: tidyEntry(entry), frozen: false }); M.table.dirty = true; M.calls.push({ cmd: 'entry_add', entry }); return id; },
    entry_add_address: ({ addr, value_type, name, length }) => {
      const id = M.nextId++;
      M.calls.push({ cmd: 'entry_add_address', addr, value_type, name, length });
      const inMod = addr >= 0x7FF6A1000000 && addr < 0x7FF6A2000000;
      const address = inMod ? `CrimsonDesert.exe+0x${(addr - 0x7FF6A1000000).toString(16).toUpperCase()}` : '0x' + addr.toString(16).toUpperCase();
      M.table.entries.push({ id, entry: { name: name || 'New entry', type: value_type, address }, frozen: false });
      M.table.dirty = true;
      return id;
    },
    entry_update: ({ id, entry }) => { const e = M.table.entries.find(x => x.id === id); if (!e) throw 'That entry no longer exists'; e.entry = tidyEntry(entry); M.table.dirty = true; M.calls.push({ cmd: 'entry_update', entry }); },
    entry_delete: ({ ids }) => { M.table.entries = M.table.entries.filter(e => !ids.includes(e.id)); M.table.dirty = true; },
    entry_move: ({ id, delta }) => {
      const i = M.table.entries.findIndex(e => e.id === id);
      const j = Math.max(0, Math.min(M.table.entries.length - 1, i + delta));
      const [e] = M.table.entries.splice(i, 1); M.table.entries.splice(j, 0, e); M.table.dirty = true;
    },
    entry_set_value: ({ id, text }) => {
      if (!M.attached) throw 'Choose a program first (the button at the top left).';
      const e = M.table.entries.find(x => x.id === id);
      if (isNaN(Number(text))) throw `"${text}" isn't a whole number`;
      e.value = String(Number(text));
      M.calls.push({ cmd: 'entry_set_value', id, text });
    },
    entry_freeze: ({ id, on }) => { const e = M.table.entries.find(x => x.id === id); if (on && !M.attached) throw 'Choose a program first'; e.frozen = on; },
    entry_preview: ({ entry }) => {
      if (!M.attached) return { addr: null, place: null, value: null, error: 'Not attached to a program', copies: [] };
      if (entry.address && /^xyz/i.test(entry.address)) return { addr: null, place: null, value: null, error: `Unknown name "${entry.address}"`, copies: [] };
      const value = shownFor(entry, String(M.gold));
      return { addr: 0x7FF6A1001234, place: 'CrimsonDesert.exe+0x1234', value, in_memory: inMemoryFor(entry, String(M.gold)), error: null, copies: (entry.copies || []).map(expr => ({ expr, addr: 0x1F00, value, error: null, same: true })) };
    },
    table_new: () => { M.table = { name: 'Untitled table', version: null, process: null, notes: null, path: null, one_file: false, dirty: false, lists: [], entries: [] }; M.exts = []; return tableOut(); },
    table_open: () => {
      if (M.tableOpenFails) throw "Couldn't read the table file: corrupted TOML syntax";
      if (M.openCancel) return null;
      const mk = (name, type, address, extra = {}) => ({ id: M.nextId++, entry: Object.assign({ name, type, address }, extra), frozen: false });
      if (M.openFile === 'packed' || M.openFile === 'packed4') {
        // A one-file table: a zip that holds the table, three scripts and readmes. The table has a
        // version, says what each extension is called and is for, and needs the first one: its
        // entries start from a name that script gives. The table names a readme for itself and
        // for two of its extensions; the one it names for the third is not in the file. 'packed4' is the next version of the same
        // table, in a file of another name, with the second script changed.
        const v = M.openFile === 'packed4' ? 4 : 3;
        const zip = `D:\\Downloads\\crimson-1.04-v${v}.zip`;
        M.table = { name: 'Crimson Desert 1.04', version: v, process: 'CrimsonDesert.exe', notes: null, readme: 'crimson-1.04.md', path: zip, one_file: true, inner: 'crimson-1.04.toml', dirty: false, lists: [], entries: [] };
        M.table.entries.push(
          mk('Silver', 'u32', 'CrimsonGame+10', { notes: 'Starts from a name the extension "Crimson" gives.' }),
          mk('Contribution', 'u32', '[CrimsonGame+18]+40'),
        );
        const inside = (file, more) => newExt(file, '', Object.assign({ path: `${file} in ${zip}`, inside: true }, more));
        M.exts = [
          inside('crimson-1.04.rhai', { name: 'Crimson', about: "Finds the game's values.", needed: true, gives: ['CrimsonGame'] }),
          inside('crimson-1.04-healing.rhai', { name: 'Healing', about: 'Heals the party and can keep their health from dropping.', readme: 'docs/healing.md', text: v === 4 ? 'healing, as changed for version 4' : 'healing' }),
          inside('crimson-1.04-effects.rhai', { name: 'Negative effects', about: 'Takes fear, paralysis and the like off the party.', readme: 'docs/effects.md' }),
        ];
        log('info', `Opened ${zip}, version ${v} (${M.table.entries.length} entries)`);
        remember();
        return openedOut();
      }
      if (M.openFile === 'party') {
        // groups inside groups, and entries with notes
        const path = 'D:\\Tables\\CaelBit\\Party.toml';
        M.table = { name: 'Party', version: null, process: 'CrimsonDesert.exe', notes: null, path, one_file: false, dirty: false, lists: [], entries: [] };
        M.table.entries.push(
          mk('Gold', 'u32', 'CrimsonDesert.exe+0x6000', { notes: 'Shared by the whole party.' }),
          mk('Name', 'string', '[CrimsonDesert.exe+0x6010]+0x80', { length: 32, group: 'Character 1' }),
          mk('Damage taken', 'u32', '[CrimsonDesert.exe+0x6010]+0x90', { group: 'Character 1', freeze: 'no_rise',
            notes: 'What the game takes away from the most health to work out the health it shows. It is 0 when the character is unhurt.\nFreeze it with "Don\'t let it rise", so that healing still works.\n\nChecked after the last game update.' }),
          mk('Strength', 'u32', '[CrimsonDesert.exe+0x6010]+0xA0', { group: 'Character 1 / Abilities' }),
          mk('Dexterity', 'u32', '[CrimsonDesert.exe+0x6010]+0xA4', { group: 'Character 1/Abilities' }), // written without spaces: the same group
          mk('Athletics', 'u32', '[CrimsonDesert.exe+0x6010]+0xB0', { group: 'Character 1 / Skills',
            // a few hundred words, in paragraphs
            notes: Array.from({ length: 8 }, (_, p) => Array.from({ length: 40 }, (_, i) => `word${p * 40 + i}`).join(' ') + '.').join('\n') }),
          mk('Stealth', 'u32', '[CrimsonDesert.exe+0x6010]+0xB4', { group: 'Character 1 / Skills' }),
          mk('Name', 'string', '[CrimsonDesert.exe+0x6018]+0x80', { length: 32, group: 'Character 2' }),
          mk('Strength', 'u32', '[CrimsonDesert.exe+0x6018]+0xA0', { group: 'Character 2 / Abilities' }),
        );
        M.table.entries[1].value = 'Artorius';
        M.table.entries[7].value = 'Ciaran';
        M.exts = [];
        log('info', `Opened ${path} (${M.table.entries.length} entries)`);
        remember();
        return openedOut();
      }
      M.table = { name: 'Crimson Desert', version: null, process: 'CrimsonDesert.exe', notes: 'Made with CaelBit', path: 'D:\\Tables\\CaelBit\\Crimson Desert.toml', one_file: false, dirty: false, lists: [], entries: [] };
      M.table.entries.push(
        mk('Silver', 'u32', 'CrimsonDesert.exe+0x5A1F20', { offsets: ['0x40', '0x18'], hotkey: [{ keys: 'Ctrl+F1', action: 'increase', value: '1000' }], group: 'Money' }),
        mk('Contribution', 'u32', 'CrimsonDesert.exe+0x5A1F28', { offsets: ['0x40', '0x1C'], group: 'Money' }),
        mk('Health', 'f32', null, { pattern: { bytes: 'F3 0F 10 05 ?? ?? ?? ?? 0F 2F C1', module: 'CrimsonDesert.exe', rip_disp: 4, add: '0x0' }, group: 'Player', hotkey: [{ keys: 'F5', action: 'toggle_freeze' }] }),
        mk('Stamina', 'f32', 'bad.exe+10', { group: 'Player' }),
        mk('Name', 'string', '[CrimsonDesert.exe+0x5A2000]+0x80', { length: 32 }),
      );
      M.exts = [newExt('crimson_helpers.rhai')];
      if (M.extBroken) M.exts.push(newExt('my_script.rhai'));
      log('info', 'Opened D:\\Tables\\CaelBit\\Crimson Desert.toml (5 entries)');
      remember();
      return openedOut();
    },
    attach_suggestion: () => {
      if (!M.settings.ask_attach_on_open || !M.table.process) return null;
      const want = M.table.process.toLowerCase();
      if (M.attached && M.attached.name.toLowerCase() === want) return null;
      const pids = procs.filter(p => p.name.toLowerCase() === want).map(p => p.pid);
      return { program: M.table.process, pids, attached_to: M.attached ? M.attached.name : null };
    },
    table_suggestion: () => {
      if (!M.settings.ask_open_on_attach || !M.attached) return null;
      const path = M.settings.tables[M.attached.name.toLowerCase()];
      if (!path || path === M.table.path) return null;
      return { program: M.attached.name, name: path.replace(/^.*\\/, '').replace(/\.toml$/, ''), path, current_dirty: M.table.dirty, current_empty: !M.table.entries.length };
    },
    table_open_latest: () => {
      const r = CMD.table_open();
      M.calls.push({ cmd: 'table_open_latest' });
      return r;
    },
    settings_get: () => ({
      ask_attach_on_open: M.settings.ask_attach_on_open, ask_open_on_attach: M.settings.ask_open_on_attach, remembered: Object.keys(M.settings.tables).length,
      freeze_ms: M.settings.freeze_ms, refresh_ms: M.settings.refresh_ms, extensions_on_open: M.settings.extensions_on_open,
      columns: { shown: [...M.settings.columns.shown], order: [...M.settings.columns.order], widths: Object.assign({}, M.settings.columns.widths) },
      on_top: M.settings.on_top,
      theme_mode: M.settings.theme_mode,
      color_theme: sanitizeColorTheme(M.settings.color_theme),
      ui_font: M.settings.ui_font || 'default',
      mono_font: M.settings.mono_font || 'default',
      boost_contrast: !!M.settings.boost_contrast,
      backdrop_blur: !!M.settings.backdrop_blur,
      language: sanitizeConfigLanguage(M.settings.language),
      zoom_percent: M.settings.zoom_percent || 100,
    }),
    i18n_get: () => {
      M.calls.push({ cmd: 'i18n_get' });
      return i18nBootPayload();
    },
    i18n_set_language: ({ language }) => {
      M.settings.language = sanitizeConfigLanguage(language);
      M.calls.push({ cmd: 'i18n_set_language', language: M.settings.language });
      return i18nBootPayload();
    },
    i18n_reload: () => {
      M.calls.push({ cmd: 'i18n_reload' });
      return i18nBootPayload();
    },
    i18n_open_folder: () => {
      M.calls.push({ cmd: 'i18n_open_folder' });
    },
    i18n_export_template: (args) => {
      const mode = args && args.mode;
      M.calls.push({ cmd: 'i18n_export_template', mode });
      if (mode !== 'english' && mode !== 'current') throw 'Unsupported export mode.';
      if (M.i18nExportCancel) return null;
      const payload = i18nBootPayload();
      return mode === 'english' ? 'caelbit-en-US.json' : `caelbit-${payload.active_locale}.json`;
    },
    fonts_get_user: () => ({ generation: 1, families: [], faces: [], warnings: [] }),
    fonts_list_system: () => ({ all: ['Arial', 'Consolas', 'Segoe UI'], monospace: ['Cascadia Mono', 'Consolas'] }),
    fonts_reload: () => {
      M.calls.push({ cmd: 'fonts_reload' });
      return { generation: 2, families: [], faces: [], warnings: [] };
    },
    fonts_open_folder: () => {
      M.calls.push({ cmd: 'fonts_open_folder' });
    },
    settings_set_appearance: ({ theme_mode, color_theme, boost_contrast, backdrop_blur, ui_font, mono_font }) => {
      if (!['system', 'light', 'dark'].includes(theme_mode)) {
        throw `unknown variant \`${theme_mode}\`, expected one of \`system\`, \`light\`, \`dark\``;
      }
      M.settings.theme_mode = theme_mode;
      M.settings.color_theme = sanitizeColorTheme(color_theme);
      M.settings.boost_contrast = !!boost_contrast;
      M.settings.backdrop_blur = !!backdrop_blur;
      if (typeof ui_font === 'string') M.settings.ui_font = ui_font;
      if (typeof mono_font === 'string') M.settings.mono_font = mono_font;
      M.calls.push({
        cmd: 'settings_set_appearance',
        theme_mode: M.settings.theme_mode,
        color_theme: M.settings.color_theme,
        boost_contrast: M.settings.boost_contrast,
        backdrop_blur: M.settings.backdrop_blur,
        ui_font: M.settings.ui_font,
        mono_font: M.settings.mono_font,
      });
      return appearanceSyncOut();
    },
    window_sync_theme: () => appearanceSyncOut(),
    window_set_title: ({ title }) => {
      M.windowTitle = title;
      M.calls.push({ cmd: 'window_set_title', title });
    },
    window_toggle_fullscreen: () => {
      M.fullscreen = !M.fullscreen;
      M.calls.push({ cmd: 'window_toggle_fullscreen', fullscreen: M.fullscreen });
      return M.fullscreen;
    },
    window_on_top: ({ on }) => {
      M.calls.push({ cmd: 'window_on_top', on });
      if (M.onTopFails) throw "The window can't stay on top here";
      M.settings.on_top = on;
      localStorage.setItem('caelbit-mock-settings-on-top', String(on));
    },
    settings_set_columns: ({ shown, order, widths }) => {
      M.calls.push({ cmd: 'settings_set_columns', shown: [...shown], order: [...order], widths: Object.assign({}, widths) });
      M.settings.columns = tidyColumns(shown, order, widths);
      localStorage.setItem(COLUMNS_FILE, JSON.stringify(M.settings.columns));
    },
    settings_set_extensions_on_open: ({ choice }) => {
      if (!['ask', 'on', 'off'].includes(choice)) throw `unknown variant \`${choice}\`, expected one of \`ask\`, \`on\`, \`off\``;
      M.settings.extensions_on_open = choice;
      M.calls.push({ cmd: 'settings_set_extensions_on_open', choice });
    },
    settings_set: ({ ask_attach_on_open, ask_open_on_attach, forget_tables }) => {
      M.settings.ask_attach_on_open = ask_attach_on_open;
      M.settings.ask_open_on_attach = ask_open_on_attach;
      if (forget_tables) M.settings.tables = {};
      M.calls.push({ cmd: 'settings_set', ask_attach_on_open, ask_open_on_attach, forget_tables });
    },
    settings_set_speeds: ({ freeze_ms, refresh_ms }) => {
      // like the real one: kept inside the limits
      M.settings.freeze_ms = Math.max(10, Math.min(100, freeze_ms));
      M.settings.refresh_ms = Math.max(100, Math.min(1000, refresh_ms));
      M.calls.push({ cmd: 'settings_set_speeds', freeze_ms, refresh_ms });
    },
    claude_get: () => claudeInfo(),
    claude_set: ({ enabled, port }) => {
      M.calls.push({ cmd: 'claude_set', enabled, port: port == null ? null : port });
      M.claude.enabled = enabled;
      if (port != null) M.claude.port = port;
      if (enabled && !M.claude.token) M.claude.token = newKey();
      const info = claudeInfo();
      if (info.error) log('warn', info.error);
      else log('info', enabled ? `The Claude connection is on (this PC only, port ${info.port})` : 'The Claude connection is off');
      return info;
    },
    claude_new_key: () => {
      M.calls.push({ cmd: 'claude_new_key' });
      M.claude.token = newKey();
      return claudeInfo();
    },
    // Like the real one: Save writes to the table's file; Save as (and Save for a table that has
    // no file yet) "asks where", offering the kind of file the window asked for first, under the
    // name the real back end suggests for that kind: the table file's own name for a table file,
    // and that name with the table's version for a one-file table. Saving as the other kind
    // packs or unpacks, so the scripts are then somewhere else.
    table_save: ({ save_as, kind }) => {
      M.calls.push({ cmd: 'table_save', save_as, kind: kind == null ? null : kind });
      if (M.saveCancelTable) return null; // the user closed the dialog
      if (save_as || !M.table.path) {
        const want = kind || (M.table.one_file ? 'one_file' : 'table');
        const clean = n => String(n).trim().replace(/[\\/:*?"<>|]/g, '_') || 'table';
        const stem = M.table.one_file ? M.table.inner.replace(/\.toml$/, '')
          : (M.table.path ? M.table.path.replace(/^.*\\/, '').replace(/\.[^.]*$/, '') : clean(M.table.name));
        const folder = 'D:\\Tables\\CaelBit\\';
        if (want === 'one_file') {
          M.table.path = folder + stem + (M.table.version ? `-v${M.table.version}` : '') + '.zip';
          M.table.inner = stem + '.toml';
          M.exts.forEach(x => { x.path = `${x.file} in ${M.table.path}`; x.inside = true; });
        } else {
          M.table.path = folder + stem + '.toml';
          M.exts.forEach(x => { x.path = folder + x.file; x.inside = false; });
        }
        M.table.one_file = want === 'one_file';
      } else if (M.table.one_file) {
        // a script added since the file was read is inside it from now on
        M.exts.forEach(x => { x.path = `${x.file} in ${M.table.path}`; x.inside = true; });
      }
      // like the real one: the lists of names for values go into the file without the ones no entry uses
      M.table.lists = tidyLists();
      M.table.dirty = false;
      if (!M.table.process && M.attached) M.table.process = M.attached.name;
      log('info', 'Saved ' + M.table.path);
      remember();
      return M.table.path;
    },
    // (like the real one: a version is a whole number from 1 up, and 0 or nothing is none)
    table_set_info: ({ name, process, notes, version }) => {
      M.calls.push({ cmd: 'table_set_info', name, process, notes, version: version == null ? null : version });
      Object.assign(M.table, { name, process, notes, version: version >= 1 ? version : null, dirty: true });
    },
    ct_import: () => {
      const add = (name, type, address, extra = {}) => M.table.entries.push({ id: M.nextId++, entry: Object.assign({ name, type, address }, extra), frozen: false });
      add('Gold', 'u32', 'game.exe+1A2B3C', { offsets: ['0x10', '0x8'], group: 'Imported' });
      add('Ammo', 'i32', 'game.exe+1A2B40', { group: 'Imported' });
      M.table.dirty = true;
      return { file: 'D:\\Downloads\\game.CT', report: { imported: 2, groups: 1, skipped_scripts: 3, skipped_other: 1, has_lua: true, notes: ['"Infinite health" is an Auto Assembler script and was skipped.'] } };
    },
    pointer_scan_start: ({ target, options, value_type }) => {
      if (!M.attached) throw 'Choose a program first';
      M.calls.push({ cmd: 'pointer_scan_start', target, options, value_type });
      runJob('pointer_scan', 800, 2e9, () => {
        M.pointers.target = target; M.pointers.vt = value_type;
        M.pointers.paths = Array.from({ length: 345 }, (_, i) => ({ module: 'CrimsonDesert.exe', base_offset: 0x5A1F20 + i * 8, offsets: [0x40 + (i % 3) * 8, 0x18] }));
        M.ptrDirty = true;
        return `${M.pointers.paths.length} pointer chains (from 1834221 pointers)`;
      });
    },
    pointer_results: ({ start, count }) => ({
      total: M.pointers.paths.length, target: M.pointers.target, value_type: M.pointers.vt,
      rows: M.pointers.paths.slice(start, start + count).map((p, k) => ({ index: start + k, base: `CrimsonDesert.exe+0x${p.base_offset.toString(16).toUpperCase()}`, offsets: p.offsets.map(o => '0x' + o.toString(16).toUpperCase()), points_to: (start + k) % 5 === 0 ? 0x1F2A3B4C5D8 : M.pointers.target, value: String(M.gold) })),
    }),
    pointer_filter: ({ mode, text }) => { M.ptrDirty = true; M.pointers.paths = M.pointers.paths.filter((_, i) => i % 5 !== 0); if (mode === 'address') M.pointers.target = parseInt(text, 16); return M.pointers.paths.length; },
    pointer_add: ({ index, name }) => { const p = M.pointers.paths[index]; const id = M.nextId++; M.table.entries.push({ id, entry: { name, type: M.pointers.vt, address: `CrimsonDesert.exe+0x${p.base_offset.toString(16)}`, offsets: p.offsets.map(o => '0x' + o.toString(16)) }, frozen: false }); M.table.dirty = true; return id; },
    pointer_clear: () => { M.pointers.paths = []; M.pointers.target = null; M.ptrDirty = false; },
    pointer_save: () => {
      if (M.saveCancel) return null;
      if (!M.pointers.paths.length) throw 'There are no pointer chains to save.';
      M.savedPtr = JSON.parse(JSON.stringify(M.pointers));
      M.ptrDirty = false;
      M.calls.push({ cmd: 'pointer_save' });
      return 'D:\\Tables\\CaelBit\\CrimsonDesert pointers to ' + (M.pointers.target || 0).toString(16).toUpperCase() + '.caelbit-ptr';
    },
    pointer_open: () => {
      if (!M.savedPtr) return null;
      M.pointers = JSON.parse(JSON.stringify(M.savedPtr));
      M.ptrDirty = false;
      M.calls.push({ cmd: 'pointer_open' });
      return CMD.pointer_results({ start: 0, count: 200 });
    },
    // Like the real one: the readme of the table (no index) or of one of its extensions, as the
    // pieces to draw, or with a sentence when the file the table lists can't be shown.
    readme: ({ index }) => {
      M.calls.push({ cmd: 'readme', index: index == null ? null : index });
      const x = index == null ? null : M.exts[index];
      if (index != null && !x) throw 'There is no such extension.';
      const [title, file] = x ? [extName(x), x.readme] : [M.table.name, M.table.readme];
      if (!file) throw x ? `"${title}" has no readme.` : 'This table has no readme.';
      // (a test can put anything in a readme's place, to see what the window makes of it)
      if (M.readmeOverride) return Object.assign({ title, file }, M.readmeOverride);
      const found = README_SAMPLES.find(s => s.file === file);
      if (!found) return { title, file, blocks: [], problem: `The table lists the readme "${file}", but that file isn't in the table's file.` };
      return { title, file, blocks: found.blocks, problem: null };
    },
    ext_state: () => M.exts.map((x, index) => ({
      index, file: x.file, path: x.path, name: extName(x), about: x.about || null, needed: !!x.needed, readme: x.readme || null, inside: !!x.inside, enabled: x.enabled, error: x.error,
      controls: x.enabled ? controlsOf(x) : [],
      keys: x.enabled ? [['Ctrl+F2', 'max_silver']] : [],
    })),
    ext_add: () => { M.exts.push(newExt('my_script.rhai', 'D:\\Tables\\')); M.table.dirty = true; return true; },
    ext_remove: ({ index }) => { M.exts.splice(index, 1); M.table.dirty = true; },
    // the switch on an extension's card: a choice, which is remembered for the table (one that
    // can't be turned on chose nothing)
    ext_enable: ({ index, on }) => {
      M.calls.push({ cmd: 'ext_enable', index, on });
      const x = M.exts[index];
      const was = x.enabled;
      enableExt(x, on);
      if (!on || !was) rememberExt(x, on);
    },
    // Reload: off and on again, read afresh. Not a choice: nothing that is remembered changes.
    ext_reload: ({ index }) => {
      M.calls.push({ cmd: 'ext_reload', index });
      const x = M.exts[index];
      if (!x) throw 'No such extension';
      if (!x.enabled) throw 'Turn the extension on first';
      enableExt(x, false);
      enableExt(x, true);
    },
    // The answer to the question asked when a table is opened that comes with extensions nothing
    // was chosen for yet. `on`: the places of the ticked ones ("Turn on"), or null ("Not now").
    // Either way the ones chosen for before come back; with "Turn on" the ticked ones come on with
    // them (one the table needs counts as ticked), and ticked and unticked are remembered.
    ext_answer: ({ on, always }) => {
      M.calls.push({ cmd: 'ext_answer', on: on == null ? null : [...on], always });
      const were = M.exts.map(extWas);
      const asked = i => were[i] === 'new' || were[i] === 'changed';
      const ticked = i => on != null && (on.includes(i) || !!M.exts[i].needed);
      if (on != null && always) M.settings.extensions_on_open = 'on';
      const [done, turned] = turnOnThese(M.exts.map((x, i) => ((were[i] === 'on' || (asked(i) && ticked(i))) ? i : -1)).filter(i => i >= 0));
      if (on != null) {
        for (const i of turned) if (asked(i)) rememberExt(M.exts[i], true);
        M.exts.forEach((x, i) => { if (asked(i) && !ticked(i)) rememberExt(x, false); });
      }
      return done;
    },
    ext_invoke: ({ index, control, value }) => {
      const x = M.exts[index];
      M.calls.push({ cmd: 'ext_invoke', index, control, value });
      // like the real one: the control is found by its number, and its function is called
      const c = controlsOf(x)[control];
      if (!c) throw `No control #${control}`;
      if (c.callback === 'max_silver') { M.gold = 999999; x.count++; log('info', 'Silver set to 999999', 'crimson_helpers'); }
      if (c.callback === 'set_stamina') x.on = value === 'true';
      if (c.callback === 'set_silver') { if (isNaN(Number(value))) { log('error', 'set_silver: not a number', 'crimson_helpers'); throw 'Function set_silver: "' + value + '" is not a number'; } M.gold = Number(value); }
      if (c.callback === 'replace') PICKER_SCRIPT.replace(x);
    },
    // A picker's list is being opened. Like the real one: the script is asked for the rows at this
    // moment, the window gets their texts and notes and a number for this opening, and the keys
    // stay here. `x.rowsFail` plays a script whose rows function fails.
    ext_picker_rows: ({ index, control }) => {
      M.calls.push({ cmd: 'ext_picker_rows', index, control });
      const { x, c } = pickerOf(index, control);
      if (x.rowsFail) pickerFail(x, `Couldn't open ${pickerName(c)}: Runtime error: the game is loading (line 12, position 9)\nin call to function '${c.rows}'`);
      const all = PICKER_SCRIPT[c.rows](x).map(r => (typeof r === 'string' ? [r, r, '', ''] : [r[0], r[1], r[2] || '', r[3] || '']));
      const shown = all.slice(0, MAX_PICKER_ROWS);
      if (all.length > shown.length) {
        log('error', `Only the first ${MAX_PICKER_ROWS} rows of ${pickerName(c)} are shown. The script gave ${all.length}, and a list shows ${MAX_PICKER_ROWS} at most, so the rest can't be picked.`, extName(x));
      }
      const list = M.listSeq = (M.listSeq || 0) + 1;
      x.lists[control] = { list, rows: shown.map(r => [r[0], r[1]]) }; // each row's text and key
      const out = { list, rows: shown.map(r => [r[0], r[2]]), total: all.length };
      const off = shown.flatMap((r, i) => (r[1] === false ? [i] : [])); // the rows that can't be picked
      if (off.length) out.off = off;
      if (shown.some(r => r[3])) out.more = shown.map(r => r[3]); // the second lines, when there are any
      // `x.slowYours` (milliseconds) plays a script that takes that long to make the first picker's rows
      if (x.slowYours && c.rows === 'yours') return new Promise(done => setTimeout(() => done(out), x.slowYours));
      return out;
    },
    // A row was picked. Like the real one: only a choice from the list that was opened last
    // counts, and only a position that is in it; one list takes one choice. `x.pickFail` plays a
    // script whose function for the choice fails.
    ext_picker_pick: ({ index, control, list, row }) => {
      M.calls.push({ cmd: 'ext_picker_pick', index, control, list, row });
      const { x, c } = pickerOf(index, control);
      const kept = x.lists[control];
      if (!kept || kept.list !== list) pickerFail(x, `Nothing was picked from ${pickerName(c)}: it was opened again in the meantime (or the extension was read again), so this choice doesn't count. Open the list and choose again.`);
      const n = kept.rows.length;
      if (!Number.isInteger(row) || row < 0 || row >= n) pickerFail(x, `Nothing was picked from ${pickerName(c)}: there is no row ${row + 1} in it (it has ${n} row${n === 1 ? '' : 's'}).`);
      const [text, key] = kept.rows[row];
      if (key === false) pickerFail(x, `Nothing was picked from ${pickerName(c)}: "${text}" can't be picked.`);
      delete x.lists[control];
      if (x.pickFail) pickerFail(x, `Runtime error: that item can't be replaced (line 30, position 13)\nin call to function '${c.callback}'`);
      PICKER_SCRIPT[c.callback](x, key);
      x.picked[c.callback] = text;
    },
    log_since: ({ seq }) => logLines.filter(l => l.seq > seq),
    themes_list: () => {
      M.calls.push({ cmd: 'themes_list' });
      return {
        themes: M.themes.map(t => ({ ...t })),
        custom_css: M.customCss || '',
        warnings: Array.isArray(M.themeWarnings) ? M.themeWarnings.map(w => ({ ...w })) : [],
      };
    },
    themes_open_folder: () => {
      M.calls.push({ cmd: 'themes_open_folder' });
    },
    themes_reload: () => {
      M.calls.push({ cmd: 'themes_reload' });
      return {
        themes: M.themes.map(t => ({ ...t })),
        custom_css: M.customCss || '',
        warnings: Array.isArray(M.themeWarnings) ? M.themeWarnings.map(w => ({ ...w })) : [],
      };
    },
    themes_export_current: ({ color_theme }) => {
      M.calls.push({ cmd: 'themes_export_current', color_theme });
      return M.nextThemeExport || 'default-custom.css';
    },
    settings_set_performance: ({ gpu_acceleration, show_ram_metrics }) => {
      M.calls.push({ cmd: 'settings_set_performance', gpu_acceleration: !!gpu_acceleration, show_ram_metrics: !!show_ram_metrics });
      M.settings.gpu_acceleration = !!gpu_acceleration;
      M.settings.show_ram_metrics = !!show_ram_metrics;
    },
    settings_set_zoom: ({ zoom_percent }) => {
      const n = Number(zoom_percent);
      const clamped = Number.isFinite(n) && n > 0 ? Math.max(50, Math.min(250, Math.round(n))) : 100;
      M.settings.zoom_percent = clamped;
      M.calls.push({ cmd: 'settings_set_zoom', zoom_percent: clamped });
      return clamped;
    },
    app_memory_usage: () => {
      M.calls.push({ cmd: 'app_memory_usage' });
      return { ...M.ram };
    },
    check_for_updates: () => {
      M.calls.push({ cmd: 'check_for_updates' });
      return { ...M.updateResult };
    },
    open_external_url: ({ url }) => {
      M.calls.push({ cmd: 'open_external_url', url });
    },
    drop_accept: ({ token }) => {
      M.calls.push({ cmd: 'drop_accept', token });
      if (!M.pendingDrop || M.pendingDrop.token !== token) throw 'That dropped file is no longer available.';
      const d = M.pendingDrop;
      M.pendingDrop = null;
      if (d.kind === 'table') return { kind: 'table', table: CMD.table_open(), import: null, pointers: null };
      if (d.kind === 'ct') return { kind: 'ct', table: null, import: CMD.ct_import(), pointers: null };
      if (d.kind === 'pointers') return { kind: 'pointers', table: null, import: null, pointers: CMD.pointer_open() };
      throw 'Unsupported dropped file.';
    },
    drop_discard: ({ token }) => {
      M.calls.push({ cmd: 'drop_discard', token });
      if (M.pendingDrop && M.pendingDrop.token === token) M.pendingDrop = null;
    },
    app_quit: () => { M.quit = true; },
  };

  window.__TAURI__ = {
    core: {
      invoke: (cmd, args) => new Promise((resolve, reject) => {
        const f = CMD[cmd];
        if (!f) return reject('Unknown command ' + cmd);
        setTimeout(() => { try { resolve(f(args || {})); } catch (e) { reject(e); } }, 5);
      }),
    },
    event: {
      listen: (ev, fn) => { (listeners[ev] = listeners[ev] || []).push(fn); return Promise.resolve(() => {}); },
    },
  };
  window.__MOCK_EMIT = (ev, payload = null) => (listeners[ev] || []).forEach(fn => fn({ event: ev, payload }));
  M.emit = window.__MOCK_EMIT;
})();
