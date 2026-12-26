'use strict';
// CaelBit window logic. Talks to the Rust side through window.__TAURI__.core.invoke.
// Everything shown from memory, files or scripts goes in as text (never as HTML).
(() => {
  const T = window.__TAURI__;
  const invoke = (cmd, args) => T.core.invoke(cmd, args || {});

  // ------------------------------------------------------------------ helpers
  const $ = (sel, root = document) => root.querySelector(sel);
  const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

  function h(tag, props, ...kids) {
    const e = document.createElement(tag);
    let value;
    if (props) {
      for (const [k, v] of Object.entries(props)) {
        if (v == null || v === false) continue;
        if (k === 'class') e.className = v;
        else if (k === 'text') e.textContent = v;
        else if (k === 'value') value = v;
        else if (k.startsWith('on') && typeof v === 'function') e.addEventListener(k.slice(2), v);
        else if (k === 'checked' || k === 'disabled' || k === 'selected') e[k] = !!v;
        else e.setAttribute(k, v === true ? '' : String(v));
      }
    }
    for (const c of kids.flat(Infinity)) {
      if (c == null || c === false) continue;
      e.append(c instanceof Node ? c : document.createTextNode(String(c)));
    }
    if (value !== undefined) e.value = value;
    return e;
  }
  const show = (el, on) => el.classList.toggle('hidden', !on);
  const fmtInt = n => (n == null ? '' : Number(n).toLocaleString('en-US'));
  const hexA = a => (a == null ? '' : Number(a).toString(16).toUpperCase());
  const errText = e => (typeof e === 'string' ? e : (e && e.message) || String(e));
  const BIDI_RE = /[\u202A-\u202E\u2066-\u2069\u200E\u200F\u061C]/g;
  const neutralizeBidi = s => String(s == null ? '' : s).replace(
    BIDI_RE,
    ch => '\\u' + ch.codePointAt(0).toString(16).toUpperCase().padStart(4, '0'),
  );
  const stripHex = s => String(s).replace(/^(-?)0x/i, '$1');
  function parseHex(text) {
    const t = String(text || '').trim().replace(/\s+/g, '').replace(/^0x/i, '');
    if (!t || !/^[0-9a-fA-F]+$/.test(t)) return null;
    const v = parseInt(t, 16);
    return Number.isSafeInteger(v) ? v : null;
  }
  function fmtBytes(n) {
    if (n >= 1e9) return (n / 1e9).toFixed(1) + ' GB';
    if (n >= 1e6) return (n / 1e6).toFixed(0) + ' MB';
    if (n >= 1e3) return (n / 1e3).toFixed(0) + ' KB';
    return n + ' B';
  }
  const fmtSecs = ms => (ms < 10000 ? (ms / 1000).toFixed(1) : Math.round(ms / 1000)) + ' s';
  function debounce(fn, ms) {
    let t;
    return (...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); };
  }

  /** A short notice. `action` adds a button, e.g. { label: 'Undo', onClick }. */
  function toast(msg, kind = 'info', ms = 4000, action = null) {
    const box = $('#toasts');
    const t = h('div', { class: 'toast ' + kind, text: msg });
    t.addEventListener('click', () => t.remove());
    if (action) {
      const b = h('button', { class: 'btn small toast-act', text: action.label });
      b.addEventListener('click', async e => {
        e.stopPropagation();
        t.remove();
        try { await action.onClick(); } catch (err) { fail(err); }
      });
      t.append(b);
    }
    box.append(t);
    while (box.children.length > 3) box.firstChild.remove();
    setTimeout(() => t.remove(), ms);
  }
  const fail = e => toast(errText(e), 'error', 7000);

  /** After a write: show its warning (if any) and a notice with an Undo button. */
  function afterWrite(res, msg) {
    if (res && res.warning) toast(res.warning, 'error', 9000);
    if (res && res.change != null) toast(msg, 'ok', 8000, { label: 'Undo', onClick: () => undoChange(res.change) });
  }

  async function undoChange(change) {
    const warning = await invoke('undo_change', { change });
    if (warning) toast(warning, 'error', 9000);
    else toast('Undone.', 'ok', 2500);
    refreshTableValues();
    loadResults();
    memRefresh(true);
  }

  // ------------------------------------------------------------------ constants
  const VTYPES = [
    ['u32', '4-byte whole number (most common)'],
    ['i32', '4-byte whole number, can be negative'],
    ['f32', 'Decimal number (float)'],
    ['f64', 'Decimal number, precise (double)'],
    ['u64', '8-byte whole number'],
    ['i64', '8-byte whole number, can be negative'],
    ['u16', '2-byte whole number'],
    ['i16', '2-byte whole number, can be negative'],
    ['u8', '1 byte (0–255)'],
    ['i8', '1 byte, can be negative'],
    ['string', 'Text'],
    ['utf16', 'Text (UTF-16, "wide")'],
    ['bytes', 'Byte pattern (hex)'],
  ];
  const SHORT = {
    u8: 'Byte', i8: 'Byte ±', u16: '2 bytes', i16: '2 bytes ±', u32: '4 bytes', i32: '4 bytes ±',
    u64: '8 bytes', i64: '8 bytes ±', f32: 'Float', f64: 'Double', string: 'Text', utf16: 'Text (wide)', bytes: 'Bytes',
  };
  const isNumeric = vt => !['string', 'utf16', 'bytes'].includes(vt);
  /** An entry's type in words, with what its multiplier means: the hint on its Type. */
  const typeHint = entry => (VTYPES.find(([vt]) => vt === entry.type) || [null, entry.type])[1].replace(' (most common)', '')
    + (entry.multiplier ? `\nThe game keeps ${entry.multiplier} times the number it shows. The table shows the game's number.` : '');
  const isInt = vt => isNumeric(vt) && vt !== 'f32' && vt !== 'f64';

  const KINDS = {
    exact: { label: 'Exact value', needs: 1, hint: 'Finds addresses that hold exactly this value.' },
    bigger: { label: 'Bigger than…', needs: 1, num: true, hint: 'Finds values larger than the one you type.' },
    smaller: { label: 'Smaller than…', needs: 1, num: true, hint: 'Finds values smaller than the one you type.' },
    between: { label: 'Between…', needs: 2, num: true, hint: 'Finds values between the two numbers (including both).' },
    unknown: { label: 'Unknown starting value', needs: 0, num: true, hint: "For values you can't see as a number (like a health bar). Next, change the value in the game and scan for Increased or Decreased." },
    increased: { label: 'Increased', needs: 0, num: true, hint: 'Keeps addresses whose value went up since the last scan.' },
    decreased: { label: 'Decreased', needs: 0, num: true, hint: 'Keeps addresses whose value went down since the last scan.' },
    increased_by: { label: 'Increased by…', needs: 1, num: true, hint: 'Keeps addresses whose value went up by exactly this amount.' },
    decreased_by: { label: 'Decreased by…', needs: 1, num: true, hint: 'Keeps addresses whose value went down by exactly this amount.' },
    changed: { label: 'Changed', needs: 0, hint: 'Keeps addresses whose value is different from the last scan.' },
    unchanged: { label: 'Unchanged', needs: 0, hint: "Keeps addresses whose value didn't change. Useful to weed out noise." },
  };
  const FIRST_KINDS = ['exact', 'bigger', 'smaller', 'between', 'unknown'];
  const NEXT_KINDS = ['exact', 'increased', 'decreased', 'changed', 'unchanged', 'increased_by', 'decreased_by', 'bigger', 'smaller', 'between'];

  const ACTIONS = [
    ['toggle_freeze', 'Freeze on/off'],
    ['freeze', 'Freeze'],
    ['unfreeze', 'Unfreeze'],
    ['set', 'Set to'],
    ['increase', 'Increase by'],
    ['decrease', 'Decrease by'],
  ];

  const PAGE = 200;

  // ------------------------------------------------------------------ state
  const S = {
    attached: null,
    jobSeq: 0,
    job: null,
    scanCount: null,
    passes: 0,
    scanVt: 'u32',
    res: { page: 0, total: 0, rows: [], sel: new Set(), anchor: null },
    table: null,
    entrySel: new Set(),
    entryAnchor: null,
    collapsed: new Set(),
    expanded: new Set(), // entries whose linked copies are shown
    vals: new Map(), // latest table values by entry id
    ptrRows: [],
    ptrTarget: null,
    lastArea: 'table', // where the last row click happened, for Shift+F10
    editing: null, // entry id whose value is being edited
    cancelEdit: null, // closes that value box without writing (set while one is open)
    // the table's columns: which are shown (keys from COLS), the order of all of them, and the widths in pixels of the
    // ones the user dragged. Kept in the settings file, not in a table.
    cols: {
      shown: new Set(['freeze', 'name', 'type', 'value', 'notes']),
      order: ['freeze', 'name', 'type', 'value', 'address', 'hotkeys', 'notes'],
      widths: {},
    },
    ptr: { page: 0, total: 0 },
    exts: [],
    extSig: '',
    consented: new Set(),
    logSeq: 0,
    unseen: { warn: 0, error: 0 }, // lines of these kinds that came into the Log while its tab wasn't open
    tab: 'table',
    tableName: '',
    tableVersion: null, // the table's version, when its author gave it one
    hasReadme: false,
    dirty: false,
    onTop: false,
    modalOpen: 0,
    stateToken: 0,
    canUndo: false, // the last Next scan can be undone
    ptrDirty: false, // pointer chains not saved to a file
    ptrVt: 'u32',
    ptrHintShown: false,
    extRev: null, // the back end's count of changes made from outside the window (by Claude)
    opened: 0, // its count of tables opened from outside the window
    appearance: {
      theme_mode: 'system',
      color_theme: 'default',
      boost_contrast: false,
      backdrop_blur: false,
      resolved_theme: 'light',
      system_dark: false,
    },
    themes: [],
    customCss: '',
    gpuAcceleration: false,
    showRamMetrics: false,
    mem: {
      anchor: null, // the address that was opened (offset 0)
      anchorLen: 4, // how many bytes the opened value takes (underlined)
      base: 0, // first address on screen
      mode: 'u32',
      rows: 24,
      data: null, // last read: { addr, bytes: Uint8Array, ok: [[start, end]], module }
      prev: null, // the read before it, to spot changes
      shown: null, // the read the cells were last updated from
      sel: null,
      history: [],
      busy: false,
      again: false,
      layout: '',
      cells: [],
      editing: null,
      needCenter: false,
      places: new Map(), // address -> { place, readable }
      insp: null,
      lastErr: '',
    },
  };

  // ------------------------------------------------------------------ modals
  const bumpStateToken = () => ++S.stateToken;
  let modalSeq = 0;
  const modalStack = [];

  function focusablesIn(root) {
    const sel = 'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), summary, [tabindex]:not([tabindex="-1"])';
    return $$(sel, root).filter(el => !el.closest('.hidden, [hidden]') && el.getClientRects().length > 0);
  }

  function severityIcon(level) {
    if (!level) return null;
    const ns = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('viewBox', '0 0 16 16');
    svg.setAttribute('width', '18');
    svg.setAttribute('height', '18');
    svg.setAttribute('aria-hidden', 'true');
    svg.setAttribute('class', 'modal-icon');
    const path = document.createElementNS(ns, 'path');
    path.setAttribute('fill', 'currentColor');
    if (level === 'error') {
      path.setAttribute('d', 'M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zm2.8 4.2a.75.75 0 0 1 0 1.06L9.06 8l1.74 1.74a.75.75 0 1 1-1.06 1.06L8 9.06l-1.74 1.74a.75.75 0 0 1-1.06-1.06L6.94 8 5.2 6.26a.75.75 0 0 1 1.06-1.06L8 6.94l1.74-1.74a.75.75 0 0 1 1.06 0z');
    } else if (level === 'warning') {
      path.setAttribute('d', 'M6.457 1.047c.659-1.234 2.427-1.234 3.086 0l6.082 11.378A1.75 1.75 0 0 1 14.082 15H1.918a1.75 1.75 0 0 1-1.543-2.575zM8 5a.75.75 0 0 0-.75.75v3.5a.75.75 0 0 0 1.5 0v-3.5A.75.75 0 0 0 8 5zm0 7a1 1 0 1 0 0-2 1 1 0 0 0 0 2z');
    } else {
      path.setAttribute('d', 'M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zm0 3a1 1 0 1 1 0 2 1 1 0 0 1 0-2zm1 8H7V7h2v5z');
    }
    svg.append(path);
    return svg;
  }

  function updateModalInert() {
    const app = $('#app');
    if (app) app.inert = modalStack.length > 0;
    modalStack.forEach((m, i) => {
      m.back.inert = i < modalStack.length - 1;
    });
  }

  function chevronSvg(expanded) {
    const ns = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('viewBox', '0 0 16 16');
    svg.setAttribute('width', '14');
    svg.setAttribute('height', '14');
    svg.setAttribute('fill', 'currentColor');
    svg.setAttribute('aria-hidden', 'true');
    svg.setAttribute('focusable', 'false');
    const path = document.createElementNS(ns, 'path');
    path.setAttribute(
      'd',
      expanded
        ? 'M12.78 5.22a.749.749 0 0 1 0 1.06l-4.25 4.25a.749.749 0 0 1-1.06 0L3.22 6.28a.749.749 0 1 1 1.06-1.06L8 8.939l3.72-3.719a.749.749 0 0 1 1.06 0Z'
        : 'M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.751.751 0 0 1-1.042-.018.751.751 0 0 1-.018-1.042L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z',
    );
    svg.append(path);
    return svg;
  }

  function openModal({ title, body, buttons = [], wide = false, level = null, className = '', backdropClass = '', onClose }) {
    $('#toasts').replaceChildren(); // earlier notices would cover the dialog
    closePicker(); // a picker's list would stay on top of it
    if (window.CaelUI) window.CaelUI.closeMenuPopover(false);
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const titleId = `modal-title-${++modalSeq}`;
    const descId = `modal-desc-${modalSeq}`;
    const back = h('div', { class: 'modal-back' + (backdropClass ? ' ' + backdropClass : '') });
    const modalClass = 'modal' + (wide ? ' wide' : '') + (level ? ' modal-level-' + level : '') + (className ? ' ' + className : '');
    const role = level === 'error' || level === 'warning' ? 'alertdialog' : 'dialog';
    const box = h('div', { class: modalClass, role, 'aria-modal': 'true', 'aria-labelledby': titleId, 'aria-describedby': descId, tabindex: '-1' });
    const foot = h('div', { class: 'modal-foot' });
    const frame = { back, box, opener, close: null };
    let closed = false;
    const close = () => {
      if (closed) return;
      closed = true;
      const idx = modalStack.indexOf(frame);
      if (idx >= 0) modalStack.splice(idx, 1);
      back.remove();
      S.modalOpen = Math.max(0, S.modalOpen - 1);
      document.removeEventListener('keydown', onKey, true);
      updateModalInert();
      const top = modalStack.length ? modalStack[modalStack.length - 1] : null;
      const canRestore = opener && opener.isConnected && !opener.disabled && (!top || top.box.contains(opener));
      if (canRestore) {
        try { opener.focus({ preventScroll: true }); } catch { /* ignore */ }
      } else if (top) {
        try { top.box.focus({ preventScroll: true }); } catch { /* ignore */ }
      } else {
        const fallback = $('.tab[aria-selected="true"]') || $('#main');
        if (fallback) {
          try { fallback.focus({ preventScroll: true }); } catch { /* ignore */ }
        }
      }
      if (onClose) onClose();
    };
    frame.close = close;
    const onKey = e => {
      if (modalStack[modalStack.length - 1] !== frame) return;
      if (e.key === 'Escape' && !e.defaultPrevented) {
        e.preventDefault();
        close();
        return;
      }
      if (e.key === 'Tab') {
        const items = focusablesIn(box);
        if (!items.length) {
          e.preventDefault();
          box.focus();
          return;
        }
        const first = items[0];
        const last = items[items.length - 1];
        const cur = document.activeElement;
        if (e.shiftKey) {
          if (cur === first || cur === box || !box.contains(cur)) {
            e.preventDefault();
            last.focus();
          }
        } else if (cur === last || !box.contains(cur)) {
          e.preventDefault();
          first.focus();
        }
        return;
      }
      if (e.key === 'Enter' && e.target === box && box.querySelector('.btn.danger')) {
        e.preventDefault();
      }
    };
    for (const b of buttons.filter(Boolean)) { // (a button that is only there sometimes is left out as null)
      const kindCls = b.kind === 'danger' ? 'danger cael-btn-danger' : (b.kind || '');
      const btn = h('button', { type: 'button', class: 'btn ' + kindCls + (b.left ? ' left' : ''), text: b.label });
      btn.addEventListener('click', async () => {
        if (!b.onClick) return close();
        btn.disabled = true;
        try {
          const keep = await b.onClick(close);
          if (keep !== true) close();
        } catch (e) {
          fail(e);
        } finally {
          btn.disabled = false;
        }
      });
      foot.append(btn);
    }
    const closeBtn = h('button', { type: 'button', class: 'btn ghost icon-btn modal-close', 'aria-label': 'Close dialog', title: 'Close (Esc)', text: '✕' });
    closeBtn.addEventListener('click', close);
    const heading = h('h3', { id: titleId }, severityIcon(level), h('span', { text: title }));
    box.append(heading, closeBtn, h('div', { id: descId, class: 'modal-body' }, body), foot);
    back.append(box);
    back.addEventListener('mousedown', e => { if (e.target === back) back.dataset.down = '1'; });
    back.addEventListener('mouseup', e => { if (e.target === back && back.dataset.down) close(); back.dataset.down = ''; });
    $('#modal-root').append(back);
    modalStack.push(frame);
    S.modalOpen++;
    updateModalInert();
    document.addEventListener('keydown', onKey, true);
    // (a moment later, when the click that opened the dialog is over. By then another of its boxes
    // may have been picked, and what is being typed must not go into this one.)
    setTimeout(() => {
      if (closed || box.contains(document.activeElement)) return;
      const field = box.querySelector('input:not([type=checkbox]):not([disabled]), select:not([disabled]), textarea:not([disabled])');
      if (field && !field.closest('.hidden, [hidden]') && field.getClientRects().length > 0) {
        field.focus();
        return;
      }
      const safePrimary = foot.querySelector('button.primary:not(.danger):not([disabled])');
      const safeBtn = safePrimary || foot.querySelector('button:not(.danger):not([disabled])');
      (safeBtn || box).focus();
    }, 0);
    return { close, box, foot };
  }

  function showDialog({ level = 'info', title, message, detail = null, buttons = null }) {
    const safeMsg = neutralizeBidi(message);
    const safeDetail = detail != null && String(detail).trim() ? neutralizeBidi(detail) : null;
    const body = [h('p', { text: safeMsg })];
    if (safeDetail) body.push(h('pre', { class: 'modal-detail mono', text: safeDetail }));
    const btns = [];
    if (safeDetail) {
      btns.push({ label: 'Copy details', left: true, onClick: () => { copyText(safeDetail, 'the details'); return true; } });
    }
    if (buttons && buttons.length) btns.push(...buttons);
    else btns.push({ label: 'Close', kind: 'primary' });
    return openModal({ title, level, body, buttons: btns });
  }

  const showErrorDialog = (title, message, detail = null) => showDialog({ level: 'error', title, message, detail });

  function confirmExternalLink(url, label = 'External Link') {
    const clean = String(url || '').trim();
    if (!/^https:\/\//i.test(clean)) return;
    showDialog({
      level: 'info',
      title: 'External Link',
      message: `CaelBit does not launch web browsers automatically. Copy the ${neutralizeBidi(label)} address to open it in your browser:`,
      detail: clean,
      buttons: [
        { label: 'Cancel' },
        { label: 'Copy Address', kind: 'primary', onClick: () => { copyText(clean, label); } },
      ],
    });
  }

  function confirmBox(title, text, okLabel = 'OK', danger = false, level = null) {
    return new Promise(resolve => {
      let result = false;
      openModal({
        title,
        level: level || (danger ? 'warning' : 'info'),
        body: h('p', { text: neutralizeBidi(text) }),
        buttons: [
          { label: 'Cancel' },
          { label: okLabel, kind: danger ? 'danger' : 'primary', onClick: () => { result = true; } },
        ],
        onClose: () => resolve(result),
      });
    });
  }

  // ------------------------------------------------------------------ program picker
  function renderProc() {
    const a = S.attached;
    const btn = $('#btn-proc');
    btn.classList.toggle('on', !!a);
    $('#proc-label').textContent = a ? `${a.name}  ·  pid ${a.pid}  ·  ${a.bits}-bit` : 'Choose a program…';
    // the game engine, when CaelBit recognises it
    $('#proc-label').title = a && a.engine ? `Game engine: ${a.engine}` : '';
    const status = $('#target-status');
    if (status) {
      status.textContent = a ? `Attached · PID ${a.pid} · ${a.bits}-bit` : 'Not attached';
    }
    show($('#btn-detach'), !!a);
  }

  async function detachProc() {
    try {
      await invoke('detach');
      bumpStateToken();
      S.attached = null;
      renderProc();
      refreshTableValues();
      announce('Detached from program.');
    } catch (e) { fail(e); }
  }

  /** Attach to a program; afterwards, offer the table last used with it. */
  async function attachTo(pid, onAttached) {
    const info = await invoke('attach', { pid });
    if (onAttached) onAttached();
    bumpStateToken();
    S.attached = info;
    renderProc();
    announce(`Attached to ${neutralizeBidi(info.name)}`);
    toast(`Working with ${neutralizeBidi(info.name)}`, 'ok');
    if (S.table && S.table.process && info.name.toLowerCase() !== S.table.process.toLowerCase()) {
      toast(`Note: this table says it's for ${neutralizeBidi(S.table.process)}.`, 'info', 6000);
    }
    refreshTableValues();
    loadResults();
    pollStatus();
    setTimeout(offerTable, 50);
    return info;
  }

  /** After attaching: offer to open the table last used with this program (Settings can turn this off). */
  async function offerTable() {
    const tok = S.stateToken;
    let sug;
    try { sug = await invoke('table_suggestion'); } catch { return; }
    if (!sug || S.modalOpen || S.stateToken !== tok) return;
    const note = sug.current_dirty
      ? " Your current table has unsaved changes; you'll be asked about them first."
      : (!sug.current_empty ? ' It will replace the table that is open now.' : '');
    const ok = await confirmBox('Open the table for this game?', `The last table you used with ${neutralizeBidi(sug.program)} is "${neutralizeBidi(sug.name)}" (${neutralizeBidi(sug.path)}). Open it?${note}`, 'Open table');
    if (!ok || S.stateToken !== tok || !(await guardDirty()) || S.stateToken !== tok) return;
    try {
      const t = await invoke('table_open_latest');
      await afterTableOpened(t);
    } catch (e) { showErrorDialog("Couldn't open table", "The remembered table couldn't be opened.", errText(e)); }
  }

  /** After opening a table: offer to attach to the program it's for, if it's running. */
  async function offerAttach() {
    const tok = S.stateToken;
    let sug;
    try { sug = await invoke('attach_suggestion'); } catch { return; }
    if (!sug || S.stateToken !== tok) return;
    if (!sug.pids.length) {
      const st = $('#status-text');
      st.textContent = `This table is for ${neutralizeBidi(sug.program)}, which isn't running. Start the game, then choose it with "Choose a program".`;
      st.className = '';
      return;
    }
    const text = sug.attached_to
      ? `This table is for ${neutralizeBidi(sug.program)}. You're working with ${neutralizeBidi(sug.attached_to)} right now. Switch to ${neutralizeBidi(sug.program)}?`
      : `This table is for ${neutralizeBidi(sug.program)}, which is running. Attach to it now?`;
    if (!(await confirmBox('Attach to the game?', text, sug.attached_to ? 'Switch' : 'Attach')) || S.stateToken !== tok) return;
    if (sug.pids.length === 1) {
      try { await attachTo(sug.pids[0]); } catch (e) { fail(e); }
    } else {
      openProcPicker(sug.program);
    }
  }

  async function openProcPicker(prefilter = '') {
    let procs = [];
    let selPid = S.attached ? S.attached.pid : null;
    const filter = h('input', { type: 'text', value: prefilter, placeholder: 'Type to filter, e.g. game name…', spellcheck: 'false' });
    const list = h('div', { class: 'proc-list', tabindex: '0' });
    const wanted = (S.table && S.table.process) ? S.table.process.toLowerCase() : null;
    const note = h('p', { class: 'help' });

    const updateSel = () => {
      for (const el of $$('.proc-item', list)) {
        el.classList.toggle('sel', Number(el.dataset.pid) === selPid);
      }
    };
    const render = () => {
      const q = filter.value.trim().toLowerCase();
      list.replaceChildren();
      let shown = procs.filter(p => !q || p.name.toLowerCase().includes(q) || String(p.pid) === q);
      if (wanted) shown = [...shown.filter(p => p.name.toLowerCase() === wanted), ...shown.filter(p => p.name.toLowerCase() !== wanted)];
      for (const p of shown) {
        const item = h('div', { class: 'proc-item' + (p.pid === selPid ? ' sel' : ''), 'data-pid': p.pid },
          h('span', { text: p.name + (wanted && p.name.toLowerCase() === wanted ? '   ← this table is for it' : '') }),
          h('span', { class: 'pid', text: 'pid ' + p.pid }));
        item.addEventListener('click', () => { selPid = p.pid; updateSel(); });
        item.addEventListener('dblclick', () => { selPid = p.pid; doAttach(); });
        list.append(item);
      }
      if (!shown.length) list.append(h('div', { class: 'empty muted', text: procs.length ? 'Nothing matches.' : 'Loading…' }));
    };
    const load = async () => {
      try {
        procs = await invoke('list_processes');
        if (selPid == null && wanted) {
          const m = procs.find(p => p.name.toLowerCase() === wanted);
          if (m) selPid = m.pid;
        }
        render();
      } catch (e) { fail(e); }
    };
    let modal;
    const doAttach = async () => {
      if (selPid == null) { toast('Pick a program in the list first.'); return true; }
      try {
        await attachTo(selPid, () => modal.close());
      } catch (e) { fail(e); } // the list stays open, to pick another
      return true;
    };
    filter.addEventListener('input', render);
    filter.addEventListener('keydown', e => {
      if (e.key === 'Enter') {
        const first = list.querySelector('.proc-item.sel') || list.querySelector('.proc-item');
        if (first) { selPid = Number(first.dataset.pid); doAttach(); }
      } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const items = $$('.proc-item', list);
        if (!items.length) return;
        let i = items.findIndex(x => Number(x.dataset.pid) === selPid);
        i = e.key === 'ArrowDown' ? Math.min(items.length - 1, i + 1) : Math.max(0, i - 1);
        selPid = Number(items[i].dataset.pid);
        updateSel();
        const s = list.querySelector('.proc-item.sel');
        if (s) s.scrollIntoView({ block: 'nearest' });
      }
    });
    note.append('Use CaelBit only with single-player games. Online games with anti-cheat can ban accounts for memory editing. ',
      "If a game doesn't show up or can't be opened, close CaelBit and run it as administrator.");
    modal = openModal({
      title: 'Choose a program',
      body: [filter, list, note],
      buttons: [
        { label: 'Refresh', left: true, onClick: async () => { await load(); return true; } },
        { label: 'Cancel' },
        { label: 'Use this program', kind: 'primary', onClick: doAttach },
      ],
    });
    render();
    load();
  }

  // ------------------------------------------------------------------ scanner
  function fillVtypeSelect(sel, value) {
    sel.replaceChildren(...VTYPES.map(([k, l]) => h('option', { value: k, text: l })));
    sel.value = value;
  }

  function scanMode() { return S.scanCount == null ? 'first' : 'next'; }

  function renderScanTypes() {
    const sel = $('#scan-type');
    const prev = sel.value;
    const vt = scanMode() === 'first' ? $('#scan-vtype').value : S.scanVt;
    let kinds = scanMode() === 'first' ? FIRST_KINDS : NEXT_KINDS;
    if (!isNumeric(vt)) kinds = scanMode() === 'first' ? ['exact'] : ['exact', 'changed', 'unchanged'];
    sel.replaceChildren(...kinds.map(k => h('option', { value: k, text: KINDS[k].label })));
    sel.value = kinds.includes(prev) ? prev : kinds[0];
    onScanTypeChange();
  }

  function onScanTypeChange() {
    const k = KINDS[$('#scan-type').value] || KINDS.exact;
    const v1 = $('#scan-value');
    v1.disabled = k.needs === 0;
    show($('#scan-and'), k.needs === 2);
    show($('#scan-value2'), k.needs === 2);
    const vt = scanMode() === 'first' ? $('#scan-vtype').value : S.scanVt;
    v1.placeholder = k.needs === 0 ? '(no value needed)' : vt === 'bytes' ? 'e.g. 48 8B 05 ?? ?? ?? ??' : isNumeric(vt) ? (k.needs === 2 ? 'lower value' : 'e.g. 734551') : 'text to find';
    $('#scan-hint').textContent = k.hint;
  }

  function buildKind() {
    const k = $('#scan-type').value;
    const v1 = $('#scan-value').value.trim();
    const v2 = $('#scan-value2').value.trim();
    const meta = KINDS[k];
    if (meta.needs >= 1 && !v1) throw new Error('Type a value to scan for.');
    if (meta.needs === 2 && !v2) throw new Error('Type the upper value too.');
    switch (k) {
      case 'between': return { kind: k, low: v1, high: v2 };
      case 'exact': case 'bigger': case 'smaller': case 'increased_by': case 'decreased_by': return { kind: k, value: v1 };
      default: return { kind: k };
    }
  }

  async function startScan(first) {
    if (!S.attached) { toast('Choose a program first (button at the top left).'); return; }
    let kind;
    try { kind = buildKind(); } catch (e) { toast(errText(e)); $('#scan-value').focus(); return; }
    const options = {
      value_type: first ? $('#scan-vtype').value : S.scanVt,
      aligned: $('#opt-aligned').checked,
      writable_only: $('#opt-writable').checked,
      include_mapped: $('#opt-mapped').checked,
    };
    try {
      await invoke('scan_start', { first, options, kind });
      if (first) S.scanVt = options.value_type;
      S.res.sel.clear();
      pollStatus();
    } catch (e) { fail(e); }
  }

  async function undoScan() {
    try {
      const what = await invoke('scan_undo');
      S.res.page = 0;
      S.res.sel.clear();
      S.res.rows = [];
      S.canUndo = false;
      await pollStatus();
      await loadResults();
      toast(`Back to the results from before the last scan (${what}).`, 'ok');
    } catch (e) { fail(e); }
  }

  async function resetScan() {
    try {
      await invoke('scan_reset');
      S.scanCount = null;
      S.passes = 0;
      S.res = { page: 0, total: 0, rows: [], sel: new Set(), anchor: null };
      updateScanUi(false);
      renderResults();
      $('#scan-value').focus();
    } catch (e) { fail(e); }
  }

  function updateScanUi(scanning) {
    const first = scanMode() === 'first';
    show($('#btn-first'), first && !scanning);
    show($('#btn-next'), !first && !scanning);
    show($('#btn-reset'), !first && !scanning);
    show($('#btn-undo-scan'), !first && !scanning && S.canUndo);
    show($('#btn-cancel'), scanning);
    $('#scan-vtype').disabled = !first || scanning;
    $('#scan-vtype').title = first ? '' : 'Click "New scan" to change the value type';
    $('#scan-pass').textContent = first ? '' : `Scan ${S.passes} · ${SHORT[S.scanVt] || S.scanVt}`;
    if (first !== (S._lastFirst ?? true) || S._lastVt !== S.scanVt) {
      S._lastFirst = first;
      S._lastVt = S.scanVt;
      if (!first) $('#scan-vtype').value = S.scanVt;
      renderScanTypes();
    }
  }

  function setProgress(box, job) {
    show(box, !!job);
    if (!job) return;
    const pct = job.total > 0 ? Math.min(100, (job.done / job.total) * 100) : 0;
    $('.fill', box).style.width = pct.toFixed(1) + '%';
    let txt = job.stage || 'Working';
    if (job.total > 0) {
      txt += job.kind === 'scan' || job.stage.startsWith('Reading')
        ? ` · ${fmtBytes(job.done)} of ${fmtBytes(job.total)}`
        : ` · ${fmtInt(job.done)} found`;
    }
    txt += ` · ${fmtSecs(job.elapsed_ms)}`;
    $('.ptext', box).textContent = txt;
  }

  async function loadResults() {
    if (S.scanCount == null) { renderResults(); return; }
    try {
      const out = await invoke('scan_results', { start: S.res.page * PAGE, count: PAGE });
      S.res.total = out.total;
      if (out.value_type) S.scanVt = out.value_type;
      const same = out.rows.length === S.res.rows.length && out.rows.every((r, i) => r.addr === S.res.rows[i].addr);
      S.res.rows = out.rows;
      if (same && $('#res-table tbody').children.length === out.rows.length) updateResultValues();
      else renderResults();
    } catch { /* the scan may have been reset meanwhile */ }
  }

  function renderResults() {
    const tb = $('#res-table tbody');
    const rows = S.scanCount == null ? [] : S.res.rows;
    tb.replaceChildren(...rows.map(r => {
      const changed = r.value != null && r.value !== r.prev;
      const tr = h('tr', { 'data-addr': r.addr, class: S.res.sel.has(r.addr) ? 'sel' : '' },
        h('td', { class: 'addr', text: r.place, title: hexA(r.addr) }),
        h('td', { class: 'val' + (changed ? ' changed' : ''), text: r.value ?? '??' }),
        h('td', { class: 'prev', text: r.prev }));
      return tr;
    }));
    const total = S.scanCount ?? 0;
    $('#res-count').textContent = S.scanCount == null ? 'No scan yet' : `Found: ${fmtInt(total)}`;
    const pages = Math.max(1, Math.ceil(total / PAGE));
    show($('#res-pager'), total > PAGE);
    $('#res-range').textContent = total ? `${fmtInt(S.res.page * PAGE + 1)}–${fmtInt(Math.min(total, (S.res.page + 1) * PAGE))} of ${fmtInt(total)}` : '';
    $('#res-prev').disabled = S.res.page === 0;
    $('#res-next').disabled = S.res.page >= pages - 1;
    show($('#res-empty'), S.scanCount == null);
    if (S.scanCount === 0) {
      tb.append(h('tr', {}, h('td', { colspan: 3, class: 'muted', text: 'Nothing matched. Try "New scan", check the value type, or use "Unknown starting value".' })));
    }
    updateResultSel();
  }

  function updateResultValues() {
    const trs = $('#res-table tbody').children;
    S.res.rows.forEach((r, i) => {
      const td = trs[i] && trs[i].children[1];
      if (!td) return;
      const v = r.value ?? '??';
      if (td.textContent !== v) td.textContent = v;
      td.classList.toggle('changed', r.value != null && r.value !== r.prev);
    });
  }

  function updateResultSel() {
    for (const tr of $$('#res-table tbody tr[data-addr]')) tr.classList.toggle('sel', S.res.sel.has(Number(tr.dataset.addr)));
    const n = S.res.sel.size;
    $('#btn-res-add').disabled = n === 0;
    $('#btn-res-link').disabled = n < 2;
    $('#btn-res-ptr').disabled = n !== 1;
    $('#res-sel').textContent = n ? `${n} selected` : '';
  }

  function onResultClick(e) {
    const tr = e.target.closest('tr[data-addr]');
    if (!tr) return;
    S.lastArea = 'results';
    const addr = Number(tr.dataset.addr);
    const addrs = S.res.rows.map(r => r.addr);
    if (e.shiftKey && S.res.anchor != null) {
      const a = addrs.indexOf(S.res.anchor), b = addrs.indexOf(addr);
      if (a >= 0 && b >= 0) {
        if (!e.ctrlKey) S.res.sel.clear();
        for (let i = Math.min(a, b); i <= Math.max(a, b); i++) S.res.sel.add(addrs[i]);
      }
    } else if (e.ctrlKey || e.metaKey) {
      S.res.sel.has(addr) ? S.res.sel.delete(addr) : S.res.sel.add(addr);
      S.res.anchor = addr;
    } else {
      S.res.sel.clear();
      S.res.sel.add(addr);
      S.res.anchor = addr;
    }
    updateResultSel();
  }

  async function addResultsToTable(addrs) {
    if (!addrs.length) return;
    try {
      let n = 0;
      for (const addr of addrs) {
        await invoke('entry_add_address', { addr, value_type: S.scanVt, name: addrs.length > 1 ? `Address ${hexA(addr)}` : 'New entry' });
        n++;
      }
      await loadTable();
      switchTab('table');
      toast(n === 1 ? 'Added to the table. Click the name to rename it.' : `Added ${n} addresses to the table.`, 'ok');
    } catch (e) { fail(e); }
  }

  /** Several results that are the same value kept in several places: one entry, written together. */
  async function addResultsAsCopies(addrs) {
    if (addrs.length < 2) return;
    try {
      const id = await invoke('entry_add_linked', { addrs, value_type: S.scanVt, name: 'New entry' });
      S.entrySel = new Set([id]);
      S.expanded.add(id);
      await loadTable();
      switchTab('table');
      toast(`Added one entry that changes all ${addrs.length} places together. Click its name, then Edit… to rename it.`, 'ok', 6000);
    } catch (e) { fail(e); }
  }

  // ------------------------------------------------------------------ table
  /**
   * Read the table from the back end and draw it.
   * `fresh`: another table was opened (or a new one started). Every group starts folded, at every
   * level, so a long table opens as a short list of headings; nothing about folding is kept in
   * the table file.
   * `foldNew`: the groups that weren't there before start folded (a Cheat Engine import). Without
   * it a group that comes into being while working starts open, so what was added can be seen.
   */
  async function loadTable(fresh = false, foldNew = false) {
    try {
      const had = new Set(groupNames());
      S.table = await invoke('table_get');
      const ids = new Set(S.table.entries.map(e => e.id));
      for (const id of [...S.entrySel]) if (!ids.has(id)) S.entrySel.delete(id);
      for (const id of [...S.expanded]) if (!ids.has(id)) S.expanded.delete(id);
      const groups = new Set(groupNames());
      if (fresh) S.collapsed = new Set(groups);
      else if (foldNew) for (const g of groups) if (!had.has(g)) S.collapsed.add(g);
      // a folded group that no longer exists is forgotten
      for (const g of [...S.collapsed]) if (!groups.has(g)) S.collapsed.delete(g);
      const nextHasReadme = !!S.table.readme;
      if (nextHasReadme !== S.hasReadme) {
        S.hasReadme = nextHasReadme;
        renderToolbar();
      }
      renderTable();
      refreshTableValues();
    } catch (e) { fail(e); }
  }

  // ---- groups. A group name is a path: "Character 1 / Abilities" is the group "Abilities" inside
  // the group "Character 1". The parts are separated by "/"; spaces around a part don't count and
  // empty parts are left out. A whole path written the usual way ("A / B") is what names a group
  // everywhere in the window: in S.collapsed, in data-group, in the menus.
  const GROUP_PATH_HELP = 'To put a group inside another group, write both names with a / between them, like Player / Stats.';
  const groupParts = name => String(name || '').split('/').map(s => s.trim()).filter(Boolean);
  const groupKey = parts => parts.join(' / ');
  const groupPath = name => groupKey(groupParts(name));
  /** Is the group `path` the group `inside`, or a group somewhere within it? */
  const inGroup = (path, inside) => path === inside || path.startsWith(inside + ' / ');
  /** Every group in the table, the groups other groups are in included, in the order they first appear. */
  function groupNames() {
    const seen = new Set();
    for (const e of (S.table ? S.table.entries : [])) {
      const parts = groupParts(e.entry.group);
      for (let d = 1; d <= parts.length; d++) seen.add(groupKey(parts.slice(0, d)));
    }
    return [...seen];
  }
  /** The entries in a group, with everything in the groups inside it. */
  const idsInGroup = path => S.table.entries.filter(e => inGroup(groupPath(e.entry.group), path)).map(e => e.id);
  /**
   * The table as it is drawn: every group once, where its first entry is in the file, holding
   * the groups inside it and its own entries in the file's order. A group is
   * { name, path, depth, items }; anything in `items` without `items` of its own is an entry.
   */
  function tableTree(entries) {
    const group = (name, path, depth) => ({ name, path, depth, items: [], inner: new Map() });
    const tree = group('', '', -1);
    for (const row of entries) {
      let at = tree;
      groupParts(row.entry.group).forEach((name, d, parts) => {
        let next = at.inner.get(name);
        if (!next) {
          next = group(name, groupKey(parts.slice(0, d + 1)), d);
          at.inner.set(name, next);
          at.items.push(next);
        }
        at = next;
      });
      at.items.push(row);
    }
    return tree;
  }

  // Which groups are folded (S.collapsed) is the window's own business: it is not an unsaved
  // change and is kept nowhere. A table that is opened starts with every group folded.
  /** Draw the table again after folding or unfolding. */
  function foldChanged() {
    renderTable();
    refreshTableValues();
  }
  function toggleFold(path) {
    S.collapsed.has(path) ? S.collapsed.delete(path) : S.collapsed.add(path);
    foldChanged();
  }

  function addrText(entry) {
    let base;
    if (entry.pattern) {
      const b = entry.pattern.bytes || '';
      base = 'pattern ' + (b.length > 26 ? b.slice(0, 26) + '…' : b) + (entry.pattern.module ? ` in ${entry.pattern.module}` : '');
    } else base = entry.address || '?';
    const offs = (entry.offsets || []).map(stripHex);
    return offs.length ? `${base} → ${offs.join(' → ')}` : base;
  }

  function hotkeyText(entry) {
    return (entry.hotkey || []).map(k => k.keys);
  }

  // The three ways an entry can be frozen: [key in the table file, name, what it means, mark in the table].
  const FREEZE_WAYS = [
    ['hold', 'Hold at one value', 'The value is kept at the number it had when you froze it.', ''],
    ['no_drop', "Don't let it drop", 'The value may rise, and is put back when it falls. For health: healing still works and damage is undone.', '↑'],
    ['no_rise', "Don't let it rise", 'The value may fall, and is put back when it rises.', '↓'],
  ];
  /** How an entry is frozen. Text and bytes are neither higher nor lower, so they are always held. */
  const freezeWay = entry => (isNumeric(entry.type) && FREEZE_WAYS.some(w => w[0] === entry.freeze) ? entry.freeze : 'hold');
  const freezeTitle = entry => {
    const all = (entry.copies || []).length ? ', in every copy' : '';
    const way = freezeWay(entry);
    if (way === 'no_drop') return `Freeze: this value may rise, and is put back when it falls${all}`;
    if (way === 'no_rise') return `Freeze: this value may fall, and is put back when it rises${all}`;
    return `Freeze: keep this value fixed${all}`;
  };

  // ---- entries that can't be read right now: the table shows ?? for them. The game may not have
  // the value at the moment (nobody is in that place of a list, a save is loading), so there is
  // nothing to change or to freeze. Their rows are grey, and their value and Freeze box can't be
  // clicked until a later look at the values finds them again. What is about the table and not
  // about the game goes on working: selecting, editing, moving, deleting, and letting go of a freeze.
  const isGone = id => { const v = S.vals.get(id); return !!(S.attached && v && v.error); };
  const withoutGone = ids => ids.filter(id => !isGone(id));
  const CANT_BE_READ = "can't be read right now";
  const NONE_READ = 'None of these can be read right now';
  /** What is said about `n` entries that were left out of something for several (nothing for 0). */
  const leftAlone = n => (n ? `${plural(n, 'entry', 'entries')} ${CANT_BE_READ} and ${n === 1 ? 'was' : 'were'} left alone.` : '');
  const entryFrozen = id => {
    const v = S.vals.get(id);
    if (v) return v.frozen;
    const it = S.table && S.table.entries.find(e => e.id === id);
    return !!(it && it.frozen);
  };
  /** The entries whose Freeze box can be clicked. */
  const freezable = ids => ids.filter(id => entryFrozen(id) || !isGone(id));
  /** Is everything frozen that can be? Then the next click, or Space, lets go of it. */
  const allFrozen = ids => {
    const can = freezable(ids);
    return can.length > 0 && can.every(entryFrozen);
  };
  /** Show whether an entry can be read: on its row, its Freeze box and the hint of that box. */
  function showGone(tr, id, entry) {
    const gone = isGone(id), cb = $('td.c-frz input', tr);
    tr.classList.toggle('gone', gone);
    cb.disabled = gone && !cb.checked;
    const hint = !gone ? freezeTitle(entry)
      : cb.checked ? `Frozen, but it ${CANT_BE_READ}. The freeze goes on when it can. Click to let go of it.`
        : `It ${CANT_BE_READ}, so it can't be frozen`;
    if (cb.title !== hint) cb.title = hint;
  }

  // ---- names for values. An entry can carry names for its numbers ("0" is "1×"): the table then
  // shows the name where the number was, and offers the names when the value is changed. The
  // names are the entry's own (entry.values, a map from number to name) or those of a list of
  // the table's that the entry names (entry.list, found in S.table.lists), which several entries
  // can share. Only numbers have names. A number on a list is an ordinary number, or hex with
  // 0x in front, also for an entry that is shown in hex.
  /** The number a text stands for, or null when it isn't a number. The back end reads typed
   *  numbers the same way: a point or a comma stands in front of the decimals, and thousands have
   *  no separator. 1,500 could be meant either way, so it is no number. */
  const numberOf = text => {
    const typed = String(text).trim().replace(/_/g, '');
    if (/^[+-]?[1-9][0-9]{0,2}(,[0-9]{3})+([.e][^,]*)?$/i.test(typed)) return null;
    const t = typed.replace(/,/g, '.');
    const hex = /^([+-]?)0x([0-9a-f]+)$/i.exec(t);
    if (hex) return (hex[1] === '-' ? -1 : 1) * parseInt(hex[2], 16);
    return t !== '' && Number.isFinite(Number(t)) ? Number(t) : null;
  };
  /** A map from number to name as pairs [number, name], in the order of the numbers (what isn't a number goes last). */
  const namePairs = names => Object.entries(names || {})
    .map(([number, name], at) => ({ pair: [number, String(name)], n: numberOf(number), at }))
    .sort((a, b) => (a.n == null || b.n == null ? (a.n == null) - (b.n == null) : a.n - b.n) || a.at - b.at)
    .map(x => x.pair);
  const anyNames = names => !!names && Object.keys(names).length > 0;
  /** The list of the table's that an entry names, when its names are not its own: { name, values }. */
  const sharedList = entry => (entry && isNumeric(entry.type) && !anyNames(entry.values) && entry.list && S.table
    ? (S.table.lists || []).find(l => l.name === String(entry.list).trim()) || null : null);
  /** The names an entry's values have, as a map from number to name, or null when it has none. */
  function namesMap(entry) {
    if (!entry || !isNumeric(entry.type)) return null;
    if (anyNames(entry.values)) return entry.values;
    const list = sharedList(entry);
    return list && anyNames(list.values) ? list.values : null;
  }

  // ---- a multiplier: how many times larger a game keeps a number than it shows it. An entry that
  // has one (entry.multiplier) shows and takes the game's number, and so does everything else in
  // the table; what is in memory comes with the value (in_memory), for the hints.
  const NO_COMMAS = ' Type it without commas between the thousands. Decimals can have a point or a comma in front, as in 1.5 or 1,5.';
  /** The multiplier a text stands for, or null for none (nothing typed, or 1). A sentence is thrown
   *  for a text that can't be one; the back end has the same limits. */
  const multiplierOf = text => {
    if (!text.trim()) return null;
    const n = numberOf(text);
    const fits = n != null && n > 0 && n < 1e15 && Number(n.toFixed(15)) === n && Number(n.toPrecision(15)) === n;
    if (!fits) throw new Error('The multiplier has to be a number above 0, with at most 15 digits.' + (n == null && text.includes(',') ? NO_COMMAS : ''));
    return n === 1 ? null : n;
  };
  /** What the hints say about a value besides the value itself: the number behind a name, and
   *  what is in memory. Empty when there is nothing to say. */
  const behindValue = (v, named) => {
    const memory = v.in_memory != null;
    if (named) return `The number is ${v.value}${memory ? ` (${v.in_memory} in memory)` : ''}.`;
    return memory ? `In memory: ${v.in_memory}` : '';
  };

  const isPlainAddress = entry => !entry.pattern && !(entry.offsets || []).length && entry.address != null && parseHex(entry.address) != null;
  const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;

  function renderTable() {
    const t = S.table;
    const tb = $('#entry-table tbody');
    if (S.cancelEdit) S.cancelEdit(); // a value box that is open goes away with the old rows
    tb.replaceChildren();
    hideNoteTip();
    if (!t) return;
    // (which groups are folded, the ones out of sight inside a folded group included: the page
    // says so, for anything that looks at it from outside, such as a test)
    $('#entry-table').dataset.folded = JSON.stringify([...S.collapsed]);
    const tree = tableTree(t.entries);
    // how far in a row sits: one step for each group it is inside
    const indent = (tr, depth) => { tr.style.setProperty('--depth', String(depth)); return tr; };
    // Headings and the lines between groups span the columns that are shown. (Every row has a
    // cell for every column; the cells of columns that aren't shown are out of sight.) A group's
    // heading has its tick box in the Freeze column; its name starts in the Name column and goes
    // on across the ones behind it, up to Freeze.
    const across = shownCols().length;
    const byAddress = S.cols.shown.has('address'); // where what belongs to an address is shown
    // The number on a heading is how many entries the group holds itself. What is in the groups
    // inside it is counted on their own headings, and a group that only holds groups has no number.
    const heading = ({ path, name, depth, items }) => {
      const own = items.filter(x => !x.items).length;
      const box = h('input', { type: 'checkbox', class: 'grp-frz' }); // (its hint: syncGroupBoxes)
      box.addEventListener('click', e => e.stopPropagation());
      box.addEventListener('change', () => setGroupFrozen(path, null));
      const tr = h('tr', { class: 'group', 'data-group': path, 'data-depth': depth });
      let label = null; // the cell with the name, while the columns it goes across are counted
      for (const c of allCols()) {
        if (c.key === 'freeze') {
          tr.append(h('td', { class: 'c-frz' }, box));
          if (colShown(c)) label = null;
        } else if (c.key === 'name') {
          const isCollapsed = S.collapsed.has(path);
          label = h('td', { class: 'gname', colspan: 1 },
            h('button', {
              type: 'button',
              class: 'caret disclosure-btn',
              'aria-expanded': String(!isCollapsed),
              'aria-label': (isCollapsed ? 'Expand ' : 'Collapse ') + neutralizeBidi(name),
            }, chevronSvg(!isCollapsed)),
            h('span', { class: 'gname-text', text: name }),
            h('span', { class: 'gcount muted', text: own ? `  (${own})` : '' }));
          tr.append(label);
        } else if (!colShown(c)) {
          // hidden column
        } else if (label) {
          label.colSpan += 1;
        } else {
          tr.append(h('td'));
        }
      }
      return indent(tr, depth);
    };
    const entryRows = ({ id, entry, frozen }, depth) => {
      const copies = entry.copies || [];
      const cb = h('input', { type: 'checkbox', checked: frozen });
      const way = FREEZE_WAYS.find(w => w[0] === freezeWay(entry));
      const wayMark = h('span', { class: 'frz-way', text: way[3], title: way[3] ? `${way[1]}. ${way[2]}` : null });
      const chip = copies.length ? h('button', { class: 'copies-chip', type: 'button', title: 'Show or hide the linked copies', text: '+' + plural(copies.length, 'copy', 'copies') }) : null;
      const tr = indent(h('tr', { 'data-id': id, 'data-depth': depth, class: [frozen ? 'frozen' : '', S.entrySel.has(id) ? 'sel' : '', depth ? 'in-group' : ''].join(' ') },
        inOrder({
          freeze: h('td', { class: 'c-frz' }, cb, wayMark),
          // (the tag for linked copies sits by the address; without the Address column, by the name)
          name: h('td', { class: 'name' }, entry.name, byAddress ? null : chip),
          type: h('td', { class: 'type', title: typeHint(entry) }, SHORT[entry.type] || entry.type,
            entry.multiplier ? h('span', { class: 'mult', text: ` ×${entry.multiplier}` }) : null),
          // (has-names: a small arrow after the value says there is a list of names behind it)
          value: h('td', { class: 'val' + (namesMap(entry) ? ' has-names' : ''), title: 'Click to change' }, h('span', { class: 'v' }), h('span', { class: 'diff hidden' })),
          address: h('td', { class: 'addr', 'data-plain': isPlainAddress(entry) ? '1' : null }, byAddress ? chip : null, h('span', { class: 'expr', text: addrText(entry) }), h('span', { class: 'resolved' })),
          hotkeys: h('td', { class: 'keys' }, hotkeyText(entry).map(k => h('span', { class: 'chip', text: k }))),
          // one line of the notes; pointing at the cell shows all of them (see showNoteTip)
          notes: h('td', { class: 'notes', text: entry.notes || '' }),
        })), depth);
      showGone(tr, id, entry);
      cb.addEventListener('click', e => e.stopPropagation());
      cb.addEventListener('change', () => setFreeze(id, cb.checked, cb));
      if (chip) {
        chip.addEventListener('click', e => {
          e.stopPropagation();
          S.expanded.has(id) ? S.expanded.delete(id) : S.expanded.add(id);
          renderTable();
          refreshTableValues();
        });
      }
      tb.append(tr);
      if (copies.length && S.expanded.has(id)) {
        copies.forEach((c, k) => {
          tb.append(indent(h('tr', { class: 'copy-row' + (depth ? ' in-group' : ''), 'data-parent': id, 'data-k': k },
            inOrder({
              freeze: h('td', { class: 'c-frz' }),
              // (a copy is known by where it is: without the Address column, that goes after its name)
              name: h('td', { class: 'name' }, `copy ${k + 1}`, byAddress ? null : h('span', { class: 'copy-at', text: c })),
              type: h('td', { class: 'type' }),
              value: h('td', { class: 'val' }, h('span', { class: 'v' })),
              address: h('td', { class: 'addr', title: c }, h('span', { class: 'expr', text: c }), h('span', { class: 'resolved' })),
              hotkeys: h('td', { class: 'keys' }),
              notes: h('td', { class: 'notes' }),
            })), depth));
        });
      }
    };
    // Inside a group, the groups it holds come first and its own entries after them. The table
    // itself keeps the order of the file, with a thin line where an entry that is in no group
    // follows a group.
    const draw = at => {
      const order = at === tree ? at.items : [...at.items.filter(x => x.items), ...at.items.filter(x => !x.items)];
      let afterGroup = false;
      for (const x of order) {
        if (x.items) {
          tb.append(heading(x));
          if (!S.collapsed.has(x.path)) draw(x);
        } else {
          if (at === tree && afterGroup) tb.append(h('tr', { class: 'group-end' }, h('td', { colspan: across })));
          entryRows(x, at.depth + 1);
        }
        afterGroup = !!x.items;
      }
    };
    draw(tree);
    show($('#entry-empty'), t.entries.length === 0);
    $('#tab-table-n').textContent = t.entries.length ? String(t.entries.length) : '';
    const summaryEl = $('#status-summary');
    if (summaryEl) {
      const n = t.entries.length;
      summaryEl.textContent = n ? plural(n, 'entry', 'entries') : '';
    }
    updateEntrySel();
    syncGroupBoxes();
    syncFoldAll();
  }

  // ---- the arrow in the Name heading: one click folds every group, at every level, and when no
  // group is open one click unfolds them all. (The right-click menus of a group heading and of
  // the table's empty part have the same two actions, by the same names.)
  /** Is a group open that can be seen to be open? That is so when an outermost group is. */
  const anyGroupOpen = () => groupNames().some(g => groupParts(g).length === 1 && !S.collapsed.has(g));
  /** Show the arrow while the table has groups, pointing the way theirs do, with what a click does as its hint. */
  function syncFoldAll() {
    const btn = $('#btn-fold-all');
    const open = anyGroupOpen();
    const does = open ? 'Collapse all groups' : 'Expand all groups';
    show(btn, groupNames().length > 0);
    btn.classList.toggle('all-folded', !open);
    btn.setAttribute('aria-expanded', String(open));
    btn.replaceChildren(chevronSvg(open));
    btn.title = does;
    btn.setAttribute('aria-label', does);
  }

  // ---- the columns of the table of entries. The user chooses which are shown (the Columns
  // button, or a right-click on the headings), drags a heading to move its column, and drags the
  // line after a heading to make that column wider or narrower. All of it is remembered in the
  // settings file. The list below has them in their usual order.
  //   key     the column's name in the settings file, and in the class the table gets when the
  //           column isn't shown ("hide-type"; the style sheet takes its cells out of sight)
  //   th      the class of its heading
  //   usual   its width until the user drags it (a CSS length). Name and Value have none: they
  //           share the room the other columns leave (see columnWidths)
  //   min     the least width it can be dragged to, in pixels
  //   fixed   it always has this width and can't be dragged
  //   always  it can't be switched off
  const COLS = [
    { key: 'freeze', label: 'Freeze', th: 'c-frz', fixed: '58px' },
    { key: 'name', label: 'Name', th: 'c-name', min: 80, always: true },
    // room for "4 bytes" in the smallest window, and for "8 bytes ± ×100000" in the one CaelBit starts with
    { key: 'type', label: 'Type', th: 'c-type', min: 56, usual: 'min(calc(28.6vw - 214px), 152px)' },
    { key: 'value', label: 'Value', th: 'c-val', min: 64 },
    { key: 'address', label: 'Address', th: 'c-addr', min: 80, usual: 'calc(8px + 14vw)' },
    // room for "Ctrl+F1" in the smallest window and for "Ctrl+Shift+F5" in the one CaelBit starts with
    { key: 'hotkeys', label: 'Hotkeys', th: 'c-keys', min: 80, usual: 'min(calc(14.3vw - 63px), 126px)' },
    { key: 'notes', label: 'Notes', th: 'c-notes', min: 56 },
  ];
  const USUAL_COLS = ['freeze', 'name', 'type', 'value', 'notes']; // shown unless the user chose others
  const COL_MAX = 2000; // the widest a column can be dragged, in pixels
  // The room that is always kept for the last column shown, in pixels. (With it, every column
  // still fits in the smallest window, next to a bar for scrolling down.)
  const LAST_COL_MIN = 56;
  // Name, Value and Notes share the room that Freeze, Type, Address and Hotkeys leave: this much
  // of it each, and never less than the second number (pixels). The last of the columns shown
  // gets what is left instead.
  const COL_SHARE = { name: [0.34, 116], value: [0.30, 78], notes: [0.26, 56] };

  const colShown = c => S.cols.shown.has(c.key);
  const allCols = () => S.cols.order.map(k => COLS.find(c => c.key === k));
  const shownCols = () => allCols().filter(colShown);
  /** A row's cells, given by column, in the columns' order. */
  const inOrder = cells => S.cols.order.map(k => cells[k]);
  /** The column that takes the room the others leave: the last one shown whose width can change. */
  const lastCol = () => shownCols().filter(c => !c.fixed).pop();
  const colHead = c => $(`#entry-table thead th.${c.th}`);
  const colWidthIn = (c, w) => Math.max(c.min, Math.min(COL_MAX, Math.round(w)));

  /** Take the columns from the settings (`{ shown: [names], order: [names], widths: { name: pixels } }`). */
  function setColumns(cols) {
    const names = cols && Array.isArray(cols.shown) ? cols.shown : USUAL_COLS;
    // (the back end has seen to it that every column is in the order once)
    S.cols.order = cols && Array.isArray(cols.order) ? cols.order : COLS.map(c => c.key);
    S.cols.shown = new Set(COLS.filter(c => c.always || names.includes(c.key)).map(c => c.key));
    S.cols.widths = {};
    for (const c of COLS) {
      const w = cols && cols.widths ? cols.widths[c.key] : null;
      if (!c.fixed && typeof w === 'number' && Number.isFinite(w)) S.cols.widths[c.key] = colWidthIn(c, w);
    }
    applyColumns();
  }

  /**
   * The width of every column that is shown, as CSS lengths by key. The last one that can change
   * its width has none: it takes the room that is left.
   */
  function columnWidths() {
    const shown = shownCols();
    const last = lastCol();
    // The room the other columns usually take. (Their usual widths, not the ones they were
    // dragged to: dragging a line changes the column before it and nothing to the left of that.)
    const taken = shown.filter(c => c !== last && !COL_SHARE[c.key]).map(c => c.fixed || c.usual || c.min + 'px').join(' - ') || '0px';
    const out = {};
    for (const c of shown) {
      if (c === last) continue;
      if (c.fixed) out[c.key] = c.fixed;
      else if (S.cols.widths[c.key] != null) out[c.key] = S.cols.widths[c.key] + 'px';
      else if (c.usual) out[c.key] = c.usual;
      else {
        const [share, least] = COL_SHARE[c.key] || [0.2, c.min];
        out[c.key] = `max(${least}px, calc((var(--pane) - ${taken}) * ${share}))`;
      }
    }
    return out;
  }

  /** Show the chosen columns in their order and at their widths. (Cells of the others stay in the
   *  page, out of sight.) */
  function applyColumns() {
    const table = $('#entry-table');
    const last = lastCol();
    const widths = columnWidths();
    const heads = allCols().map(colHead);
    if (heads.some((th, i) => th.parentNode.children[i] !== th)) heads[0].parentNode.append(...heads);
    for (const c of COLS) {
      table.classList.toggle('hide-' + c.key, !colShown(c));
      const th = colHead(c);
      th.classList.toggle('last-col', c === last);
      th.style.width = widths[c.key] || '';
    }
    // the last column keeps a least width; when the others need more than there is, the table
    // gets wider than its place and scrolls sideways
    table.style.minWidth = `calc(${[...Object.values(widths), LAST_COL_MIN + 'px'].join(' + ')})`;
  }

  // The back end is told what to remember, one message after the other so the last one wins.
  let colsQueue = Promise.resolve();
  function saveColumns() {
    const shown = shownCols().map(c => c.key);
    const order = [...S.cols.order];
    const widths = Object.assign({}, S.cols.widths);
    colsQueue = colsQueue.then(() => invoke('settings_set_columns', { shown, order, widths })).catch(fail);
    return colsQueue;
  }

  /** Another set of columns is shown, or in another order: draw the table for it and remember it. */
  function columnsChanged() {
    applyColumns();
    renderTable();
    refreshTableValues();
    saveColumns();
  }

  const usualColumns = () => !Object.keys(S.cols.widths).length && S.cols.order.every((k, i) => k === COLS[i].key)
    && S.cols.shown.size === USUAL_COLS.length && USUAL_COLS.every(k => S.cols.shown.has(k));

  /**
   * Put a column at a place among the columns shown: 0 is before the first of them, 1 between the
   * first and the second, and so on. One that isn't shown keeps its place behind its neighbour.
   */
  function moveColumn(c, to) {
    const shown = shownCols();
    if (staysPut(shown.indexOf(c), to)) return;
    const order = S.cols.order.filter(k => k !== c.key);
    const at = to < shown.length ? order.indexOf(shown[to].key) : order.indexOf(shown[shown.length - 1].key) + 1;
    order.splice(at, 0, c.key);
    S.cols.order = order;
    columnsChanged();
  }
  /** Is the place `to` right before or right behind the column that is at place `from` now? */
  const staysPut = (from, to) => to === from || to === from + 1;

  /**
   * The list of columns, with a tick for each one shown. It opens at (x, y) and stays there
   * while columns are ticked and unticked, until Esc or a click somewhere else. Opened from a
   * heading (`from`), it can move that column as well.
   */
  function openColumnMenu(x, y, from) {
    const again = () => openColumnMenu(x, y, from);
    const shown = shownCols();
    const at = from ? shown.indexOf(from) : -1;
    const step = (way, to, stuck) => ({
      label: `Move ${from.label} to the ${way}`, disabled: stuck, hint: `${from.label} is the ${way === 'left' ? 'first' : 'last'} column`,
      action: () => { moveColumn(from, to); again(); },
    });
    openMenu(x, y, [
      ...allCols().map(c => ({
        label: c.label, checked: colShown(c), disabled: !!c.always, hint: `${c.label} is always shown: the group headings are in it`,
        action: () => {
          colShown(c) ? S.cols.shown.delete(c.key) : S.cols.shown.add(c.key);
          columnsChanged();
          again();
        },
      })),
      '-',
      ...(at < 0 ? [] : [step('left', at - 1, at === 0), step('right', at + 2, at === shown.length - 1), '-']),
      {
        label: 'Back to the usual columns, order and widths', disabled: usualColumns(), hint: 'The table has its usual columns, in their usual order and at their usual widths',
        action: () => {
          S.cols.shown = new Set(USUAL_COLS);
          S.cols.order = COLS.map(c => c.key);
          S.cols.widths = {};
          columnsChanged();
          again();
        },
      },
    ], 'Columns');
  }

  /**
   * Dragging a heading moves its column. While the mouse is over a place the column can go to, a
   * line from the headings down shows it; Esc, or letting go where there is no line, leaves the
   * column where it is.
   */
  function wireColumnMoving(c) {
    const th = colHead(c);
    th.title = [th.title, 'Drag to move this column. Right-click for the list of columns.'].filter(Boolean).join('\n');
    th.addEventListener('pointerdown', e => {
      if (e.button !== 0 || e.target.closest('.col-grip, button')) return;
      const startX = e.clientX;
      let line = null; // the line, once the mouse has moved far enough to be a drag
      let to = null;
      const move = ev => {
        if (!line) {
          if (Math.abs(ev.clientX - startX) < 5) return; // a click is not a drag
          line = h('div', { class: 'col-drop' });
          th.classList.add('moving');
          document.body.classList.add('col-moving');
        }
        const shown = shownCols();
        const rects = shown.map(s => colHead(s).getBoundingClientRect());
        to = rects.filter(r => ev.clientX > r.left + r.width / 2).length;
        if (staysPut(shown.indexOf(c), to)) {
          to = null;
          line.remove();
          return;
        }
        const wrap = $('#tab-table .tbl-wrap').getBoundingClientRect();
        const x = to < rects.length ? rects[to].left : rects[rects.length - 1].right;
        line.style.left = Math.max(wrap.left, Math.min(wrap.right - 2, x - 1)) + 'px';
        line.style.top = wrap.top + 'px';
        line.style.height = wrap.height + 'px';
        if (!line.isConnected) document.body.append(line);
      };
      const done = ev => {
        th.removeEventListener('pointermove', move);
        th.removeEventListener('pointerup', done);
        th.removeEventListener('pointercancel', done);
        window.removeEventListener('keydown', esc, true);
        th.classList.remove('moving');
        document.body.classList.remove('col-moving');
        if (line) line.remove();
        if (ev.type === 'pointerup' && to != null) moveColumn(c, to);
      };
      const esc = ev => { if (ev.key === 'Escape') done(ev); };
      try { th.setPointerCapture(e.pointerId); } catch { /* the drag then ends where the pointer leaves the heading */ }
      th.addEventListener('pointermove', move);
      th.addEventListener('pointerup', done);
      th.addEventListener('pointercancel', done);
      window.addEventListener('keydown', esc, true);
    });
  }

  /** Make every heading one to drag, and put the line to drag into those whose column can change its width. */
  function wireColumns() {
    for (const c of COLS) {
      wireColumnMoving(c);
      if (c.fixed) continue;
      const th = colHead(c);
      const grip = h('span', { class: 'col-grip', title: 'Drag to make this column wider or narrower. Double-click for its usual width.' });
      grip.addEventListener('pointerdown', e => {
        if (e.button !== 0) return;
        const startX = e.clientX;
        const startW = th.getBoundingClientRect().width;
        let moved = false;
        const move = ev => {
          if (!moved && Math.abs(ev.clientX - startX) < 2) return; // a click is not a drag
          moved = true;
          S.cols.widths[c.key] = colWidthIn(c, startW + ev.clientX - startX);
          applyColumns();
        };
        const done = () => {
          grip.removeEventListener('pointermove', move);
          grip.removeEventListener('pointerup', done);
          grip.removeEventListener('pointercancel', done);
          grip.classList.remove('dragging');
          document.body.classList.remove('col-dragging');
          if (moved) saveColumns(); // remembered once, when the mouse button is let go
        };
        try { grip.setPointerCapture(e.pointerId); } catch { /* the drag then ends where the pointer leaves the line */ }
        grip.classList.add('dragging');
        document.body.classList.add('col-dragging');
        grip.addEventListener('pointermove', move);
        grip.addEventListener('pointerup', done);
        grip.addEventListener('pointercancel', done);
      });
      grip.addEventListener('dblclick', e => {
        e.stopPropagation();
        if (S.cols.widths[c.key] == null) return;
        delete S.cols.widths[c.key];
        applyColumns();
        saveColumns();
      });
      th.append(grip);
    }
    $('#btn-columns').addEventListener('click', e => {
      const r = e.currentTarget.getBoundingClientRect();
      openColumnMenu(r.left, r.bottom + 2);
    });
    $('#entry-table thead').addEventListener('contextmenu', e => {
      e.preventDefault();
      openColumnMenu(e.clientX, e.clientY, shownCols().find(c => colHead(c).contains(e.target)));
    });
    applyColumns();
  }

  // ---- CaelBit's own hover box, shown while the pointer rests on a cell of the table: an entry's
  // whole notes, or all of a name, value or address that is cut off in its column.
  // (Not the browser's tooltip: this one wraps at a readable width, keeps line breaks, and has
  // room for long notes.)
  const NOTE_TIP_PAUSE = 300; // ms the pointer has to rest on the cell first
  const note = { cell: null, timer: null, tip: null };

  function hideNoteTip() {
    clearTimeout(note.timer);
    note.timer = null;
    note.cell = null;
    if (note.tip) { note.tip.remove(); note.tip = null; }
  }

  function showNoteTip(cell, text) {
    const edge = 8; // stay this far inside the window
    const tip = h('div', { class: 'note-tip', role: 'tooltip', text });
    document.body.append(tip);
    // about 60 characters to a line; long notes get a wider box, until all of it fits in the window
    // (its height is capped at the window's in the style sheet, so "fits" means nothing is cut off)
    for (const width of ['60ch', '90ch', '120ch', '100vw']) {
      tip.style.maxWidth = `min(${width}, ${innerWidth - 2 * edge}px)`;
      if (tip.scrollHeight <= tip.clientHeight) break;
    }
    const c = cell.getBoundingClientRect(), r = tip.getBoundingClientRect();
    let top = c.bottom + 4; // under the cell...
    if (top + r.height > innerHeight - edge) top = c.top - 4 - r.height; // ...or above it...
    if (top < edge) top = Math.max(edge, innerHeight - edge - r.height); // ...or wherever all of it fits
    tip.style.left = Math.max(edge, Math.min(c.left, innerWidth - edge - r.width)) + 'px';
    tip.style.top = top + 'px';
    note.tip = tip;
  }

  /**
   * What the hover box says for a cell of the table of entries, or null when the cell gets none.
   * A Notes cell: the entry's whole notes. A name, a value or an address: all of it, but only
   * when it is cut off in its column (what can be read in the table needs no box).
   */
  function cellTipText(cell) {
    const tr = cell.closest('tr');
    const id = tr && tr.dataset.id != null ? Number(tr.dataset.id) : null;
    const item = id != null && S.table ? S.table.entries.find(x => x.id === id) : null;
    if (cell.classList.contains('notes')) return (item && item.entry.notes) || null;
    const copyRow = tr && tr.classList.contains('copy-row');
    if (!item && !copyRow) return null; // a group heading
    if (cell.scrollWidth <= cell.clientWidth) return null; // all of it is in view
    // (a copy's name cell may also hold where the copy is: "copy 1", then its address)
    if (cell.classList.contains('name')) return (item ? item.entry.name : [...cell.childNodes].map(n => n.textContent).join('  ')) || null;
    if (cell.classList.contains('val')) {
      const v = $('.v', cell); // (none while the value is being typed)
      if (!v || !v.textContent) return null;
      // (what the cell's own hint says, about the number behind a name and about linked copies,
      // goes into the box with the value)
      const now = (item && S.vals.get(item.id)) || {};
      const copies = now.copies || [];
      const differ = S.attached ? copies.filter(c => !c.same).length : 0;
      const named = S.attached && now.value_name != null && now.value_name === v.textContent;
      const behind = S.attached ? behindValue(now, named) : '';
      return v.textContent + (behind && '\n' + behind) + (differ ? `\n${differ} of ${copies.length} copies hold a different value right now.` : '');
    }
    if (cell.classList.contains('addr')) {
      // what is written, where that is right now, and how many copies are linked to it
      const expr = $('.expr', cell), now = $('.resolved', cell);
      const copies = item ? (item.entry.copies || []).length : 0;
      return [expr && expr.textContent, now && now.textContent ? '= ' + now.textContent : null, copies ? '+ ' + plural(copies, 'linked copy', 'linked copies') : null].filter(Boolean).join('\n') || null;
    }
    return null;
  }

  /** The pointer moved inside the table of entries: onto a cell that gets the hover box, or not. */
  function onCellHover(e) {
    const cell = e.target.closest ? e.target.closest('td') : null;
    if (cell === note.cell) return;
    hideNoteTip();
    const text = cell ? cellTipText(cell) : null;
    if (!text) return;
    note.cell = cell;
    // The cell's own hint (the browser's tooltip, "Click to change" and the like) would come up
    // next to the box: it is taken away while the pointer is here. The next look at the table's
    // values after the pointer has left puts it back (refreshTableValues).
    cell.removeAttribute('title');
    note.timer = setTimeout(() => {
      note.timer = null;
      if (note.cell === cell && cell.isConnected && !S.modalOpen) showNoteTip(cell, text);
    }, NOTE_TIP_PAUSE);
  }

  // ---- the tick box on a group heading: freezes or unfreezes everything inside the group.
  const groupBusy = new Set(); // groups whose freeze is on its way to the back end
  /** Show each group's tick box ticked when all its entries are frozen, in between when only some
   *  are. Entries that can't be read don't count, and with nothing else in it the box is off. */
  function syncGroupBoxes() {
    const boxes = $$('#entry-table tr.group input.grp-frz');
    if (!boxes.length || !S.table) return;
    const all = new Map(), frozen = new Map();
    for (const { id, entry } of S.table.entries) {
      const parts = groupParts(entry.group);
      const f = entryFrozen(id);
      if (!f && isGone(id)) continue;
      for (let d = 1; d <= parts.length; d++) {
        const path = groupKey(parts.slice(0, d));
        all.set(path, (all.get(path) || 0) + 1);
        if (f) frozen.set(path, (frozen.get(path) || 0) + 1);
      }
    }
    for (const box of boxes) {
      const path = box.closest('tr').dataset.group;
      if (groupBusy.has(path)) continue;
      const n = all.get(path) || 0, f = frozen.get(path) || 0;
      const checked = n > 0 && f === n, some = f > 0 && f < n;
      if (box.checked !== checked) box.checked = checked;
      if (box.indeterminate !== some) box.indeterminate = some;
      box.disabled = n === 0;
      box.title = n ? 'Freeze or unfreeze every entry in this group, the groups inside it included' : NONE_READ;
    }
  }

  /**
   * Freeze (`on` true) or unfreeze everything in a group, each entry its own way. With `on` left
   * out it works like a click on the tick box: unfreeze when everything is frozen, else freeze.
   */
  async function setGroupFrozen(path, on) {
    const ids = idsInGroup(path);
    if (on == null) on = !allFrozen(ids);
    if (on && !S.attached) { toast('Choose a program first.'); syncGroupBoxes(); return; }
    groupBusy.add(path);
    try {
      // what the window knows, until the next look at the table's values
      for (const id of await freezeEntries(ids, on)) {
        const v = S.vals.get(id), e = S.table.entries.find(x => x.id === id);
        if (v) v.frozen = on;
        if (e) e.frozen = on;
      }
    } finally {
      groupBusy.delete(path);
      syncGroupBoxes();
    }
  }

  /** Freeze checkbox: applies to every selected entry when the row is part of a multi-selection. */
  async function setFreeze(id, on, cb) {
    if (on && !S.attached) { cb.checked = false; toast('Choose a program first.'); return; }
    const all = S.entrySel.has(id) && S.entrySel.size > 1 ? [...S.entrySel] : [id];
    const ids = on ? withoutGone(all) : all;
    try {
      const warning = await invoke('entries_freeze', { ids, on });
      for (const x of ids) {
        const tr = $(`#entry-table tr[data-id="${x}"]`);
        if (!tr) continue;
        tr.classList.toggle('frozen', on);
        const c = $('td.c-frz input', tr);
        if (c) c.checked = on;
      }
      if (warning) toast(warning, 'error', 9000);
      if (on) sayLeftAlone(all);
      refreshTableValues();
    } catch (e) {
      cb.checked = !on;
      fail(e);
    }
  }

  /** Say how many of these entries were left out of a freeze, if any. */
  const sayLeftAlone = ids => {
    const n = ids.length - freezable(ids).length;
    if (n) toast(leftAlone(n));
  };

  function toggleFreezeSelected() {
    const ids = [...S.entrySel];
    if (ids.length) freezeEntries(ids, !allFrozen(ids));
  }

  let tableBusy = false;
  async function refreshTableValues() {
    if (tableBusy || !S.table || !S.table.entries.length) return;
    tableBusy = true;
    try {
      const vals = await invoke('table_values');
      S.vals = new Map(vals.map(v => [v.id, v]));
      const entries = new Map(S.table.entries.map(e => [e.id, e.entry]));
      for (const v of vals) {
        const tr = $(`#entry-table tr[data-id="${v.id}"]`);
        if (!tr) continue;
        const cb = $('td.c-frz input', tr);
        if (cb && cb.checked !== v.frozen && document.activeElement !== cb) cb.checked = v.frozen;
        tr.classList.toggle('frozen', !!(cb && cb.checked));
        if (entries.has(v.id)) showGone(tr, v.id, entries.get(v.id));
        const atd = $('td.addr', tr);
        const res = $('.resolved', atd);
        const txt = v.addr != null && !atd.dataset.plain ? hexA(v.addr) : '';
        if (res.textContent !== txt) res.textContent = txt;
        const copies = v.copies || [];
        // (a cell the hover box is on, or about to be, goes without its own hint meanwhile: onCellHover)
        const title = $('.expr', atd).textContent + (v.addr != null ? '\n= ' + hexA(v.addr) : '') + (copies.length ? '\n+ ' + plural(copies.length, 'linked copy', 'linked copies') : '');
        if (atd !== note.cell && atd.title !== title) atd.title = title;
        copies.forEach((c, k) => {
          const crow = $(`#entry-table tr.copy-row[data-parent="${v.id}"][data-k="${k}"]`);
          if (!crow) return;
          const ctd = $('td.val', crow);
          const ctext = !S.attached ? '—' : c.error ? '??' : c.value;
          if ($('.v', ctd).textContent !== ctext) $('.v', ctd).textContent = ctext;
          ctd.classList.toggle('err-val', S.attached && (!!c.error || !c.same));
          ctd.title = c.error || (c.same ? 'Same as the main value' : 'Different from the main value');
          const cres = $('.resolved', crow);
          const ct = c.addr != null && parseHex(c.expr) !== c.addr ? hexA(c.addr) : '';
          if (cres.textContent !== ct) cres.textContent = ct;
        });
        if (S.editing === v.id) continue;
        const td = $('td.val', tr);
        const vs = $('.v', td), diff = $('.diff', td);
        if (!vs || !diff) continue;
        const gone = isGone(v.id);
        let text, named = false;
        if (!S.attached) text = '—';
        else if (gone) text = '??';
        // (a number that is on the entry's list of names is shown by its name)
        else if (v.value_name != null) { text = v.value_name; named = true; }
        else text = v.value;
        if (vs.textContent !== text) vs.textContent = text;
        const differ = S.attached ? copies.filter(c => !c.same).length : 0;
        show(diff, differ > 0);
        const dtext = differ ? `≠ ${differ}` : '';
        if (diff.textContent !== dtext) diff.textContent = dtext;
        if (td !== note.cell) {
          const behind = S.attached && !gone ? behindValue(v, named) : '';
          td.title = gone ? `The game may not have this right now. It can't be changed or frozen until it can be read again.\n${v.error}`
            : differ ? `${differ} of ${copies.length} copies hold a different value right now. Click to change all of them.`
              : behind ? `${behind.replace(/\.$/, '')}. Click to change.` : 'Click to change';
        }
      }
      syncGroupBoxes(); // entries may have been frozen or unfrozen one by one, by a hotkey or by Claude
    } catch { /* ignore polling errors */ } finally { tableBusy = false; }
  }

  function updateEntrySel() {
    for (const tr of $$('#entry-table tbody tr[data-id]')) tr.classList.toggle('sel', S.entrySel.has(Number(tr.dataset.id)));
    const n = S.entrySel.size;
    $('#btn-entry-edit').disabled = n !== 1;
    $('#btn-entry-set').disabled = n === 0;
    $('#btn-entry-del').disabled = n === 0;
    $('#btn-entry-up').disabled = n !== 1;
    $('#btn-entry-down').disabled = n !== 1;
    const link = $('#btn-entry-link');
    const one = n === 1 && S.table ? S.table.entries.find(e => e.id === [...S.entrySel][0]) : null;
    const unlink = !!(one && (one.entry.copies || []).length);
    link.textContent = unlink ? 'Unlink copies' : 'Link copies';
    link.disabled = !(n >= 2 || unlink);
    link.title = unlink
      ? 'Split the linked copies back into separate entries'
      : 'Make the selected entries one entry. Use this when the game keeps the same value in several places: linked copies are changed, frozen and hotkeyed together.';
    $('#entry-sel').textContent = n > 1 ? `${n} selected · click a value to change them all` : '';
  }

  function visibleEntryIds() {
    return $$('#entry-table tbody tr[data-id]').map(tr => Number(tr.dataset.id));
  }

  function onEntryClick(e) {
    const gr = e.target.closest('tr.group');
    if (gr) {
      // (not from the tick box's own cell: a click that just misses the box shouldn't fold the group)
      if (!e.target.closest('td.c-frz')) toggleFold(gr.dataset.group);
      return;
    }
    const tr = e.target.closest('tr[data-id]');
    if (!tr) return;
    S.lastArea = 'table';
    const id = Number(tr.dataset.id);
    const td = e.target.closest('td');
    if (td && td.classList.contains('val') && !isGone(id) && !e.shiftKey && !e.ctrlKey && !e.metaKey) {
      let ids;
      if (S.entrySel.has(id) && S.entrySel.size > 1) {
        ids = [...S.entrySel]; // change every selected entry at once
      } else {
        S.entrySel.clear();
        S.entrySel.add(id);
        S.entryAnchor = id;
        updateEntrySel();
        ids = [id];
      }
      startValueEdit(id, td, ids);
      return;
    }
    const ids = visibleEntryIds();
    if (e.shiftKey && S.entryAnchor != null) {
      const a = ids.indexOf(S.entryAnchor), b = ids.indexOf(id);
      if (a >= 0 && b >= 0) {
        if (!e.ctrlKey) S.entrySel.clear();
        for (let i = Math.min(a, b); i <= Math.max(a, b); i++) S.entrySel.add(ids[i]);
      }
    } else if (e.ctrlKey || e.metaKey) {
      S.entrySel.has(id) ? S.entrySel.delete(id) : S.entrySel.add(id);
      S.entryAnchor = id;
    } else {
      S.entrySel.clear();
      S.entrySel.add(id);
      S.entryAnchor = id;
    }
    updateEntrySel();
  }

  /**
   * Inline value editor. `ids` are all the entries that get the typed value.
   * Enter sets the value. So does leaving the box (clicking somewhere else, Tab, switching to
   * another window), but only when the text was changed: looking at a value and clicking away
   * writes nothing. Esc throws the edit away.
   */
  function startValueEdit(id, td, ids) {
    if (!S.attached) { toast('Choose a program first.'); return; }
    if (S.editing === id) return;
    const left = ids.length - withoutGone(ids).length;
    ids = withoutGone(ids);
    const vs = $('.v', td);
    const shown = vs ? vs.textContent : td.textContent;
    const current = shown === '—' ? '' : shown;
    S.editing = id;
    const others = ids.filter(x => x !== id).map(x => $(`#entry-table tr[data-id="${x}"] td.val`)).filter(Boolean);
    others.forEach(c => { c.classList.add('multi-target'); });
    const inp = h('input', { type: 'text', value: current, spellcheck: 'false', title: ids.length > 1 ? `Enter, or clicking somewhere else, changes all ${ids.length} selected entries` : '' });
    const saved = [...td.childNodes];
    td.replaceChildren(inp);
    const st = $('#status-text');
    const before = [st.textContent, st.className];
    if (ids.length > 1) {
      st.textContent = `Type the value, then press Enter or click somewhere else to change all ${ids.length} selected entries (Esc to cancel).`;
      st.className = '';
    }
    inp.focus();
    inp.select();
    let done = false, pending = false;
    let names = null; // the list of names under the box, for an entry that has names for its values
    const finish = () => {
      if (done) return;
      done = true;
      if (names) names.close();
      if (S.editing === id) S.editing = null; // (another entry's box may have opened in the meantime)
      if (S.cancelEdit === finish) S.cancelEdit = null;
      others.forEach(c => { c.classList.remove('multi-target'); });
      if (td.isConnected) td.replaceChildren(...saved);
      if (ids.length > 1 && st.textContent.startsWith('Type the value')) [st.textContent, st.className] = before;
      refreshTableValues();
    };
    // a redraw of the table takes the box away: the half-typed text is dropped, never written
    S.cancelEdit = finish;
    const send = async (cmd, args) => {
      if (done || pending) return;
      pending = true;
      try {
        const res = await invoke(cmd, args);
        finish();
        if (ids.length > 1 || left) afterWrite(res, `Changed ${plural(ids.length, 'entry', 'entries')}. ${leftAlone(left)}`.trim());
        else if (res.warning) toast(res.warning, 'error', 9000);
      } catch (err) {
        fail(err);
        // still in the box (Enter): stay there to correct it. Already somewhere else: close it.
        if (document.activeElement !== inp) finish();
      } finally { pending = false; }
    };
    /** A row of the list was picked: its number goes in as the list has it, never read as a name. */
    const pick = number => send('entries_set_number', { ids, number });
    /** Set what the box says: the name that is marked in the list, if one is, or else the text as typed. */
    const commit = () => {
      const marked = names ? names.marked() : null;
      return marked != null ? pick(marked) : send('entries_set_value', { ids, text: inp.value });
    };
    inp.addEventListener('keydown', e => {
      if (names && names.key(e)) return; // (the arrow keys move through the list)
      if (e.key === 'Enter') {
        e.preventDefault();
        commit();
      } else if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        finish();
      }
    });
    inp.addEventListener('blur', () => {
      if (done || pending) return;
      if (inp.value === current) finish(); // nothing typed: nothing to write
      else commit();
    });
    inp.addEventListener('click', e => e.stopPropagation());
    // An entry with names for its values gets them as a list under the box. (With several
    // entries selected it is the list of the one whose value was clicked.)
    const item = S.table ? S.table.entries.find(x => x.id === id) : null;
    const map = item ? namesMap(item.entry) : null;
    if (map) {
      const now = S.vals.get(id) || {};
      names = openValueList(inp, namePairs(map), now.value_name, item.entry, pick);
    }
  }

  // ---- the list under a value's box, for an entry with names for its values. It shows every
  // name with its number; typing in the box narrows it, the arrow keys move through it, and a
  // click on a row sets that row's number. Like a picker's list, only the rows in view are in
  // the page, so a list of every item in a game is as quick as a short one.
  const VAL_MOST = 8; // how many rows the list shows at once, at most
  /**
   * Open the list under `inp`. `pairs`: [[number, name], …] in the order shown. `nameNow`: the
   * name the entry has right now, if its number is on the list. `onPick(number)` is called when a
   * row is clicked. Returns { marked, key, close } for the box that owns it.
   */
  function openValueList(inp, pairs, nameNow, entry, onPick) {
    const hay = pairs.map(([number, name]) => (name + '\n' + number).toLowerCase()); // what typing looks through
    const start = inp.value; // the text the box opened with: with it, every row is shown
    const at = nameNow == null ? -1 : pairs.findIndex(p => p[1] === nameNow); // the row the entry has now
    let shown = null; // the positions in `pairs` of the rows that match; null while all of them do
    let active = -1; // which of the rows that match is marked for Enter; -1: none, Enter takes the text
    let drawn = null; // the range of rows in the page now
    const count = () => (shown ? shown.length : pairs.length);
    const rowAt = i => (shown ? shown[i] : i);
    // is what was typed meant as a number? (An entry shown in hex reads "ff" as one.)
    const asNumber = text => numberOf(text) != null || (!!entry.hex && isInt(entry.type) && /^[+-]?[0-9a-f]+$/i.test(text.trim()));

    const space = h('div', { class: 'pick-space' });
    const none = h('div', { class: 'pick-none hidden', text: 'No name on the list matches. A number can still be typed.' });
    const list = h('div', { class: 'pick-list', role: 'listbox' }, space, none);
    const el = h('div', { class: 'pick-pop val-pop' }, list);
    el.style.setProperty('--pick-row', PICK_ROW + 'px');

    /** Put the rows that are in view (and a few around them) in the page. */
    const draw = force => {
      const n = count();
      const first = Math.max(0, Math.floor(list.scrollTop / PICK_ROW) - 3);
      const last = Math.min(n, Math.ceil((list.scrollTop + list.clientHeight) / PICK_ROW) + 3);
      if (!force && drawn && drawn[0] === first && drawn[1] === last) return;
      drawn = [first, last];
      const out = [];
      for (let i = first; i < last; i++) {
        const [number, name] = pairs[rowAt(i)];
        const row = h('div', {
          class: 'pick-row' + (i === active ? ' active' : '') + (rowAt(i) === at ? ' current' : ''), role: 'option', 'aria-selected': i === active ? 'true' : 'false',
          'data-i': i, title: name.length + number.length > 48 ? `${name}  (${number})` : null,
        }, h('span', { class: 't', text: name }), h('span', { class: 'n', text: number }));
        row.style.top = i * PICK_ROW + 'px';
        out.push(row);
      }
      list.replaceChildren(space, none, ...out);
    };
    /** Mark another row for Enter and bring it into view. */
    const mark = i => {
      const n = count();
      if (!n) return;
      active = Math.max(0, Math.min(n - 1, i));
      const top = active * PICK_ROW;
      if (top < list.scrollTop) list.scrollTop = top;
      else if (top + PICK_ROW > list.scrollTop + list.clientHeight) list.scrollTop = top + PICK_ROW - list.clientHeight;
      draw(true);
    };
    /** Keep the rows that have every word typed somewhere in their name or number. */
    const narrow = () => {
      const text = inp.value;
      const words = text === start ? [] : text.toLowerCase().split(/\s+/).filter(Boolean);
      shown = null;
      if (words.length) {
        shown = [];
        for (let i = 0; i < hay.length; i++) if (words.every(w => hay[i].includes(w))) shown.push(i);
      }
      const n = count();
      show(none, !n);
      space.style.height = n * PICK_ROW + 'px';
      place(); // (the list is as tall as the rows that are left)
      list.scrollTop = 0;
      // A name is being typed: the first row that matches is the one Enter takes. A number is
      // set as it was typed, whatever rows have it somewhere.
      active = words.length && n && !asNumber(text) ? 0 : -1;
      draw(true);
    };

    /**
     * Put the list under the box, or above it when there is more room there, inside the window,
     * as tall as its rows up to VAL_MOST of them. Which side it is on is settled when it opens,
     * for the whole list, so that it doesn't jump while the rows are narrowed.
     */
    let up = null;
    const place = () => {
      const edge = 8;
      const b = inp.getBoundingClientRect();
      el.style.width = Math.max(260, Math.min(440, b.width)) + 'px';
      const rest = el.getBoundingClientRect().height - list.getBoundingClientRect().height; // everything but the rows
      const fits = room => Math.floor((room - rest) / PICK_ROW);
      const below = fits(innerHeight - edge - b.bottom - 2), above = fits(b.top - 2 - edge);
      if (up === null) up = below < Math.min(pairs.length, 4) && above > below;
      const want = count() ? Math.min(count(), VAL_MOST) : 2; // (two rows' room for the line that says nothing matches)
      list.style.height = Math.max(1, Math.min(want, up ? above : below)) * PICK_ROW + 'px';
      const r = el.getBoundingClientRect();
      el.style.left = Math.max(edge, Math.min(b.left, innerWidth - edge - r.width)) + 'px';
      el.style.top = Math.max(edge, up ? b.top - 2 - r.height : b.bottom + 2) + 'px';
    };
    // what is behind the list moved (the table was scrolled, the window resized): the list follows its box
    const onMove = e => { if (!(e.target instanceof Node) || !el.contains(e.target)) { place(); draw(false); } };

    const close = () => {
      el.remove();
      document.removeEventListener('scroll', onMove, true);
      window.removeEventListener('resize', onMove);
    };
    inp.addEventListener('input', narrow);
    list.addEventListener('scroll', () => draw(false));
    list.addEventListener('click', e => {
      const r = e.target.closest('.pick-row');
      if (r) onPick(pairs[rowAt(Number(r.dataset.i))][0]);
    });
    // a click in the list leaves the keyboard in the value's box
    el.addEventListener('mousedown', e => e.preventDefault());

    list.style.height = '0px'; // (until it has its height, so that no row is drawn that won't be in view)
    document.body.append(el);
    space.style.height = pairs.length * PICK_ROW + 'px';
    place();
    document.addEventListener('scroll', onMove, true);
    window.addEventListener('resize', onMove);
    // start where the name the entry has now is, with a little of what is above it
    if (at > 0) list.scrollTop = Math.max(0, (at - 2) * PICK_ROW);
    draw(true);

    return {
      close,
      /** The number of the row that is marked for Enter, or null when none is. */
      marked: () => (active >= 0 && active < count() ? pairs[rowAt(active)][0] : null),
      /** The arrow keys move the mark; with no row marked yet they start from the row the entry has now. */
      key: e => {
        const page = Math.max(1, Math.floor(list.clientHeight / PICK_ROW) - 1);
        const by = { ArrowDown: 1, ArrowUp: -1, PageDown: page, PageUp: -page }[e.key];
        if (!by) return false;
        e.preventDefault();
        const from = active >= 0 ? active : (shown ? -1 : at);
        mark(from < 0 ? 0 : from + by);
        return true;
      },
    };
  }

  /** One value for several entries (toolbar "Set value…" or Enter). */
  function openSetValueDialog(ids) {
    if (!ids.length || !S.table) return;
    if (!S.attached) { toast('Choose a program first.'); return; }
    const left = ids.length - withoutGone(ids).length;
    ids = withoutGone(ids);
    if (!ids.length) { toast(leftAlone(left)); return; }
    const items = S.table.entries.filter(e => ids.includes(e.id));
    const types = [...new Set(items.map(e => SHORT[e.entry.type] || e.entry.type))];
    const places = items.reduce((n, e) => n + 1 + (e.entry.copies || []).length, 0);
    // One entry that has names for its values: a name can be typed too, and the box offers them.
    // (The list under a value in the table is the place for a long list; here it is the
    // browser's own list of suggestions, for up to a few hundred names.)
    const pairs = items.length === 1 ? namePairs(namesMap(items[0].entry)) : [];
    const offered = pairs.length && pairs.length <= 500 ? h('datalist', { id: 'set-names' }, pairs.map(([number, name]) => h('option', { value: name, label: number }))) : null;
    const inp = h('input', { type: 'text', spellcheck: 'false', placeholder: pairs.length ? 'new value, or a name from its list' : 'new value', list: offered ? 'set-names' : null });
    const go = async () => {
      const res = await invoke('entries_set_value', { ids, text: inp.value });
      afterWrite(res, `Changed ${plural(places, 'place', 'places')} in memory.`);
      refreshTableValues();
    };
    const label = items.length === 1
      ? `New value for "${items[0].entry.name}"` + (places > 1 ? ` and its ${plural(places - 1, 'copy', 'copies')}:` : ':')
      : `New value for ${items.length} entries (${plural(places, 'place', 'places')} in memory):`;
    let m;
    inp.addEventListener('keydown', async e => {
      if (e.key !== 'Enter') return;
      e.preventDefault();
      try { await go(); m.close(); } catch (err) { fail(err); }
    });
    m = openModal({
      title: 'Set value',
      body: [h('p', { text: label }), inp, offered,
        left ? h('p', { class: 'help', text: `${plural(left, 'entry', 'entries')} ${CANT_BE_READ} and ${left === 1 ? 'is' : 'are'} left alone.` }) : null,
        types.length > 1 ? h('p', { class: 'help', text: `These entries have different types (${types.join(', ')}); each one gets the value in its own type.` }) : null],
      buttons: [{ label: 'Cancel' }, { label: 'Set', kind: 'primary', onClick: go }],
    });
  }

  /** "Link copies" for 2+ selected entries, "Unlink copies" for one entry that has copies. */
  async function linkOrUnlink() {
    const ids = [...S.entrySel];
    if (ids.length === 1) {
      const it = S.table.entries.find(e => e.id === ids[0]);
      if (!it || !(it.entry.copies || []).length) return;
      const tok = S.stateToken;
      if (!(await confirmBox('Unlink copies', `Split "${it.entry.name}" back into ${it.entry.copies.length + 1} separate entries?`, 'Unlink')) || S.stateToken !== tok) return;
      try {
        const newIds = await invoke('entry_unlink', { id: ids[0] });
        S.entrySel = new Set([ids[0], ...newIds]);
        await loadTable();
        toast('Unlinked. Each copy is a separate entry again.', 'ok');
      } catch (e) { fail(e); }
      return;
    }
    if (ids.length < 2) return;
    try {
      const id = await invoke('entries_link', { ids });
      S.entrySel = new Set([id]);
      S.expanded.add(id);
      await loadTable();
      const it = S.table.entries.find(e => e.id === id);
      toast(`Linked. "${it ? it.entry.name : 'The entry'}" now changes ${ids.length} places together. Use Edit… to rename it.`, 'ok', 6000);
    } catch (e) { fail(e); }
  }

  async function deleteSelectedEntries() {
    const ids = [...S.entrySel];
    if (!ids.length) return;
    const tok = S.stateToken;
    const ok = await confirmBox('Delete entries', ids.length === 1 ? 'Delete this entry from the table?' : `Delete ${ids.length} entries from the table?`, 'Delete', true);
    if (!ok || S.stateToken !== tok) return;
    try {
      await invoke('entry_delete', { ids });
      S.entrySel.clear();
      await loadTable();
      announce(ids.length === 1 ? 'Deleted 1 entry.' : `Deleted ${ids.length} entries.`);
    } catch (e) { fail(e); }
  }

  /**
   * ▲ and ▼ move the selected entry one place among what it is drawn next to: inside a group
   * that is the group's own entries, outside any group the table's entries and groups (a group
   * is stepped over whole). At the first or last of those, nothing happens.
   */
  async function moveSelected(dir) {
    const [id] = [...S.entrySel];
    if (id == null || !S.table) return;
    const entries = S.table.entries;
    const row = entries.find(e => e.id === id);
    if (!row) return;
    const tree = tableTree(entries);
    let at = tree;
    for (const name of groupParts(row.entry.group)) at = at.inner.get(name);
    const beside = at === tree ? at.items : at.items.filter(x => !x.items);
    let next = beside[beside.indexOf(row) + dir];
    if (!next) return;
    // A group is where its first entry is in the file. Going to that entry's place puts the
    // selected entry on the far side of it, which is the far side of the whole group.
    while (next.items) next = next.items[0];
    try {
      await invoke('entry_move', { id, delta: entries.indexOf(next) - entries.indexOf(row) });
      await loadTable();
    } catch (e) { fail(e); }
  }

  // ------------------------------------------------------------------ entry editor
  const CODE_NAMES = {
    Space: 'Space', Tab: 'Tab', Enter: 'Enter', NumpadEnter: 'Enter', Backspace: 'Backspace', Pause: 'Pause',
    CapsLock: 'CapsLock', PageUp: 'PageUp', PageDown: 'PageDown', End: 'End', Home: 'Home',
    ArrowLeft: 'Left', ArrowUp: 'Up', ArrowRight: 'Right', ArrowDown: 'Down', PrintScreen: 'PrintScreen',
    Insert: 'Insert', Delete: 'Delete', NumpadMultiply: 'NumMultiply', NumpadAdd: 'NumAdd',
    NumpadSubtract: 'NumSubtract', NumpadDecimal: 'NumDecimal', NumpadDivide: 'NumDivide', NumLock: 'NumLock',
    ScrollLock: 'ScrollLock', Semicolon: ';', Equal: '=', Comma: ',', Minus: '-', Period: '.', Slash: '/',
    Backquote: '`', BracketLeft: '[', Backslash: '\\', BracketRight: ']', Quote: "'",
  };
  function keyNameFromCode(code) {
    if (/^Key[A-Z]$/.test(code)) return code.slice(3);
    if (/^Digit[0-9]$/.test(code)) return code.slice(5);
    if (/^Numpad[0-9]$/.test(code)) return 'Num' + code.slice(6);
    if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
    return CODE_NAMES[code] || null;
  }
  const MOUSE_NAMES = { 1: 'MouseMiddle', 3: 'Mouse4', 4: 'Mouse5' };

  function hotkeyRow(hk, onRemove) {
    const keys = h('input', { type: 'text', class: 'keys', value: hk.keys || '', placeholder: 'e.g. Ctrl+F1', spellcheck: 'false' });
    const rec = h('button', { class: 'btn small rec', text: 'Record', title: 'Press this, then press the key combination' });
    const action = h('select', {}, ACTIONS.map(([k, l]) => h('option', { value: k, text: l })));
    action.value = hk.action || 'toggle_freeze';
    const val = h('input', { type: 'text', value: hk.value || '', placeholder: 'value', spellcheck: 'false' });
    const del = h('button', { class: 'btn small', text: '✕', title: 'Remove this hotkey' });
    const syncVal = () => {
      const a = action.value;
      val.disabled = !(a === 'set' || a === 'increase' || a === 'decrease');
      val.placeholder = a === 'set' ? 'value' : a === 'increase' || a === 'decrease' ? 'amount (default: step)' : '';
    };
    action.addEventListener('change', syncVal);
    syncVal();
    let stop = null;
    rec.addEventListener('click', () => {
      if (stop) { stop(); return; }
      rec.classList.add('on');
      rec.textContent = 'Press keys…';
      const onKey = e => {
        if (['Control', 'Shift', 'Alt', 'Meta'].includes(e.key)) return;
        e.preventDefault();
        e.stopPropagation();
        if (e.code === 'Escape') { stop(); return; }
        const name = keyNameFromCode(e.code);
        if (!name) { toast(`That key (${e.code}) can't be used as a hotkey.`); return; }
        keys.value = (e.ctrlKey ? 'Ctrl+' : '') + (e.shiftKey ? 'Shift+' : '') + (e.altKey ? 'Alt+' : '') + name;
        stop();
      };
      const onMouse = e => {
        const name = MOUSE_NAMES[e.button];
        if (!name) return;
        e.preventDefault();
        keys.value = (e.ctrlKey ? 'Ctrl+' : '') + (e.shiftKey ? 'Shift+' : '') + (e.altKey ? 'Alt+' : '') + name;
        stop();
      };
      stop = () => {
        window.removeEventListener('keydown', onKey, true);
        window.removeEventListener('mousedown', onMouse, true);
        rec.classList.remove('on');
        rec.textContent = 'Record';
        stop = null;
      };
      window.addEventListener('keydown', onKey, true);
      window.addEventListener('mousedown', onMouse, true);
    });
    const row = h('div', { class: 'hk-row' }, keys, rec, action, val, del);
    del.addEventListener('click', () => { if (stop) stop(); row.remove(); onRemove && onRemove(); });
    row._get = () => ({ keys: keys.value.trim(), action: action.value, value: val.disabled || !val.value.trim() ? null : val.value.trim() });
    return row;
  }

  function openEntryEditor(existing, preset) {
    const src = existing ? existing.entry : (preset || { name: 'New entry', type: 'u32', address: '' });
    const groups = groupNames(); // whole paths, the groups other groups are in included

    const name = h('input', { type: 'text', value: src.name || '' });
    const vtype = h('select', {});
    fillVtypeSelect(vtype, src.type || 'u32');
    const length = h('input', { type: 'number', min: 1, max: 4096, value: src.length || 16 });
    const lengthField = h('label', { class: 'field' }, h('span', { text: 'Length (bytes)' }), length);

    let mode = src.pattern ? 'pattern' : 'address';
    const segA = h('button', { text: 'Address' });
    const segP = h('button', { text: 'Byte pattern (signature)' });
    const seg = h('div', { class: 'seg' }, segA, segP);

    const address = h('input', { type: 'text', value: src.address || '', placeholder: 'e.g. Game.exe+1A2B3C or 1F2A3B4C5D0', spellcheck: 'false', class: 'mono' });
    const addrBox = h('div', { class: 'field wide' }, h('span', { text: 'Address' }), address,
      h('div', { class: 'help', text: 'A hex address, or program-file + offset (stays valid between game restarts). You can also use [ ] to read a pointer, e.g. [Game.exe+1A2B]+18.' }));

    const p = src.pattern || {};
    const pBytes = h('input', { type: 'text', value: p.bytes || '', placeholder: 'e.g. 48 8B 05 ?? ?? ?? ?? 48 85 C0', spellcheck: 'false', class: 'mono' });
    const pModule = h('input', { type: 'text', value: p.module || '', placeholder: 'e.g. Game.exe (recommended)', spellcheck: 'false' });
    const ripOn = h('input', { type: 'checkbox', checked: p.rip_disp != null });
    const ripDisp = h('input', { type: 'number', min: 0, value: p.rip_disp ?? 3 });
    const ripEnd = h('input', { type: 'number', min: 0, value: p.rip_end ?? '', placeholder: 'auto' });
    const pAdd = h('input', { type: 'text', value: p.add ? stripHex(p.add) : '', placeholder: '0', class: 'mono' });
    const ripFields = h('div', { class: 'ed-grid' },
      h('label', { class: 'field' }, h('span', { text: 'Displacement at byte' }), ripDisp),
      h('label', { class: 'field' }, h('span', { text: 'Instruction ends at byte' }), ripEnd));
    const patBox = h('div', { class: 'wide' },
      h('div', { class: 'ed-grid' },
        h('label', { class: 'field wide' }, h('span', { text: 'Bytes to search for (?? = any byte)' }), pBytes),
        h('label', { class: 'field' }, h('span', { text: 'Search in program file' }), pModule),
        h('label', { class: 'field' }, h('span', { text: 'Then add (hex)' }), pAdd),
        h('label', { class: 'check wide' }, ripOn, 'Read the address from the instruction found (x64 "[rip+…]" code)'),
        h('div', { class: 'wide' }, ripFields)),
      h('div', { class: 'help', text: 'A pattern finds the spot again even after the game is updated. Copy it from a guide or a Cheat Engine script.' }));
    ripOn.addEventListener('change', () => show(ripFields, ripOn.checked));
    show(ripFields, ripOn.checked);

    // offsets
    const offWrap = h('div', { class: 'offsets' });
    const addOff = h('button', { class: 'btn small', text: '+ Add offset' });
    const offInputs = [];
    const renderOffs = () => {
      offWrap.replaceChildren();
      offInputs.forEach((inp, i) => {
        const del = h('button', { class: 'btn small icon-btn', text: '✕', title: 'Remove' });
        del.addEventListener('click', () => { offInputs.splice(i, 1); renderOffs(); schedulePreview(); });
        offWrap.append(h('span', { class: 'arrow', text: '→' }), h('span', { class: 'off' }, inp, del));
      });
      offWrap.append(addOff);
    };
    const newOff = v => {
      const inp = h('input', { type: 'text', value: v, placeholder: 'hex', spellcheck: 'false' });
      inp.addEventListener('input', () => schedulePreview());
      return inp;
    };
    (src.offsets || []).forEach(o => { offInputs.push(newOff(stripHex(o))); });
    addOff.addEventListener('click', () => { const i = newOff(''); offInputs.push(i); renderOffs(); i.focus(); });
    renderOffs();
    const offBox = h('div', { class: 'field wide' }, h('span', { text: 'Pointer offsets (optional)' }), offWrap,
      h('div', { class: 'help', text: 'For a pointer chain: at each step CaelBit reads the address stored at the current spot, then adds the offset (hex). Leave empty for a plain address.' }));

    // linked copies
    const copyWrap = h('div', { class: 'copies-list' });
    const copyInputs = [];
    const addCopyBtn = h('button', { class: 'btn small', text: '+ Add copy' });
    const renderCopies = () => {
      copyWrap.replaceChildren();
      copyInputs.forEach((inp, i) => {
        const del = h('button', { class: 'btn small icon-btn', text: '✕', title: 'Remove this copy' });
        del.addEventListener('click', () => { copyInputs.splice(i, 1); renderCopies(); schedulePreview(); });
        copyWrap.append(h('div', { class: 'copy' }, inp, del));
      });
      copyWrap.append(addCopyBtn);
    };
    const newCopy = v => {
      const inp = h('input', { type: 'text', value: v, placeholder: 'e.g. 4E3099541A0 or [Game.exe+10]+8', spellcheck: 'false', class: 'mono' });
      inp.addEventListener('input', () => schedulePreview());
      return inp;
    };
    (src.copies || []).forEach(c => { copyInputs.push(newCopy(c)); });
    addCopyBtn.addEventListener('click', () => { const i = newCopy(''); copyInputs.push(i); renderCopies(); i.focus(); });
    renderCopies();
    const copyBox = h('div', { class: 'field wide' }, h('span', { text: 'Linked copies (optional)' }), copyWrap,
      h('div', { class: 'help', text: 'Other places where the game keeps the same value. Changing, freezing and hotkeys write to all of them at once; the value shown is read from the main address above.' }));

    const group = h('input', { type: 'text', value: src.group || '', list: 'grp-list', placeholder: 'optional', title: GROUP_PATH_HELP });
    const glist = h('datalist', { id: 'grp-list' }, groups.map(g => h('option', { value: g })));
    const hex = h('input', { type: 'checkbox', checked: !!src.hex });
    const mult = h('input', { type: 'text', id: 'ed-multiplier', value: src.multiplier ?? '', placeholder: 'none', spellcheck: 'false' });
    const multHelp = h('div', { class: 'help wide', id: 'ed-multiplier-help' });
    const step = h('input', { type: 'text', value: src.step || '', placeholder: '1' });
    const notes = h('textarea', { rows: 2, value: src.notes || '', placeholder: 'optional' });

    const hkList = h('div', {});
    (src.hotkey || []).forEach(k => { hkList.append(hotkeyRow(k)); });
    const addHk = h('button', { class: 'btn small', text: '+ Add hotkey' });
    addHk.addEventListener('click', () => hkList.append(hotkeyRow({ action: 'toggle_freeze' })));

    // what freezing does to this entry (numbers only)
    let frzWay = freezeWay(src);
    const frzHelp = h('div', { class: 'help', id: 'ed-freeze-help' });
    const frzSeg = h('div', { class: 'seg', id: 'ed-freeze' }, FREEZE_WAYS.map(([key, label]) => {
      const b = h('button', { type: 'button', 'data-way': key, text: label });
      b.addEventListener('click', () => { frzWay = key; syncFreeze(); });
      return b;
    }));
    const syncFreeze = () => {
      for (const b of frzSeg.children) b.classList.toggle('on', b.dataset.way === frzWay);
      frzHelp.textContent = FREEZE_WAYS.find(w => w[0] === frzWay)[2];
    };
    syncFreeze();
    const frzBox = h('div', { class: 'field wide' }, h('span', { text: 'When frozen' }), h('div', {}, frzSeg), frzHelp);

    // names for the entry's values (numbers only): rows of number and name, and the name of the
    // list when it is one of the table's, which other entries can use too
    const tableLists = (S.table && S.table.lists) || [];
    const listNamed = name => tableLists.find(l => l.name === name.trim()) || null;
    const srcList = sharedList(src);
    const vnWrap = h('div', { class: 'vn-rows' });
    const vnRows = []; // one for each row: { number, name, el }
    let vnTouched = false; // the rows were changed by hand since they were put there
    const renderNames = () => vnWrap.replaceChildren(...vnRows.map(r => r.el));
    const newNameRow = (number, name) => {
      const r = {
        number: h('input', { type: 'text', class: 'vn-num mono', value: number, placeholder: 'number', spellcheck: 'false', 'aria-label': 'Number' }),
        name: h('input', { type: 'text', class: 'vn-name', value: name, placeholder: 'the name shown for it', spellcheck: 'false', 'aria-label': 'Name' }),
      };
      const del = h('button', { class: 'btn small icon-btn', type: 'button', text: '✕', title: 'Remove this name' });
      r.el = h('div', { class: 'vn-row' }, r.number, h('span', { class: 'arrow', text: '=' }), r.name, del);
      for (const inp of [r.number, r.name]) inp.addEventListener('input', () => { vnTouched = true; });
      del.addEventListener('click', () => { vnRows.splice(vnRows.indexOf(r), 1); vnTouched = true; renderNames(); });
      return r;
    };
    const setNameRows = names => {
      vnRows.length = 0;
      for (const [number, name] of namePairs(names)) vnRows.push(newNameRow(number, name));
      vnTouched = false;
      renderNames();
    };
    setNameRows(srcList ? srcList.values : src.values);
    const vnAdd = h('button', { class: 'btn small', id: 'ed-names-add', type: 'button', text: '+ Add a name' });
    vnAdd.addEventListener('click', () => { const r = newNameRow('', ''); vnRows.push(r); renderNames(); r.number.focus(); });
    const vnList = h('input', { type: 'text', id: 'ed-names-list', value: srcList ? srcList.name : '', list: 'vn-lists', placeholder: 'optional', spellcheck: 'false' });
    const vnLists = h('datalist', { id: 'vn-lists' }, tableLists.map(l => h('option', { value: l.name })));
    const vnNote = h('div', { class: 'help', id: 'ed-names-note' });
    /** How many other entries take their names from the table's list called `name`. */
    const usedByOthers = name => S.table.entries.filter(x => (!existing || x.id !== existing.id) && (sharedList(x.entry) || {}).name === name).length;
    const syncNames = () => {
      const name = vnList.value.trim();
      const others = name && listNamed(name) ? usedByOthers(name) : 0;
      vnNote.textContent = !name ? 'Give the list a name to use it for other entries too. Without one, these names belong to this entry alone.'
        : others ? `${plural(others, 'other entry uses', 'other entries use')} the list ${name}. A change to it here changes it there too.`
          : `Other entries can use this list by the name ${name}.`;
    };
    vnList.addEventListener('input', () => {
      // the name of a list the table has: the rows show what that list holds, unless rows were
      // typed here already (those would then go into the list, as the line under the box says)
      const known = listNamed(vnList.value);
      if (known && !vnTouched) setNameRows(known.values);
      syncNames();
    });
    syncNames();
    const namesBox = h('div', { class: 'ed-names', id: 'ed-names' },
      h('div', { class: 'sub', text: 'Names for its values (optional)' }),
      h('div', { class: 'help', text: 'Give numbers a name, like 0 = Off and 1 = On. The table then shows the name where the number was, and offers the names when you change the value. Any other number can still be typed.' }),
      vnWrap,
      h('div', {}, vnAdd),
      h('label', { class: 'field' }, h('span', { text: 'Name of this list' }), vnList, vnLists),
      vnNote);
    /** The names in the rows, as a map from number to name. A row left empty doesn't count; a sentence is thrown for a row that can't be used. */
    const collectNames = () => {
      const out = {};
      for (const r of vnRows) {
        const number = r.number.value.trim(), name = r.name.value.trim();
        if (!number && !name) continue;
        if (!number || !name) throw new Error('A row needs both a number and its name.');
        if (numberOf(number) == null) throw new Error(`"${number}" isn't a number.` + (number.includes(',') ? NO_COMMAS : ''));
        if (Object.keys(out).some(k => numberOf(k) === numberOf(number))) throw new Error(`The number ${number} is there twice.`);
        out[number] = name;
      }
      return out;
    };
    const sameNames = (a, b) => JSON.stringify(namePairs(a)) === JSON.stringify(namePairs(b));

    const preview = h('div', { class: 'preview', text: S.attached ? 'Checking…' : 'Choose a program to see a live preview.' });
    const hexLabel = h('label', { class: 'check' }, hex, 'Show as hex');
    const numOnly = [hexLabel,
      h('label', { class: 'field' }, h('span', { text: 'Step for increase/decrease' }), step),
      frzBox,
      namesBox,
      h('label', { class: 'field' }, h('span', { text: 'Multiplier (optional)' }), mult),
      multHelp];
    /** What the multiplier typed so far means for the rest: no hex, and numbers that are the game's. */
    const syncMult = () => {
      let has = true; // (a text that can't be one is on its way to being one)
      try { has = multiplierOf(mult.value) != null; } catch { /* said when the entry is saved, and in the preview */ }
      if (has) hex.checked = false;
      hex.disabled = has;
      hexLabel.title = has ? "An entry with a multiplier can't be shown as hex" : 'Values you type for this entry are then read as hex too';
      multHelp.textContent = 'For a game that keeps 500 as 50000000: with 100000 here, the table shows and takes 500.'
        + (has ? " The step, the hotkeys and the names for its values are the game's numbers then too. Ones you typed before aren't converted." : '');
    };

    const syncType = () => {
      const num = isNumeric(vtype.value);
      show(lengthField, !num);
      numOnly.forEach(x => { show(x, num); });
      show(hexLabel, isInt(vtype.value));
    };
    const syncMode = () => {
      segA.classList.toggle('on', mode === 'address');
      segP.classList.toggle('on', mode === 'pattern');
      show(addrBox, mode === 'address');
      show(patBox, mode === 'pattern');
    };
    segA.addEventListener('click', () => { mode = 'address'; syncMode(); schedulePreview(); });
    segP.addEventListener('click', () => { mode = 'pattern'; syncMode(); schedulePreview(); });
    vtype.addEventListener('change', () => { syncType(); schedulePreview(); });

    function collect() {
      const vt = vtype.value;
      const e = {
        name: name.value.trim() || 'New entry',
        type: vt,
        length: isNumeric(vt) ? null : Math.max(1, Math.min(4096, parseInt(length.value, 10) || 16)),
        address: null,
        pattern: null,
        offsets: offInputs.map(i => i.value.trim()).filter(Boolean),
        copies: copyInputs.map(i => i.value.trim()).filter(Boolean),
        group: groupPath(group.value) || null,
        hex: isInt(vt) && hex.checked,
        multiplier: isNumeric(vt) ? multiplierOf(mult.value) : null,
        step: isNumeric(vt) && step.value.trim() ? step.value.trim() : null,
        freeze: isNumeric(vt) ? frzWay : 'hold',
        hotkey: [...hkList.children].map(r => r._get()).filter(k => k.keys),
        notes: notes.value.trim() || null,
        // (the names for its values are read from their rows when the entry is saved)
        list: null,
        values: {},
      };
      if (mode === 'address') e.address = address.value.trim();
      else {
        const pat = { bytes: pBytes.value.trim(), module: pModule.value.trim() || null };
        if (ripOn.checked) {
          pat.rip_disp = parseInt(ripDisp.value, 10) || 0;
          if (ripEnd.value !== '') pat.rip_end = parseInt(ripEnd.value, 10);
        }
        if (pAdd.value.trim()) pat.add = pAdd.value.trim();
        e.pattern = pat;
      }
      for (const o of e.offsets) if (parseHex(o.replace(/^-/, '')) == null) throw new Error(`Offset "${o}" isn't a hex number.`);
      if (e.pattern && pAdd.value.trim() && parseHex(pAdd.value.replace(/^-/, '')) == null) throw new Error('"Then add" must be a hex number.');
      return e;
    }

    let pvTimer = null, pvAlive = true;
    async function runPreview() {
      if (!pvAlive) return;
      if (!S.attached) { preview.textContent = 'Choose a program to see a live preview.'; return; }
      let e;
      try { e = collect(); } catch (err) { preview.replaceChildren(h('span', { class: 'bad', text: errText(err) })); return; }
      if ((mode === 'address' && !e.address) || (mode === 'pattern' && !e.pattern.bytes)) {
        preview.textContent = mode === 'address' ? 'Type an address to see where it points.' : 'Type a byte pattern to search for.';
        return;
      }
      try {
        const out = await invoke('entry_preview', { entry: e });
        if (!pvAlive) return;
        preview.replaceChildren();
        if (out.addr != null) preview.append('Points to ', h('span', { class: 'ok', text: hexA(out.addr) }), out.place && !out.place.startsWith('0x') ? `  (${out.place})` : '');
        if (out.value != null) preview.append('   ·   value: ', h('span', { class: 'ok', text: out.value }), out.in_memory != null ? `  (${out.in_memory} in memory)` : '');
        if (out.error) preview.append(out.addr != null ? '   ·   ' : '', h('span', { class: 'bad', text: out.error }));
        const cps = out.copies || [];
        if (cps.length) {
          const bad = cps.filter(c => !c.same);
          preview.append(h('br'), 'Copies: ', bad.length ? h('span', { class: 'bad', text: `${bad.length} of ${cps.length} differ` }) : h('span', { class: 'ok', text: cps.length === 1 ? 'the copy matches' : `all ${cps.length} match` }));
          for (const c of bad.filter(x => x.error)) preview.append(h('br'), h('span', { class: 'bad', text: `${c.expr}: ${c.error}` }));
        }
      } catch (err) { preview.replaceChildren(h('span', { class: 'bad', text: errText(err) })); }
    }
    const schedulePreview = () => { clearTimeout(pvTimer); pvTimer = setTimeout(runPreview, 350); };
    const pvInterval = setInterval(runPreview, 1500);
    for (const inp of [address, pBytes, pModule, ripDisp, ripEnd, pAdd, length]) inp.addEventListener('input', schedulePreview);
    ripOn.addEventListener('change', schedulePreview);
    hex.addEventListener('change', schedulePreview);
    mult.addEventListener('input', () => { syncMult(); schedulePreview(); });

    const body = [
      h('div', { class: 'ed-grid' },
        h('label', { class: 'field wide' }, h('span', { text: 'Name' }), name),
        h('label', { class: 'field' }, h('span', { text: 'Value type' }), vtype),
        lengthField,
        numOnly[4],
        numOnly[5],
        numOnly[0]),
      h('div', { class: 'sub', text: 'Where is it?' }),
      seg,
      h('div', { class: 'ed-grid' }, addrBox, patBox, offBox, copyBox),
      preview,
      h('div', { class: 'ed-grid' },
        h('label', { class: 'field' }, h('span', { text: 'Group' }), group, glist),
        numOnly[1],
        numOnly[2]),
      numOnly[3],
      h('div', { class: 'sub', text: 'Hotkeys (work while the game is in front)' }),
      hkList,
      h('div', {}, addHk),
      h('label', { class: 'field' }, h('span', { text: 'Notes' }), notes),
    ];
    syncType();
    syncMult();
    syncMode();
    openModal({
      title: existing ? 'Edit entry' : 'Add an entry',
      wide: true,
      body,
      onClose: () => { pvAlive = false; clearInterval(pvInterval); clearTimeout(pvTimer); },
      buttons: [
        { label: 'Cancel' },
        {
          label: existing ? 'Save changes' : 'Add to table', kind: 'primary', onClick: async () => {
            let e;
            try { e = collect(); } catch (err) { toast(errText(err)); return true; }
            if (mode === 'address' && !e.address) { toast('Type an address.'); address.focus(); return true; }
            if (mode === 'pattern' && !e.pattern.bytes) { toast('Type the bytes to search for.'); pBytes.focus(); return true; }
            // Names for its values: with a list name they go to the table under that name and
            // the entry only names the list; without one they are the entry's own.
            if (isNumeric(e.type)) {
              let names;
              try { names = collectNames(); } catch (err) { toast(errText(err)); return true; }
              const listName = vnList.value.trim();
              if (listName && anyNames(names)) {
                e.list = listName;
                const known = listNamed(listName);
                if (!known || !sameNames(known.values, names)) await invoke('table_set_list', { name: listName, values: names });
              } else e.values = names;
            }
            if (existing) await invoke('entry_update', { id: existing.id, entry: e });
            else {
              const id = await invoke('entry_add', { entry: e });
              S.entrySel = new Set([id]);
            }
            await loadTable();
          },
        },
      ],
    });
    schedulePreview();
  }

  function editSelected() {
    const [id] = [...S.entrySel];
    const item = S.table && S.table.entries.find(e => e.id === id);
    if (item) openEntryEditor(item);
  }

  // ------------------------------------------------------------------ table file actions
  async function guardDirty() {
    if (!S.dirty) return true;
    return confirmBox('Unsaved changes', 'Your table has unsaved changes. Continue without saving them?', 'Continue without saving', true);
  }

  async function tableNew() {
    const tok = S.stateToken;
    if (!(await guardDirty()) || S.stateToken !== tok) return;
    try {
      await invoke('table_new');
      bumpStateToken();
      S.entrySel.clear();
      S.expanded.clear();
      await loadTable(true);
      await loadExts();
      pollStatus();
      announce('Started a new table.');
    } catch (e) { showErrorDialog("Couldn't start a new table", "CaelBit couldn't reset the current table.", errText(e)); }
  }

  async function afterTableOpened(t) {
    bumpStateToken();
    S.entrySel.clear();
    S.expanded.clear();
    await loadTable(true); // with every group folded
    await loadExts();
    pollStatus();
    const safeName = neutralizeBidi(t.name);
    toast(`Opened "${safeName}"${t.version ? `, version ${t.version}` : ''} (${t.entries.length} entries)`, 'ok');
    announce(`Opened table ${safeName}`);
    await extensionsAfterOpen(t);
  }

  // ---- the extensions a table comes with, at the moment the table is opened. The back end
  // remembers, for each table, what was last chosen for each of its extensions. It has done what
  // Settings says and reports it in its answer to the open (t.extensions_on_open): it turned on
  // the ones to turn on, or, when there is an extension nothing was chosen for yet (or whose
  // script has changed), it turned nothing on and left it to the window to ask about those
  // (ext.ask). That answer comes once per open, so the question can't be asked twice. The Table
  // tab stays in front throughout.
  const EXT_ON_OPEN = [
    ['ask', 'Ask whether to turn them on (normal)'],
    ['on', 'Turn them on'],
    ['off', 'Leave them off'],
  ];
  const EXT_ABOUT = "An extension is a small script that adds buttons, switches and hotkeys for one game. It can read and change the memory of the program you attach to. It can't open your files, use the internet or start programs. A bad script can still crash a game or ruin a save, so only turn on extensions from people you trust.";

  const EXT_LOOK = 'This table comes with extensions. Look at the Extensions tab to turn them on.';

  async function extensionsAfterOpen(t) {
    const ext = t.extensions_on_open;
    if (!ext || !ext.extensions.length) return; // the table has no extensions
    if (ext.ask) {
      const tok = S.stateToken;
      const answer = await askAboutExtensions(t, ext);
      if (S.stateToken !== tok) return;
      try {
        // "Not now" is told to the back end too: it puts back the ones that were chosen before
        const done = await invoke('ext_answer', { on: answer ? answer.on : null, always: !!(answer && answer.always) });
        await loadExts();
        extensionsTurnedOn(done);
        if (answer && answer.always) toast('From now on, extensions are turned on when you open a table. Preferences (Ctrl+,) can change that.', 'info', 7000);
        if (!answer && !(done.turned_on || []).length) toast(EXT_LOOK, 'info', 7000);
      } catch (e) { fail(e); }
      return;
    }
    if (ext.turned_on.length || ext.failed.length) extensionsTurnedOn(ext);
    else if (ext.choice === 'off') toast(EXT_LOOK, 'info', 7000);
    // (otherwise every one of them was turned off for this table before, and stays off)
  }

  /** Say which of a table's extensions were turned on, and which couldn't be. */
  function extensionsTurnedOn(done) {
    // turning these on was agreed to (here, before, or in Settings): the Extensions tab needn't ask again
    for (const x of S.exts) if (x.enabled) S.consented.add(x.path);
    const on = done.turned_on || [];
    if (on.length === 1) toast(`Turned on "${on[0]}".`, 'ok', 5000);
    else if (on.length) toast(`Turned on ${on.length} extensions: ${on.join(', ')}.`, 'ok', 5000);
    for (const f of done.failed || []) toast(`Couldn't turn on "${f.name}": ${f.error}`, 'error', 9000);
  }

  /** How a table is called in a sentence: its name, and its version when it has one. */
  const tableCalled = t => `"${t.name}"` + (t.version ? ` (version ${t.version})` : '');

  /**
   * The one question for a table that comes with extensions nothing was chosen for yet. It lists
   * those, each with a tick box (ticked to begin with; one the table needs can't be unticked),
   * and says that the others stay as they were. Gives `{ on, always }` for "Turn on" (`on`: the
   * places of the ticked ones; `always`: the tick box was ticked, so the setting changes) and
   * null for "Not now".
   */
  function askAboutExtensions(t, ext) {
    return new Promise(resolve => {
      const all = ext.extensions;
      const asked = all.filter(x => x.was === 'new' || x.was === 'changed');
      const kept = all.filter(x => x.was === 'on' || x.was === 'off');
      const one = asked.length === 1;
      const always = h('input', { type: 'checkbox', id: 'ext-always' });
      const rows = asked.map(x => {
        const box = h('input', { type: 'checkbox', class: 'ext-ask-box', checked: true, disabled: x.needed, 'data-index': x.index });
        const notes = [x.about, x.needed ? 'The table needs this one.' : null, x.was === 'changed' ? 'Its script has changed since you turned it on.' : null].filter(Boolean).join(' ');
        // An extension that has a readme offers it here, to read before turning the extension on.
        // (The button is inside the row's label. A click on a button in a label is the button's
        // own and doesn't reach the label's tick box, so reading a readme ticks nothing.)
        const readme = x.readme ? h('button', { class: 'btn small ext-ask-readme', type: 'button', text: 'Readme', title: 'How this extension is used: its readme' }) : null;
        if (readme) readme.addEventListener('click', () => openReadme(x.index));
        // (pointing at a row says where its script is)
        return h('label', { class: 'check top ext-ask-row' + (x.needed ? ' needed' : ''), title: x.path }, box, h('span', { class: 'ext-ask-text' },
          h('b', { text: x.name, title: x.path }),
          h('span', { class: 'ext-ask-more' },
            // a table that says nothing about its extensions shows where each one is, as before
            notes ? h('span', { class: 'about', text: notes, title: x.path }) : h('span', { class: 'path', text: x.path, title: x.path }),
            readme)));
      });
      const intro = !kept.length
        ? (all.length === 1 ? `${tableCalled(t)} comes with an extension:` : `${tableCalled(t)} comes with ${all.length} extensions:`)
        : `${tableCalled(t)} comes with ${all.length} extensions. ${one ? 'One of them is new, or has changed' : `${asked.length} of them are new, or have changed`}:`;
      const keptLine = kept.length
        ? h('p', { class: 'muted small ext-ask-kept', text: `The other${kept.length === 1 ? ' one stays' : 's stay'} as you left ${kept.length === 1 ? 'it' : 'them'}: ` + kept.map(x => `${x.name} is ${x.was}`).join(', ') + '.' })
        : null;
      let answer = null;
      openModal({
        title: one ? "Turn on this table's extension?" : "Turn on this table's extensions?",
        body: [
          h('p', { text: intro }),
          h('div', { class: 'ext-ask-list' }, rows),
          keptLine,
          h('div', { class: 'warnbox', text: EXT_ABOUT }),
          h('label', { class: 'check top' }, always, h('span', {},
            'Always turn extensions on when I open a table',
            h('span', { class: 'muted small block', text: 'CaelBit then stops asking. You can change this in File → Preferences (Ctrl+,).' }))),
        ],
        buttons: [
          // (a table that has a readme offers it here too; reading it leaves the question open)
          ext.table_readme ? { label: 'Table readme', left: true, onClick: () => { openReadme(null); return true; } } : null,
          { label: 'Not now' },
          { label: 'Turn on', kind: 'primary', onClick: () => { answer = { on: rows.map(r => $('.ext-ask-box', r)).filter(b => b.checked).map(b => Number(b.dataset.index)), always: always.checked }; } },
        ],
        onClose: () => resolve(answer),
      });
    });
  }

  async function tableOpen() {
    const tok = S.stateToken;
    if (!(await guardDirty()) || S.stateToken !== tok) return;
    try {
      const t = await invoke('table_open');
      if (!t) return;
      await afterTableOpened(t);
      await offerAttach();
    } catch (e) { showErrorDialog("Couldn't open table", "The selected table file couldn't be opened.", errText(e)); }
  }

  /**
   * Save as…: which kind of file first, in a small menu under the button. (The kind has to be
   * known before the dialog opens, because the name CaelBit suggests depends on it, and the
   * dialog can't change the name it suggests when another kind is chosen in it.)
   */
  function saveAsMenu() {
    const anchor = $('#btn-menu-file');
    const r = anchor ? anchor.getBoundingClientRect() : { left: 12, bottom: 38 };
    openMenu(r.left, r.bottom + 2, [
      { label: 'Table file (.toml)…', title: 'The table as a text file. Its extensions are files next to it.', action: () => tableSave(true, 'table') },
      { label: 'One file, with its extensions (.zip)…', title: 'The table, its extensions and its readmes in one zip file, to hand to someone else.', action: () => tableSave(true, 'one_file') },
    ], 'Save As');
  }

  /** Save the table. `kind` ('table' or 'one_file'): for Save as, the kind of file chosen in its menu. */
  async function tableSave(saveAs, kind = null) {
    if (saveAs && !kind) { saveAsMenu(); return null; }
    try {
      const path = await invoke('table_save', { save_as: saveAs, kind });
      if (path) {
        const safePath = neutralizeBidi(path);
        toast('Saved to ' + safePath, 'ok');
        announce('Table saved.');
        pollStatus();
        loadTable();
        loadExts();
      }
      return path;
    } catch (e) {
      showErrorDialog("Couldn't save table", "Your table wasn't saved to disk.", errText(e));
      return null;
    }
  }

  async function afterCtImported(out) {
    if (!out) return;
    bumpStateToken();
    await loadTable(false, true); // the groups it brought in start folded, like an opened table's
    pollStatus();
    const r = out.report;
    const items = [h('li', { text: `Imported ${r.imported} entr${r.imported === 1 ? 'y' : 'ies'}` + (r.groups ? ` in ${r.groups} group${r.groups === 1 ? '' : 's'}` : '') + '.' })];
    if (r.skipped_scripts) items.push(h('li', { text: `Skipped ${r.skipped_scripts} script${r.skipped_scripts === 1 ? '' : 's'} (Cheat Engine "Auto Assembler" code isn't supported).` }));
    if (r.skipped_other) items.push(h('li', { text: `Skipped ${r.skipped_other} other entr${r.skipped_other === 1 ? 'y' : 'ies'} that couldn't be converted.` }));
    if (r.has_lua) items.push(h('li', { text: "This table has Lua code. CaelBit doesn't run Lua; extensions use Rhai instead." }));
    for (const n of r.notes || []) items.push(h('li', { class: 'muted', text: n }));
    openModal({
      title: 'Cheat Engine table imported',
      level: 'info',
      body: [h('p', { class: 'muted small', text: neutralizeBidi(out.file) }), h('ul', { class: 'report' }, items),
        h('p', { class: 'help', text: 'Entries that point into the game usually need the game running and attached to show values. Save the table to keep it in CaelBit\'s format.' })],
      buttons: [{ label: 'Close', kind: 'primary' }],
    });
  }

  async function ctImport() {
    try {
      const out = await invoke('ct_import');
      if (!out) return;
      await afterCtImported(out);
    } catch (e) {
      showErrorDialog("Couldn't import Cheat Engine table", "The selected .CT file couldn't be imported.", errText(e));
    }
  }

  function openTableInfo() {
    const t = S.table || {};
    const name = h('input', { type: 'text', value: t.name || '' });
    const proc = h('input', { type: 'text', value: t.process || '', placeholder: 'e.g. Game.exe', spellcheck: 'false' });
    const notes = h('textarea', { rows: 4, value: t.notes || '', placeholder: 'optional' });
    const version = h('input', { type: 'text', id: 'table-info-version', value: t.version ? String(t.version) : '', placeholder: 'none', spellcheck: 'false', inputmode: 'numeric' });
    openModal({
      title: 'Table details',
      body: [
        h('label', { class: 'field' }, h('span', { text: 'Name' }), name),
        h('label', { class: 'field' }, h('span', { text: 'Program file this table is for (optional)' }), proc),
        h('label', { class: 'field table-info-version' }, h('span', { text: 'Version (optional)' }), version),
        h('p', { class: 'help', text: 'A whole number from 1 up. Raise it when you hand out a changed table, so people can tell which copy is the newer one. CaelBit shows it after the name and never changes it.' }),
        h('label', { class: 'field' }, h('span', { text: 'Notes' }), notes),
        t.path ? h('p', { class: 'help', text: 'File: ' + neutralizeBidi(t.path) }) : h('p', { class: 'help', text: 'Not saved yet.' }),
      ],
      buttons: [
        { label: 'Cancel' },
        {
          label: 'Save', kind: 'primary', onClick: async () => {
            const v = version.value.trim();
            if (v && !(/^[0-9]+$/.test(v) && Number(v) >= 1 && Number(v) <= 4294967295)) {
              toast(`"${v}" can't be a table's version. A version is a whole number from 1 up; leave the box empty for none.`, 'error', 7000);
              version.focus();
              return true; // the dialog stays open
            }
            await invoke('table_set_info', { name: name.value.trim() || 'Untitled table', process: proc.value.trim() || null, notes: notes.value.trim() || null, version: v ? Number(v) : null });
            await loadTable();
            pollStatus();
          },
        },
      ],
    });
  }

  // ------------------------------------------------------------------ pointer scan
  async function savePointers() {
    try {
      const path = await invoke('pointer_save');
      if (!path) return null;
      toast(`Saved the pointer chains to ${neutralizeBidi(path)}`, 'ok', 6000);
      pollStatus();
      return path;
    } catch (e) {
      showErrorDialog("Couldn't save pointer results", "The pointer scan results weren't saved.", errText(e));
      return null;
    }
  }

  /** Before something replaces the pointer chains: ask if they aren't saved. */
  async function guardPointers(what) {
    if (!S.ptrDirty || !S.ptr.total) return true;
    return confirmBox('Replace the pointer chains?', `The ${plural(S.ptr.total, 'pointer chain', 'pointer chains')} you have now aren't saved to a file. ${what} replaces them.`, 'Replace them', true);
  }

  function afterPointersOpened(out) {
    if (!out) return;
    bumpStateToken();
    S.ptr.page = 0;
    S.ptr.total = out.total;
    renderPointers(out);
    if (out.target != null) $('#ptr-target').value = hexA(out.target);
    if (out.value_type) $('#ptr-vtype').value = out.value_type;
    switchTab('pointer');
    pollStatus();
    toast(`Opened ${plural(out.total, 'pointer chain', 'pointer chains')}.` + (S.attached ? '' : ' Choose the game to see where they point now.'), 'ok', 6000);
  }

  async function openPointers() {
    const tok = S.stateToken;
    if (!(await guardPointers('Opening saved results')) || S.stateToken !== tok) return;
    try {
      const out = await invoke('pointer_open');
      if (!out) return;
      afterPointersOpened(out);
    } catch (e) {
      showErrorDialog("Couldn't open pointer results", "The selected pointer results file couldn't be opened.", errText(e));
    }
  }

  async function startPointerScan() {
    if (!S.attached) { toast('Choose a program first.'); return; }
    if (!(await guardPointers('A new pointer scan'))) return;
    const target = parseHex($('#ptr-target').value);
    if (target == null) { toast('Type the address to find, in hex (copy it from the scan results).'); $('#ptr-target').focus(); return; }
    const maxOff = parseHex($('#ptr-offset').value);
    if (maxOff == null || maxOff <= 0) { toast('Max offset must be a hex number like 1000.'); return; }
    const depth = Math.max(1, Math.min(7, parseInt($('#ptr-depth').value, 10) || 4));
    const options = {
      max_depth: depth,
      max_offset: maxOff,
      max_results: Math.max(100, parseInt($('#ptr-max').value, 10) || 20000),
      modules: $('#ptr-mods').value.split(',').map(s => s.trim()).filter(Boolean),
    };
    try {
      await invoke('pointer_scan_start', { target, options, value_type: $('#ptr-vtype').value });
      pollStatus();
    } catch (e) { fail(e); }
  }

  let ptrBusy = false;
  async function loadPointers() {
    if (ptrBusy) return;
    ptrBusy = true;
    try {
      const out = await invoke('pointer_results', { start: S.ptr.page * PAGE, count: PAGE });
      S.ptr.total = out.total;
      if (out.total && S.ptr.page * PAGE >= out.total) { S.ptr.page = 0; ptrBusy = false; return loadPointers(); }
      renderPointers(out);
    } catch { /* ignore */ } finally { ptrBusy = false; }
  }

  async function addPointerToTable(index, target) {
    try {
      await invoke('pointer_add', { index, name: 'Pointer to ' + (target != null ? hexA(target) : 'value') });
      await loadTable();
      toast('Added. Rename it in the table (click Edit).', 'ok');
    } catch (e) { fail(e); }
  }

  function renderPointers(out) {
    S.ptrRows = out.rows;
    S.ptrTarget = out.target;
    S.ptrVt = out.value_type;
    const tb = $('#ptr-table tbody');
    const same = tb.children.length === out.rows.length && out.rows.every((r, i) => tb.children[i].dataset.index === String(r.index));
    if (same) {
      out.rows.forEach((r, i) => {
        const tds = tb.children[i].children;
        const pt = r.points_to != null ? hexA(r.points_to) : '—';
        if (tds[2].textContent !== pt) tds[2].textContent = pt;
        const v = r.value ?? '';
        if (tds[3].textContent !== v) tds[3].textContent = v;
        tds[2].classList.toggle('changed', out.target != null && r.points_to != null && r.points_to !== out.target);
      });
    } else {
      tb.replaceChildren(...out.rows.map(r => {
        const add = h('button', { class: 'btn small', text: 'Add to table' });
        add.addEventListener('click', () => addPointerToTable(r.index, out.target));
        return h('tr', { 'data-index': r.index },
          h('td', { class: 'mono', text: r.base }),
          h('td', { class: 'mono', text: r.offsets.map(stripHex).join(' → ') }),
          h('td', { class: 'mono' + (out.target != null && r.points_to != null && r.points_to !== out.target ? ' changed' : ''), text: r.points_to != null ? hexA(r.points_to) : '—' }),
          h('td', { class: 'mono', text: r.value ?? '' }),
          h('td', {}, add));
      }));
    }
    const total = out.total;
    $('#ptr-count').textContent = total ? `${fmtInt(total)} pointer chain${total === 1 ? '' : 's'}` + (out.target != null ? ` to ${hexA(out.target)}` : '') : 'No pointer chains';
    const pages = Math.max(1, Math.ceil(total / PAGE));
    $('#ptr-range').textContent = total > PAGE ? `${fmtInt(S.ptr.page * PAGE + 1)}–${fmtInt(Math.min(total, (S.ptr.page + 1) * PAGE))}` : '';
    $('#ptr-prev').disabled = S.ptr.page === 0;
    $('#ptr-next').disabled = S.ptr.page >= pages - 1;
    $('#btn-ptr-clear').disabled = total === 0;
    $('#btn-ptr-save').disabled = total === 0;
    $('#tab-ptr-n').textContent = total ? fmtInt(total) : '';
  }

  async function filterPointers(mode) {
    if (!S.attached) { toast('Choose a program first (the restarted game).'); return; }
    const text = (mode === 'address' ? $('#ptr-f-addr') : $('#ptr-f-val')).value.trim();
    if (!text) { toast(mode === 'address' ? 'Type the new address.' : 'Type the value.'); return; }
    try {
      const before = S.ptr.total;
      const n = await invoke('pointer_filter', { mode, text });
      S.ptr.page = 0;
      await loadPointers();
      toast(`Kept ${fmtInt(n)} of ${fmtInt(before)} chains.`, n ? 'ok' : 'info');
    } catch (e) { fail(e); }
  }

  // ------------------------------------------------------------------ memory viewer
  // Each refresh reads the bytes on screen once; the cells are updated in place, so values
  // that change can flash. Addresses are plain JS numbers (user-space addresses are far
  // below 2^53). Text from memory always goes in as text.
  const MEM_MODES = [
    ['bytes', 'Bytes (hex)'],
    ['u32', '4-byte whole numbers'],
    ['i32', '4-byte whole numbers, can be negative'],
    ['f32', 'Decimal numbers (float)'],
    ['u64', '8-byte whole numbers'],
    ['i64', '8-byte whole numbers, can be negative'],
    ['f64', 'Decimal numbers, precise (double)'],
    ['u16', '2-byte whole numbers'],
    ['i16', '2-byte whole numbers, can be negative'],
  ];
  const VSIZE = { u8: 1, i8: 1, u16: 2, i16: 2, u32: 4, i32: 4, f32: 4, u64: 8, i64: 8, f64: 8 };
  const NUM_TYPES = ['u8', 'i8', 'u16', 'i16', 'u32', 'i32', 'u64', 'i64', 'f32', 'f64'];
  const MEM_MAX = 0x7FFFFFFFFFFF; // highest user-space address on 64-bit Windows
  const MEM_EXTRA = 64; // read a little past the screen, for the panel on the right
  const memStep = mode => (mode === 'bytes' ? 16 : VSIZE[mode]);
  const memModeFor = vt => (MEM_MODES.some(([k]) => k === vt) ? vt : 'bytes');
  const memType = () => (S.mem.mode === 'bytes' ? 'u8' : S.mem.mode);
  const hex2 = b => (b < 16 ? '0' : '') + b.toString(16).toUpperCase();
  const memChar = b => (b >= 0x20 && b < 0x7f ? String.fromCharCode(b) : '.');
  const signedHex = d => (d === 0 ? '0' : (d > 0 ? '+' : '−') + Math.abs(d).toString(16).toUpperCase());

  function fmtFloat(v, single) {
    if (Number.isNaN(v)) return 'NaN';
    if (!Number.isFinite(v)) return v > 0 ? 'inf' : '-inf';
    if (!single) return String(v);
    // the shortest text that reads back as the same 4-byte float (like the table shows it)
    for (let p = 1; p <= 9; p++) {
      const t = Number(v.toPrecision(p));
      if (Math.fround(t) === v) return String(t);
    }
    return String(v);
  }

  function decodeNum(vt, b) {
    const dv = new DataView(b.buffer, b.byteOffset, b.byteLength);
    switch (vt) {
      case 'u8': return String(dv.getUint8(0));
      case 'i8': return String(dv.getInt8(0));
      case 'u16': return String(dv.getUint16(0, true));
      case 'i16': return String(dv.getInt16(0, true));
      case 'u32': return String(dv.getUint32(0, true));
      case 'i32': return String(dv.getInt32(0, true));
      case 'u64': return dv.getBigUint64(0, true).toString();
      case 'i64': return dv.getBigInt64(0, true).toString();
      case 'f32': return fmtFloat(dv.getFloat32(0, true), true);
      case 'f64': return fmtFloat(dv.getFloat64(0, true), false);
      default: return '';
    }
  }

  /** The bytes [a, a+n) from a read, or null if they weren't read or can't be read. */
  function memBytes(a, n, data = S.mem.data) {
    if (!data) return null;
    const off = a - data.addr;
    if (off < 0 || off + n > data.bytes.length) return null;
    if (!data.ok.some(([s, e]) => s <= off && off + n <= e)) return null;
    return data.bytes.subarray(off, off + n);
  }
  /** As many readable bytes from `a` as there are, up to `max`. */
  function memBytesUpTo(a, max) {
    const d = S.mem.data;
    if (!d) return null;
    const off = a - d.addr;
    const r = d.ok.find(([s, e]) => s <= off && off < e);
    return r ? d.bytes.subarray(off, Math.min(r[1], off + max)) : null;
  }
  const memCovered = (a, n) => { const d = S.mem.data; return !!d && a >= d.addr && a + n <= d.addr + d.bytes.length; };
  function memChanged(a, n) {
    const now = memBytes(a, n), was = memBytes(a, n, S.mem.prev);
    if (!now || !was) return false;
    for (let i = 0; i < n; i++) if (now[i] !== was[i]) return true;
    return false;
  }
  /** Text at `a` up to the first zero; `bytes` is how many bytes it takes. */
  function memText(a, wide) {
    const b = memBytesUpTo(a, MEM_EXTRA);
    if (!b) return null;
    let end = 0;
    if (wide) { while (end + 1 < b.length && (b[end] || b[end + 1])) end += 2; } else { while (end < b.length && b[end]) end++; }
    let text = '';
    try { text = new TextDecoder(wide ? 'utf-16le' : 'utf-8').decode(b.subarray(0, end)); } catch { text = ''; }
    let safe = '';
    let last = 0;
    for (let i = 0; i < text.length; i++) {
      const c = text.charCodeAt(i);
      if (c < 0x20 || c === 0x7f) {
        safe += text.slice(last, i) + '·';
        last = i + 1;
      }
    }
    return { text: last ? safe + text.slice(last) : text, bytes: end };
  }
  /** The 8 bytes at `a` as an address, if they look like one. */
  function memPointerAt(a) {
    const b = memBytes(a, 8);
    if (!b) return null;
    const v = new DataView(b.buffer, b.byteOffset, 8).getBigUint64(0, true);
    return v >= 0x10000n && v <= BigInt(MEM_MAX) ? Number(v) : null;
  }
  async function memPlace(a) {
    const m = S.mem;
    if (m.places.has(a)) return m.places.get(a);
    try {
      const p = await invoke('describe_address', { addr: a });
      if (m.places.size > 300) m.places.clear();
      m.places.set(a, p);
      return p;
    } catch { return null; }
  }

  function memFitRows() {
    const m = S.mem;
    const wrap = $('#mem-wrap');
    if (!wrap.clientHeight) return false;
    const tr = $('#mem-table tbody tr');
    const rowH = (tr && tr.getBoundingClientRect().height) || 23;
    const headH = $('#mem-table thead').getBoundingClientRect().height || 27;
    const rows = Math.max(4, Math.min(160, Math.floor((wrap.clientHeight - headH - 2) / rowH)));
    if (rows === m.rows) return false;
    m.rows = rows;
    return true;
  }

  /** Put the opened address about a quarter of the way down. */
  function memRecenter() {
    const m = S.mem;
    const step = memStep(m.mode);
    const lead = Math.max(1, Math.floor(m.rows / 4));
    if (m.mode === 'bytes') m.base = Math.max(0, Math.floor(m.anchor / 16) * 16 - lead * 16);
    else m.base = m.anchor - Math.min(lead, Math.floor(m.anchor / step)) * step; // keeps the rows lined up with it
  }

  function memSetBase(b) {
    const m = S.mem;
    const step = memStep(m.mode);
    while (b < 0) b += step;
    m.base = Math.min(b, MEM_MAX);
  }

  /** Called when the tab is shown, after opening an address and after a resize. */
  function memShow() {
    if (S.tab !== 'mem') return;
    memFitRows();
    if (S.mem.needCenter && S.mem.anchor != null) { memRecenter(); S.mem.needCenter = false; }
    memRender();
    if (memFitRows()) memRender(); // now with the real row height
    memRefresh();
  }

  function openMemory(addr, vt) {
    if (addr == null) return;
    if (!S.attached) { toast('Choose a program first (button at the top left).'); return; }
    const m = S.mem;
    if (m.anchor != null && m.anchor !== addr) {
      m.history.push(m.anchor);
      if (m.history.length > 50) m.history.shift();
    }
    m.mode = memModeFor(vt);
    m.anchorLen = VSIZE[vt] || 1;
    m.anchor = addr;
    m.sel = addr;
    m.needCenter = true;
    $('#mem-mode').value = m.mode;
    $('#mem-addr').value = hexA(addr);
    if (S.tab === 'mem') memShow(); else switchTab('mem');
    $('#mem-wrap').focus();
  }

  async function memGo() {
    const text = $('#mem-addr').value.trim();
    if (!text) { toast('Type an address, e.g. 1F2A3B4C or Game.exe+1A2B.'); $('#mem-addr').focus(); return; }
    if (!S.attached) { toast('Choose a program first (button at the top left).'); return; }
    try {
      const addr = await invoke('resolve_address', { expr: text });
      openMemory(addr, memType());
    } catch (e) { fail(e); }
  }

  function memBack() {
    const m = S.mem;
    if (!m.history.length) return;
    m.anchor = m.history.pop();
    m.sel = m.anchor;
    m.needCenter = true;
    $('#mem-addr').value = hexA(m.anchor);
    memShow();
  }

  function memScroll(rows, moveSel) {
    const m = S.mem;
    if (m.anchor == null) return;
    const step = memStep(m.mode);
    memSetBase(m.base + rows * step);
    if (moveSel && m.sel != null) m.sel = Math.max(0, m.sel + rows * step);
    memRender();
    memRefresh();
  }

  function memSetMode(mode) {
    const m = S.mem;
    m.mode = memModeFor(mode);
    if (m.anchor == null) return;
    // start the rows at the selected byte, so switching type shows the value there
    if (m.sel != null && m.sel !== m.anchor) {
      m.history.push(m.anchor);
      m.anchor = m.sel;
      $('#mem-addr').value = hexA(m.anchor);
    }
    if (m.mode !== 'bytes') m.anchorLen = VSIZE[m.mode]; // bytes: keep underlining the opened value
    m.sel = m.anchor;
    m.needCenter = true;
    memShow();
  }

  async function memRefresh() {
    const m = S.mem;
    if (S.tab !== 'mem' || m.anchor == null || !S.attached) return;
    if (m.busy) { m.again = true; return; }
    m.busy = true;
    try {
      const out = await invoke('read_memory', { addr: m.base, len: m.rows * memStep(m.mode) + MEM_EXTRA });
      m.prev = m.data;
      m.data = { addr: out.addr, bytes: Uint8Array.from(out.bytes), ok: out.ok, module: out.module };
      m.lastErr = '';
    } catch (e) {
      const t = errText(e);
      if (t !== m.lastErr) { m.lastErr = t; $('#status-text').textContent = t; $('#status-text').className = 'warn'; }
    } finally {
      m.busy = false;
    }
    memRender();
    if (m.again) { m.again = false; memRefresh(); }
  }

  function memRender() {
    const m = S.mem;
    const on = m.anchor != null && !!S.attached;
    show($('#mem-table'), on);
    show($('#mem-empty'), !on);
    $('#mem-back').disabled = !m.history.length;
    if (!on) { m.layout = ''; memInspect(); return; }
    const key = `${m.base}|${m.mode}|${m.rows}|${m.anchor}|${m.anchorLen}`;
    if (key !== m.layout) { memBuild(); m.layout = key; }
    memUpdate();
    memInspect();
  }

  function memBuild() {
    const m = S.mem;
    const step = memStep(m.mode);
    const thead = $('#mem-table thead');
    const tb = $('#mem-table tbody');
    m.cells = [];
    m.editing = null;
    const rows = [];
    if (m.mode === 'bytes') {
      thead.replaceChildren(h('tr', {},
        h('th', { class: 'addr', text: 'Address' }),
        Array.from({ length: 16 }, (_, i) => h('th', { class: 'b', text: hex2(i) })),
        h('th', { class: 'asc', text: 'As text' })));
      for (let r = 0; r < m.rows; r++) {
        const a0 = m.base + r * 16;
        const tds = [h('td', { class: 'addr', text: hexA(a0) })];
        const spans = [];
        for (let i = 0; i < 16; i++) {
          const a = a0 + i;
          const td = h('td', { class: 'b' + (a >= m.anchor && a < m.anchor + m.anchorLen ? ' anchor' : ''), 'data-a': a });
          const sp = h('span', { 'data-a': a });
          m.cells.push({ a, n: 1, el: td, kind: 'b', until: 0 }, { a, n: 1, el: sp, kind: 'c', until: 0 });
          tds.push(td);
          spans.push(sp);
        }
        tds.push(h('td', { class: 'asc' }, spans));
        rows.push(h('tr', { 'data-row': a0 }, tds));
      }
    } else {
      const label = MEM_MODES.find(([k]) => k === m.mode)[1];
      thead.replaceChildren(h('tr', {},
        h('th', { class: 'addr', text: 'Address' }),
        h('th', { class: 'off', text: 'Offset', title: 'Distance in bytes (hex) from the address you opened. Values that belong together are often a few bytes apart.' }),
        h('th', { class: 'v', text: label }),
        h('th', { class: 'hx', text: 'Bytes' })));
      for (let r = 0; r < m.rows; r++) {
        const a = m.base + r * step;
        const d = a - m.anchor;
        const vtd = h('td', { class: 'v' + (d === 0 ? ' anchor' : ''), 'data-a': a });
        const xtd = h('td', { class: 'hx' });
        m.cells.push({ a, n: step, el: vtd, kind: 'v', until: 0 }, { a, n: step, el: xtd, kind: 'x', until: 0 });
        rows.push(h('tr', { 'data-a': a }, h('td', { class: 'addr', text: hexA(a) }), h('td', { class: 'off', text: signedHex(d) }), vtd, xtd));
      }
    }
    tb.replaceChildren(...rows);
    memSelRender();
  }

  function memUpdate() {
    const m = S.mem;
    const fresh = m.data !== m.shown; // only a new read can show a change
    m.shown = m.data;
    const now = Date.now();
    for (const c of m.cells) {
      if (m.editing === c.el) continue;
      let text = '';
      let bad = false;
      let changed = false;
      if (memCovered(c.a, c.n)) {
        const b = memBytes(c.a, c.n);
        bad = !b;
        if (c.kind === 'b') text = b ? hex2(b[0]) : '??';
        else if (c.kind === 'c') text = b ? memChar(b[0]) : ' ';
        else if (c.kind === 'v') text = b ? decodeNum(m.mode, b) : '??';
        else text = b ? Array.from(b, hex2).join(' ') : Array(c.n).fill('??').join(' ');
        changed = fresh && (c.kind === 'b' || c.kind === 'v') && memChanged(c.a, c.n);
      }
      const el = c.el;
      if (el.textContent !== text) el.textContent = text;
      if (el.classList.contains('bad') !== bad) el.classList.toggle('bad', bad);
      if (changed) {
        if (el.classList.contains('chg')) { el.classList.remove('chg'); void el.offsetWidth; } // restart the flash
        el.classList.add('chg');
        c.until = now + 2500;
      } else if (c.until && now > c.until) {
        el.classList.remove('chg');
        c.until = 0;
      }
    }
  }

  function memSelRender() {
    const m = S.mem;
    const tb = $('#mem-table tbody');
    for (const el of $$('.sel', tb)) el.classList.remove('sel');
    if (m.sel == null) return;
    if (m.mode === 'bytes') for (const el of $$(`[data-a="${m.sel}"]`, tb)) el.classList.add('sel');
    else { const tr = $(`tr[data-a="${m.sel}"]`, tb); if (tr) tr.classList.add('sel'); }
  }

  /** Select an address, scrolling to it if it's off screen. */
  function memSelect(a) {
    const m = S.mem;
    if (a == null || a < 0 || m.anchor == null) return;
    const step = memStep(m.mode);
    m.sel = a;
    const rowStart = m.mode === 'bytes' ? Math.floor(a / 16) * 16 : a;
    if (a < m.base) memSetBase(rowStart);
    else if (a >= m.base + m.rows * step) memSetBase(rowStart - (m.rows - 1) * step);
    memRender();
    memSelRender();
    memRefresh();
  }

  function memCellAddr(target) {
    const el = target.closest('[data-a]');
    return el && $('#mem-table').contains(el) ? Number(el.dataset.a) : null;
  }

  function memInspect() {
    const box = $('#mem-inspect');
    const m = S.mem;
    const a = m.sel ?? m.anchor;
    if (a == null || !S.attached) {
      if (m.insp !== 'empty') {
        m.insp = 'empty';
        box.replaceChildren(h('h4', { text: 'This address as…' }), h('p', { class: 'muted small', text: 'Click a value to see it here as every type, as text, and as a pointer to somewhere else.' }));
      }
      return;
    }
    if (!m.insp || m.insp.a !== a) {
      const vs = {};
      const rows = [];
      const row = (k, vt) => {
        const v = h('span', { class: 'v' });
        let btn = h('span');
        if (vt) {
          const vtDesc = (VTYPES.find(([key]) => key === vt) || [vt, vt])[1];
          btn = h('button', { type: 'button', class: 'btn small', text: '+', 'aria-label': `Add ${vtDesc} to table`, title: `Add to the table as ${vtDesc}` });
          btn.addEventListener('click', () => memAddToTable(a, vt));
        }
        rows.push(h('div', { class: 'insp-row' }, h('span', { class: 'k', text: k }), v, btn));
        return v;
      };
      for (const vt of NUM_TYPES) vs[vt] = row(SHORT[vt], vt);
      vs.hex = row('Hex', null);
      vs.string = row('Text', 'string');
      vs.utf16 = row('Text (wide)', 'utf16');
      const pv = h('span', { class: 'v' });
      const follow = h('button', { class: 'btn small', text: 'Follow', title: 'Browse the memory this points to' });
      follow.addEventListener('click', () => { const p = memPointerAt(a); if (p != null) openMemory(p, memType()); });
      rows.push(h('div', { class: 'insp-row', title: "The 8 bytes here read as an address. If nothing can be read there, it's probably not a pointer." }, h('span', { class: 'k', text: 'Pointer' }), pv, follow));
      const place = h('div', { class: 'muted small insp-place' });
      box.replaceChildren(h('h4', { text: `At ${hexA(a)}` }), place, ...rows);
      m.insp = { a, vs, pv, follow, ptr: undefined };
      memPlace(a).then(p => { if (m.insp && m.insp.a === a && p) place.textContent = p.place.includes('+') ? p.place : ''; });
    }
    const I = m.insp;
    const set = (el, t) => { if (el.textContent !== t) el.textContent = t; };
    for (const vt of NUM_TYPES) { const b = memBytes(a, VSIZE[vt]); set(I.vs[vt], b ? decodeNum(vt, b) : '??'); }
    const b8 = memBytesUpTo(a, 8);
    set(I.vs.hex, b8 && b8.length ? Array.from(b8, hex2).join(' ') : '??');
    for (const k of ['string', 'utf16']) {
      const t = memText(a, k === 'utf16');
      set(I.vs[k], !t ? '??' : t.bytes ? `"${t.text}"` : '(empty)');
    }
    const p = memPointerAt(a);
    if (p !== I.ptr) {
      I.ptr = p;
      I.follow.disabled = p == null;
      set(I.pv, p == null ? '—' : hexA(p));
      if (p != null) {
        memPlace(p).then(pl => {
          if (!pl || m.insp !== I || I.ptr !== p) return;
          set(I.pv, hexA(p) + (pl.place.includes('+') ? ` (${pl.place})` : '') + (pl.readable ? '' : ' – not readable'));
          I.follow.disabled = !pl.readable;
        });
      }
    }
  }

  async function memAddToTable(a, vt) {
    try {
      let length = null;
      if (vt === 'string' || vt === 'utf16') {
        const t = memText(a, vt === 'utf16');
        length = t && t.bytes ? t.bytes : 16;
      }
      await invoke('entry_add_address', { addr: a, value_type: vt, name: `${SHORT[vt] || vt} at ${hexA(a)}`, length });
      await loadTable();
      toast('Added to the table.', 'ok', 5000, { label: 'Show table', onClick: () => switchTab('table') });
    } catch (e) { fail(e); }
  }

  async function memWrite(a, text) {
    const vt = S.mem.mode === 'bytes' ? 'bytes' : S.mem.mode;
    const res = await invoke('write_addresses', { addrs: [a], value_type: vt, text });
    afterWrite(res, `Changed the value at ${hexA(a)}.`);
    memRefresh();
    refreshTableValues();
  }

  function memEditAt(a) {
    const m = S.mem;
    if (!S.attached) { toast('Choose a program first.'); return; }
    const td = $(m.mode === 'bytes' ? `#mem-table td.b[data-a="${a}"]` : `#mem-table td.v[data-a="${a}"]`);
    if (!td || m.editing) return;
    if (!memBytes(a, m.mode === 'bytes' ? 1 : memStep(m.mode))) { toast("This address can't be read, so it can't be changed."); return; }
    const old = td.textContent;
    const inp = h('input', { type: 'text', value: old, spellcheck: 'false', title: m.mode === 'bytes' ? 'Hex bytes, e.g. FF or 64 00 00 00 (written from here on)' : '' });
    m.editing = td;
    td.classList.remove('chg');
    td.replaceChildren(inp);
    inp.focus();
    inp.select();
    let done = false;
    let pending = false;
    const finish = () => {
      if (done) return;
      done = true;
      m.editing = null;
      td.textContent = old;
      memUpdate();
      $('#mem-wrap').focus();
    };
    inp.addEventListener('keydown', async e => {
      e.stopPropagation();
      if (e.key === 'Escape') { e.preventDefault(); finish(); }
      else if (e.key === 'Enter') {
        e.preventDefault();
        const text = inp.value.trim();
        if (!text || text === old) { finish(); return; }
        if (pending) return;
        pending = true;
        try { await memWrite(a, text); finish(); } catch (err) { fail(err); inp.focus(); } finally { pending = false; }
      }
    });
    inp.addEventListener('blur', () => setTimeout(() => { if (!pending) finish(); }, 0));
  }

  async function memChangeValue(a) {
    const m = S.mem;
    const n = m.mode === 'bytes' ? 1 : memStep(m.mode);
    const b = memBytes(a, n);
    if (!b) { toast("This address can't be read, so it can't be changed."); return; }
    const cur = m.mode === 'bytes' ? hex2(b[0]) : decodeNum(m.mode, b);
    const text = await promptBox({
      title: `Change the value at ${hexA(a)}`,
      label: m.mode === 'bytes' ? 'New bytes in hex, e.g. FF or 64 00 00 00 (written from this address on):' : `New value (${(MEM_MODES.find(([k]) => k === m.mode) || [])[1]}):`,
      value: cur,
      okLabel: 'Change',
    });
    if (text == null || text === cur) return;
    try { await memWrite(a, text); } catch (e) { fail(e); }
  }

  function memMenuItems(a) {
    const m = S.mem;
    const att = !!S.attached;
    const vt = memType();
    const n = VSIZE[vt];
    const b = memBytes(a, n);
    const value = b ? decodeNum(vt, b) : null;
    const ptr = memPointerAt(a);
    const known = m.places.get(a);
    const addTypes = NUM_TYPES.map(t => ({ label: (VTYPES.find(([k]) => k === t) || [t, t])[1], checked: t === vt && m.mode !== 'bytes', action: () => memAddToTable(a, t) }));
    return [
      m.mode !== 'bytes' ? { label: 'Add to table', action: () => memAddToTable(a, vt) } : null,
      { label: m.mode === 'bytes' ? 'Add to table as' : 'Add to table as another type', items: [...addTypes, '-', { label: 'Text', action: () => memAddToTable(a, 'string') }, { label: 'Text (UTF-16, "wide")', action: () => memAddToTable(a, 'utf16') }] },
      { label: 'Change value…', shortcut: 'Enter', disabled: !att || !b, hint: !att ? 'Choose a program first' : "This address can't be read", action: () => memChangeValue(a) },
      '-',
      { label: 'Follow pointer', disabled: ptr == null, hint: "The 8 bytes here don't look like an address", title: ptr != null ? `Go to ${hexA(ptr)}` : '', action: () => openMemory(ptr, vt) },
      { label: 'Start from here', disabled: a === m.anchor, hint: 'This is already the start (offset 0)', title: 'Make this address offset 0', action: () => openMemory(a, vt) },
      { label: 'Back', shortcut: 'Backspace', disabled: !m.history.length, hint: 'Nothing to go back to', action: memBack },
      { label: 'Pointer scan for this address…', disabled: !att, hint: 'Choose a program first', action: () => startPointerFor(a, vt) },
      '-',
      { label: 'Copy', items: [
        { label: 'Address', action: () => copyText(hexA(a), 'the address') },
        { label: 'Address as game file + offset', disabled: !known || !known.place.includes('+'), hint: 'This address is not inside one of the game files', title: known ? known.place : '', action: () => copyText(known.place, 'the address') },
        { label: 'Value', disabled: value == null, hint: "This address can't be read", action: () => copyText(value, 'the value') },
        { label: 'Bytes (hex)', disabled: !memBytes(a, 8), hint: "This address can't be read", action: () => copyText(Array.from(memBytes(a, 8), hex2).join(' '), 'the bytes') },
      ] },
      { label: 'Go to address…', shortcut: 'Ctrl+G', action: () => { $('#mem-addr').focus(); $('#mem-addr').select(); } },
    ];
  }

  async function memMenuAt(x, y, a) {
    await memPlace(a); // for "Address as game file + offset"
    openMenu(x, y, memMenuItems(a), hexA(a));
  }

  function memMenuAtSel() {
    const m = S.mem;
    const a = m.sel ?? m.anchor;
    if (a == null) return;
    const el = $(`#mem-table [data-a="${a}"]`);
    const r = el ? el.getBoundingClientRect() : { left: innerWidth / 2, bottom: innerHeight / 2 };
    memMenuAt(r.left + 10, r.bottom - 2, a);
  }

  function onMemKey(e) {
    const m = S.mem;
    if (m.anchor == null || S.modalOpen || m.editing || e.target.closest('input')) return;
    const step = memStep(m.mode);
    const sel = m.sel ?? m.anchor;
    let handled = true;
    switch (e.key) {
      case 'ArrowDown': memSelect(sel + step); break;
      case 'ArrowUp': memSelect(sel - step); break;
      case 'ArrowRight': if (m.mode === 'bytes') memSelect(sel + 1); else handled = false; break;
      case 'ArrowLeft':
        if (e.altKey) memBack();
        else if (m.mode === 'bytes') memSelect(sel - 1);
        else handled = false;
        break;
      case 'PageDown': memScroll(m.rows - 1, true); break;
      case 'PageUp': memScroll(-(m.rows - 1), true); break;
      case 'Home': m.sel = m.anchor; m.needCenter = true; memShow(); break;
      case 'Enter': case 'F2': memEditAt(sel); break;
      case 'Backspace': memBack(); break;
      default: handled = false;
    }
    if (handled) { e.preventDefault(); e.stopPropagation(); }
  }

  function wireMemory() {
    const sel = $('#mem-mode');
    sel.replaceChildren(...MEM_MODES.map(([k, l]) => h('option', { value: k, text: l })));
    sel.value = S.mem.mode;
    sel.addEventListener('change', () => { memSetMode(sel.value); $('#mem-wrap').focus(); });
    $('#mem-go').addEventListener('click', memGo);
    $('#mem-addr').addEventListener('keydown', e => {
      if (e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); memGo(); }
    });
    $('#mem-back').addEventListener('click', memBack);
    $('#mem-up').addEventListener('click', () => memScroll(-(S.mem.rows - 1), false));
    $('#mem-down').addEventListener('click', () => memScroll(S.mem.rows - 1, false));
    const wrap = $('#mem-wrap');
    wrap.addEventListener('keydown', onMemKey);
    wrap.addEventListener('wheel', e => {
      if (S.mem.anchor == null || Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return; // sideways: let it scroll
      e.preventDefault();
      memScroll(Math.sign(e.deltaY) * 3, false);
    }, { passive: false });
    const tb = $('#mem-table tbody');
    tb.addEventListener('click', e => {
      if (e.target.closest('input')) return;
      const a = memCellAddr(e.target);
      if (a != null) { S.mem.sel = a; memSelRender(); memInspect(); }
    });
    tb.addEventListener('dblclick', e => {
      if (e.target.closest('input')) return;
      const a = memCellAddr(e.target);
      if (a != null) memEditAt(a);
    });
    tb.addEventListener('contextmenu', e => {
      if (e.target.closest('input')) return;
      const a = memCellAddr(e.target);
      if (a == null) return;
      e.preventDefault();
      S.mem.sel = a;
      memSelRender();
      memInspect();
      memMenuAt(e.clientX, e.clientY, a);
    });
    window.addEventListener('resize', debounce(() => { if (S.tab === 'mem' && memFitRows()) { memRender(); memRefresh(); } }, 120));
  }

  // ------------------------------------------------------------------ settings
  // The "Let Claude use CaelBit" part of Settings. Unlike the rest of the dialog it works at once
  // (it starts or stops a connection), so it has buttons instead of tick boxes.
  function claudeSection(first) {
    const box = h('div', { class: 'claude-box', id: 'claude-box' });
    let moreOpen = false;
    const run = async (cmd, args) => {
      try { render(await invoke(cmd, args)); } catch (e) { fail(e); }
    };
    function render(c) {
      const problem = c.enabled && !c.running;
      const pill = h('span', { id: 'claude-pill', class: 'pill' + (problem ? ' bad' : c.running ? ' on' : ''), text: problem ? 'Problem' : c.running ? 'On' : 'Off' });
      const toggle = h('button', { id: 'claude-toggle', class: 'btn small' + (c.enabled ? '' : ' primary'), text: c.enabled ? 'Turn off' : 'Turn on' });
      toggle.addEventListener('click', () => run('claude_set', { enabled: !c.enabled, port: null }));
      const kids = [
        h('div', { class: 'claude-head' }, h('b', { text: 'Let Claude use CaelBit' }), pill, toggle),
        h('span', { class: 'muted small', text: 'Claude is an AI assistant. When this is on, Claude can scan, add table entries, change values and open tables in this CaelBit for you, in the background, while you keep using your mouse and keyboard. Only programs on this PC can connect, and everything Claude does is written to the Log tab. Turning it on or off works at once; it doesn\'t wait for Save.' }),
      ];
      if (problem) kids.push(h('div', { id: 'claude-error', class: 'claude-error', text: c.error || 'The connection couldn\'t start.' }));
      if (c.running) {
        const copyCmd = h('button', { id: 'claude-copy-command', class: 'btn small', text: 'Copy the setup command' });
        copyCmd.addEventListener('click', () => copyText(c.command, 'the setup command'));
        kids.push(h('div', { id: 'claude-setup', class: 'claude-setup' },
          h('b', { text: 'Connect Claude to it (once)' }),
          h('div', {}, h('span', { text: 'Claude desktop app: in Claude\'s Settings, open Extensions, then Advanced settings. Click Install Extension… and pick ' }), h('b', { text: 'CaelBit-for-Claude.mcpb' }), h('span', { text: ' from CaelBit\'s folder.' })),
          h('div', { class: 'claude-line' }, h('span', { text: 'Claude Code: paste this into a terminal.' }), copyCmd),
          h('span', { class: 'muted small', text: 'Then ask Claude to check CaelBit\'s status. The README has the steps in full.' })));
      }
      if (c.enabled) {
        const copyAddr = h('button', { class: 'btn small', text: 'Copy' });
        copyAddr.addEventListener('click', () => copyText(c.address, 'the address'));
        const copyKey = h('button', { id: 'claude-copy-key', class: 'btn small', text: 'Copy' });
        copyKey.addEventListener('click', () => copyText(c.token, 'the key'));
        const newKey = h('button', { id: 'claude-new-key', class: 'btn small', text: 'New key', title: 'Make a new key. Anything set up with the old key stops working until it is set up again.' });
        newKey.addEventListener('click', () => run('claude_new_key'));
        const port = h('input', { id: 'claude-port', type: 'number', class: 'claude-port', min: 1024, max: 65535, value: c.port, 'aria-label': 'Port' });
        const usePort = h('button', { id: 'claude-port-apply', class: 'btn small', text: 'Use this port' });
        const applyPort = () => {
          const n = Number(port.value);
          if (!Number.isInteger(n) || n < 1024 || n > 65535) { toast('A port is a whole number between 1024 and 65535.', 'warn'); return; }
          run('claude_set', { enabled: true, port: n });
        };
        usePort.addEventListener('click', applyPort);
        port.addEventListener('keydown', e => { if (e.key === 'Enter') { e.preventDefault(); applyPort(); } });
        const more = h('details', { id: 'claude-more', class: 'claude-more', open: moreOpen || problem },
          h('summary', { text: 'Address, key and port' }),
          h('div', { class: 'claude-grid' },
            h('span', { class: 'k', text: 'Address' }), h('span', { id: 'claude-address', class: 'mono v', text: c.address }), h('span', {}, copyAddr),
            h('span', { class: 'k', text: 'Key' }), h('span', { id: 'claude-key', class: 'mono v', text: c.token ? '••••••••••••' + c.token.slice(-4) : '' }), h('span', { class: 'claude-btns' }, copyKey, newKey),
            h('span', { class: 'k', text: 'Port' }), h('span', {}, port), h('span', {}, usePort)),
          h('span', { class: 'muted small', text: 'The key is a password for this connection. The Claude desktop app finds the port and the key by itself; other programs need them. A port is a number programs on one PC use to find each other: change it only if another program already uses this one.' }));
        more.addEventListener('toggle', () => { moreOpen = more.open; });
        kids.push(more);
      }
      box.replaceChildren(...kids);
    }
    render(first);
    return box;
  }

  // The choices Settings offers, as [milliseconds between two runs, what the list says].
  const FREEZE_SPEEDS = [[100, '10 times a second (normal)'], [50, '20 times a second'], [20, '50 times a second'], [10, '100 times a second (fastest)']];
  const REFRESH_SPEEDS = [[1000, 'Once a second'], [500, 'Twice a second'], [300, 'About 3 times a second (normal)'], [200, '5 times a second'], [100, '10 times a second']];
  const THEME_CYCLE = ['system', 'light', 'dark'];
  const THEME_LABELS = { system: 'System', light: 'Light', dark: 'Dark' };
  const THEME_MODES = [['system', 'Follow system'], ['light', 'Light'], ['dark', 'Dark']];
  const BUILTIN_COLOR_THEMES = [
    ['default', 'Default'],
    ['catppuccin', 'Catppuccin'],
    ['dracula', 'Dracula'],
    ['github', 'GitHub'],
    ['gruvbox', 'Gruvbox'],
    ['high-contrast', 'High Contrast'],
    ['nord', 'Nord'],
    ['one-dark', 'One Dark'],
    ['paper', 'Paper'],
    ['sepia', 'Sepia'],
    ['solarized', 'Solarized'],
    ['tokyo-night', 'Tokyo Night'],
  ];
  const OFF_ON_CHOICES = [['off', 'Off'], ['on', 'On']];

  function sanitizeColorTheme(raw) {
    const clean = String(raw || '').trim().toLowerCase();
    return /^[a-z0-9_-]{1,64}$/.test(clean) ? clean : 'default';
  }

  function themeList() {
    if (Array.isArray(S.themes) && S.themes.length) return S.themes;
    return BUILTIN_COLOR_THEMES.map(([id, name]) => ({ id, name, is_user: false, css: null }));
  }

  async function loadThemes() {
    try {
      const out = await invoke('themes_list');
      if (out && Array.isArray(out.themes) && out.themes.length) {
        S.themes = out.themes.map(t => ({
          id: sanitizeColorTheme(t.id),
          name: neutralizeBidi(t.name || t.id),
          is_user: !!t.is_user,
          css: typeof t.css === 'string' ? t.css : null,
        }));
      } else {
        S.themes = BUILTIN_COLOR_THEMES.map(([id, name]) => ({ id, name, is_user: false, css: null }));
      }
      S.customCss = out && typeof out.custom_css === 'string' ? out.custom_css : '';
    } catch {
      S.themes = BUILTIN_COLOR_THEMES.map(([id, name]) => ({ id, name, is_user: false, css: null }));
      S.customCss = '';
    }
    const customEl = $('#user-custom-css');
    if (customEl && customEl.textContent !== S.customCss) {
      customEl.textContent = S.customCss;
    }
  }

  function applyAppearance(ap) {
    if (!ap) return;
    const mode = THEME_CYCLE.includes(ap.theme_mode) ? ap.theme_mode : 'system';
    const colorTheme = sanitizeColorTheme(ap.color_theme);
    const boostContrast = !!ap.boost_contrast;
    const backdropBlur = !!ap.backdrop_blur;
    const systemDark = typeof ap.system_dark === 'boolean' ? ap.system_dark : !!S.appearance.system_dark;
    let resolved = ap.resolved_theme;
    if (resolved !== 'light' && resolved !== 'dark') {
      resolved = mode === 'dark' ? 'dark' : mode === 'light' ? 'light' : (systemDark ? 'dark' : 'light');
    }
    S.appearance = {
      theme_mode: mode,
      color_theme: colorTheme,
      boost_contrast: boostContrast,
      backdrop_blur: backdropBlur,
      resolved_theme: resolved,
      system_dark: systemDark,
    };
    const root = document.documentElement;
    root.dataset.theme = resolved;
    root.dataset.colorTheme = colorTheme;
    if (boostContrast) root.dataset.contrast = 'high';
    else root.removeAttribute('data-contrast');
    root.dataset.backdropBlur = backdropBlur ? 'on' : 'off';

    const entry = themeList().find(t => t.id === colorTheme);
    const link = $('#theme-css');
    const userEl = $('#user-theme-css');
    if (entry && entry.is_user && entry.css) {
      if (link && link.getAttribute('href') !== 'themes/default.css') link.setAttribute('href', 'themes/default.css');
      if (userEl && userEl.textContent !== entry.css) userEl.textContent = entry.css;
    } else {
      const wantId = entry ? entry.id : 'default';
      const wantHref = `themes/${wantId}.css`;
      if (link && link.getAttribute('href') !== wantHref) link.setAttribute('href', wantHref);
      if (userEl && userEl.textContent !== '') userEl.textContent = '';
    }
    renderToolbar();
  }

  let ramTimer = null;
  let ramBusy = false;
  function fmtMb(bytes) {
    return `${Math.max(1, Math.round(Number(bytes || 0) / (1024 * 1024)))} MB`;
  }
  async function sampleRamOnce() {
    if (!S.showRamMetrics || document.hidden || ramBusy) return;
    const el = $('#status-ram');
    if (!el) return;
    ramBusy = true;
    try {
      const m = await invoke('app_memory_usage');
      if (!S.showRamMetrics || !m) return;
      el.textContent = `RAM ${fmtMb(m.total_bytes)}`;
      el.title = `Total: ${fmtMb(m.total_bytes)} (App: ${fmtMb(m.app_bytes)}, WebView: ${fmtMb(m.webview_bytes)} across ${m.webview_processes || 0} process${m.webview_processes === 1 ? '' : 'es'})`;
    } catch { /* ignore transient sampling error */ } finally {
      ramBusy = false;
    }
  }
  function startRamMetrics(enabled) {
    clearInterval(ramTimer);
    ramTimer = null;
    S.showRamMetrics = !!enabled;
    const el = $('#status-ram');
    const sep = $('#status-ram-sep');
    if (!S.showRamMetrics) {
      if (el) {
        show(el, false);
        el.textContent = '';
        el.title = "CaelBit's own memory usage";
      }
      if (sep) show(sep, false);
      return;
    }
    if (el) show(el, true);
    if (sep) show(sep, true);
    sampleRamOnce();
    ramTimer = setInterval(sampleRamOnce, 2000);
  }

  function announce(text) {
    const el = $('#sr-announcer');
    if (!el) return;
    el.textContent = '';
    requestAnimationFrame(() => {
      el.textContent = text;
    });
  }

  async function applyAndSaveThemeMode(mode) {
    const next = THEME_CYCLE.includes(mode) ? mode : 'system';
    try {
      const sync = await invoke('settings_set_appearance', {
        theme_mode: next,
        color_theme: S.appearance.color_theme || 'default',
        boost_contrast: !!S.appearance.boost_contrast,
        backdrop_blur: !!S.appearance.backdrop_blur,
      });
      applyAppearance(sync);
      const msg = `Theme: ${THEME_LABELS[next]} (${sync.resolved_theme === 'dark' ? 'Dark' : 'Light'})`;
      announce(msg);
      toast(msg, 'info', 2500);
    } catch (e) { fail(e); }
  }

  async function cycleThemeMode() {
    const cur = S.appearance.theme_mode || 'system';
    const next = THEME_CYCLE[(THEME_CYCLE.indexOf(cur) + 1) % THEME_CYCLE.length];
    await applyAndSaveThemeMode(next);
  }

  /** (Re)start the timer that keeps the table's Value column up to date. */
  let tableRefreshTimer = null;
  function startTableRefresh(ms) {
    clearInterval(tableRefreshTimer);
    tableRefreshTimer = setInterval(() => { if (S.tab === 'table' && !document.hidden) refreshTableValues(); }, ms);
  }

  async function openSettings(initialCat = 'appearance') {
    let st, claude;
    try {
      await loadThemes();
      st = await invoke('settings_get');
      claude = await invoke('claude_get');
    } catch (e) {
      showErrorDialog("Couldn't open Preferences", "CaelBit couldn't load your current settings.", errText(e));
      return;
    }
    const a = h('input', { id: 'set-ask-attach', type: 'checkbox', checked: st.ask_attach_on_open });
    const b = h('input', { id: 'set-ask-open', type: 'checkbox', checked: st.ask_open_on_attach });
    let forget = false;
    const note = h('span', { text: st.remembered ? `CaelBit remembers the last table for ${plural(st.remembered, 'game', 'games')}.` : 'No tables remembered yet.' });
    const forgetBtn = h('button', { id: 'set-forget-tables', type: 'button', class: 'btn small', text: 'Forget them', disabled: !st.remembered });
    forgetBtn.addEventListener('click', () => {
      forget = true;
      forgetBtn.disabled = true;
      note.textContent = 'They will be forgotten when you click Save.';
    });
    // speeds: a list of sensible choices each; the one nearest to the saved setting is shown
    const speedSelect = (id, choices, current) => {
      const nearest = choices.reduce((best, c) => (Math.abs(c[0] - current) < Math.abs(best[0] - current) ? c : best));
      return h('select', { id, value: String(nearest[0]) }, choices.map(([ms, label]) => h('option', { value: String(ms), text: label })));
    };
    const freezeSpeed = speedSelect('set-freeze-speed', FREEZE_SPEEDS, st.freeze_ms);
    const refreshSpeed = speedSelect('set-refresh-speed', REFRESH_SPEEDS, st.refresh_ms);
    // what happens to the extensions a table comes with when the table is opened
    const extOnOpen = h('select', { id: 'set-ext-open', value: EXT_ON_OPEN.some(([k]) => k === st.extensions_on_open) ? st.extensions_on_open : 'ask' },
      EXT_ON_OPEN.map(([k, label]) => h('option', { value: k, text: label })));
    let selectedThemeMode = THEME_CYCLE.includes(st.theme_mode) ? st.theme_mode : 'system';
    const themeModeBtns = THEME_MODES.map(([k, label]) => {
      const shortLabel = k === 'system' ? 'System' : label;
      const btn = h('button', {
        type: 'button',
        class: 'prefs-seg-btn',
        'data-theme-mode': k,
        'aria-pressed': String(k === selectedThemeMode),
        text: shortLabel,
      });
      btn.addEventListener('click', () => {
        selectedThemeMode = k;
        themeModeBtns.forEach(b => { b.setAttribute('aria-pressed', String(b.dataset.themeMode === k)); });
      });
      return btn;
    });
    const themeModeGroup = h('div', { id: 'set-theme-mode', class: 'prefs-seg', role: 'group', 'aria-label': 'Theme mode' }, themeModeBtns);
    const themes = themeList();
    const curTheme = sanitizeColorTheme(st.color_theme);
    const selectedTheme = themes.some(t => t.id === curTheme) ? curTheme : 'default';
    const colorTheme = h('select', { id: 'set-color-theme', value: selectedTheme },
      themes.map(t => h('option', { value: t.id, text: t.is_user ? `${t.name} (Custom)` : t.name })));
    const boostContrast = h('select', { id: 'set-boost-contrast', value: st.boost_contrast ? 'on' : 'off' },
      OFF_ON_CHOICES.map(([k, label]) => h('option', { value: k, text: label })));
    const backdropBlur = h('select', { id: 'set-backdrop-blur', value: st.backdrop_blur ? 'on' : 'off' },
      OFF_ON_CHOICES.map(([k, label]) => h('option', { value: k, text: label })));
    const gpuAccel = h('select', { id: 'set-gpu-accel', value: st.gpu_acceleration ? 'on' : 'off' },
      OFF_ON_CHOICES.map(([k, label]) => h('option', { value: k, text: label })));
    const ramMetrics = h('select', { id: 'set-ram-metrics', value: st.show_ram_metrics ? 'on' : 'off' },
      OFF_ON_CHOICES.map(([k, label]) => h('option', { value: k, text: label })));
    const resetColsBtn = h('button', {
      id: 'set-reset-cols',
      type: 'button',
      class: 'btn small',
      text: 'Reset table columns to default',
      disabled: usualColumns(),
    });
    const resetColsNote = h('span', {
      class: 'muted small',
      text: usualColumns() ? 'The table is already using its default columns, order and widths.' : 'Restore Freeze, Name, Type, Value and Notes in their default order and widths.',
    });
    resetColsBtn.addEventListener('click', () => {
      S.cols.shown = new Set(USUAL_COLS);
      S.cols.order = COLS.map(c => c.key);
      S.cols.widths = {};
      columnsChanged();
      resetColsBtn.disabled = true;
      resetColsNote.textContent = 'Table columns restored to default.';
      announce('Table columns restored to default.');
    });

    const panes = [
      {
        id: 'appearance',
        label: 'Appearance',
        el: h('div', { class: 'prefs-pane', 'data-pane': 'appearance' },
          h('h4', { class: 'prefs-pane-title', text: 'Appearance' }),
          h('div', { class: 'settings-appearance' },
            h('div', { class: 'field' }, h('span', { text: 'Theme mode' }), themeModeGroup),
            h('label', { class: 'field' }, h('span', { text: 'Color theme' }), colorTheme),
            h('label', { class: 'field' }, h('span', { text: 'Boost UI contrast' }), boostContrast)),
          h('p', { class: 'muted small', text: 'Switch quickly between System, Light and Dark with Ctrl+Shift+T, or pick any theme with Ctrl+K.' }),
          h('p', { class: 'muted small', text: 'Custom themes (*.css with /* @name: ... */) and custom.css can be placed in CaelBit\'s config folder (max 2 MB each).' })),
      },
      {
        id: 'table',
        label: 'Table & Extensions',
        el: h('div', { class: 'prefs-pane', 'data-pane': 'table' },
          h('h4', { class: 'prefs-pane-title', text: 'Table & Extensions' }),
          h('div', { class: 'settings-ext' },
            h('label', { class: 'field' }, h('span', { text: 'When you open a table that comes with extensions' }), extOnOpen),
            h('p', { class: 'muted small', text: 'Extensions are small scripts that add buttons, switches and hotkeys for one game. They can read and change the memory of the program you attach to, so let CaelBit turn them on by itself only if you trust where your tables come from. Either way, you can turn each one on or off in the Extensions tab, and CaelBit remembers for each table which ones you had on.' })),
          h('div', { class: 'prefs-section' },
            h('b', { text: 'Table columns' }),
            h('div', { class: 'prefs-section-row' }, resetColsBtn),
            resetColsNote)),
      },
      {
        id: 'behavior',
        label: 'Behavior',
        el: h('div', { class: 'prefs-pane', 'data-pane': 'behavior' },
          h('h4', { class: 'prefs-pane-title', text: 'Behavior' }),
          h('label', { class: 'check top' }, a, h('span', {},
            h('b', { text: 'After you open a table, offer to attach to its game' }),
            h('span', { class: 'muted small block', text: "Only if the game is already running. CaelBit asks first; it doesn't attach by itself." }))),
          h('label', { class: 'check top' }, b, h('span', {},
            h('b', { text: 'After you attach to a game, offer to open the last table you used with it' }),
            h('span', { class: 'muted small block', text: 'CaelBit remembers the table you last opened or saved for each game.' }))),
          h('p', { class: 'muted small', text: 'Nothing happens when CaelBit starts or when a game starts. These only run right after you open a table or attach to a game yourself.' })),
      },
      {
        id: 'performance',
        label: 'Performance',
        el: h('div', { class: 'prefs-pane', 'data-pane': 'performance' },
          h('h4', { class: 'prefs-pane-title', text: 'Performance' }),
          h('label', { class: 'field' }, h('span', { text: 'WebView hardware acceleration (GPU)' }), gpuAccel),
          h('p', { class: 'muted small', text: 'Off by default for lower memory usage. Changes take effect the next time you restart CaelBit.' }),
          h('label', { class: 'field' }, h('span', { text: 'Show RAM usage in status bar' }), ramMetrics),
          h('p', { class: 'muted small', text: 'Off by default. When turned off, CaelBit does zero background memory polling.' }),
          h('label', { class: 'field' }, h('span', { text: 'Modal backdrop blur' }), backdropBlur),
          h('p', { class: 'muted small', text: 'Off by default to keep software rendering fast and memory usage low.' }),
          h('div', { class: 'settings-speeds' },
            h('label', { class: 'field' }, h('span', { text: 'Put frozen values back' }), freezeSpeed),
            h('label', { class: 'field' }, h('span', { text: "Read the table's values again" }), refreshSpeed),
            h('p', { class: 'muted small', text: 'A game can act on a changed value in the moment before CaelBit puts it back. Putting frozen values back more often makes that moment shorter. The second choice only changes how often the Value column is brought up to date.' }))),
      },
      {
        id: 'security',
        label: 'Security',
        el: h('div', { class: 'prefs-pane', 'data-pane': 'security' },
          h('h4', { class: 'prefs-pane-title', text: 'Security' }),
          h('div', { class: 'settings-row' }, note, forgetBtn),
          h('p', { class: 'muted small', text: 'CaelBit is offline-first with zero telemetry, uses GPU-off software rendering, and runs its WebView in an ephemeral/incognito profile that is cleaned up on exit.' }),
          claudeSection(claude)),
      },
    ];

    const navBtns = panes.map(p => h('button', {
      type: 'button',
      class: 'prefs-cat',
      'data-cat': p.id,
      text: p.label,
    }));

    const selectCat = (id, focusBtn = false) => {
      const target = panes.some(p => p.id === id) ? id : panes[0].id;
      panes.forEach((p, i) => {
        const active = p.id === target;
        show(p.el, active);
        if (active) navBtns[i].setAttribute('aria-current', 'page');
        else navBtns[i].removeAttribute('aria-current');
        if (active && focusBtn) navBtns[i].focus();
      });
    };

    navBtns.forEach((btn, idx) => {
      btn.addEventListener('click', () => selectCat(panes[idx].id));
      btn.addEventListener('keydown', e => {
        let next = -1;
        if (e.key === 'ArrowDown' || e.key === 'ArrowRight') next = (idx + 1) % navBtns.length;
        else if (e.key === 'ArrowUp' || e.key === 'ArrowLeft') next = (idx - 1 + navBtns.length) % navBtns.length;
        else if (e.key === 'Home') next = 0;
        else if (e.key === 'End') next = navBtns.length - 1;
        if (next >= 0) {
          e.preventDefault();
          selectCat(panes[next].id, true);
        }
      });
    });

    selectCat(initialCat);

    const layout = h('div', { class: 'prefs-layout' },
      h('nav', { class: 'prefs-nav', 'aria-label': 'Preferences categories' }, navBtns),
      h('div', { class: 'prefs-content' }, panes.map(p => p.el)));

    openModal({
      title: 'Preferences',
      wide: true,
      className: 'prefs-modal',
      body: layout,
      buttons: [
        { label: 'Cancel' },
        {
          label: 'Save', kind: 'primary', onClick: async () => {
            await invoke('settings_set', { ask_attach_on_open: a.checked, ask_open_on_attach: b.checked, forget_tables: forget });
            await invoke('settings_set_extensions_on_open', { choice: extOnOpen.value });
            const refresh_ms = Number(refreshSpeed.value);
            await invoke('settings_set_speeds', { freeze_ms: Number(freezeSpeed.value), refresh_ms });
            const nextGpu = gpuAccel.value === 'on';
            const nextRam = ramMetrics.value === 'on';
            const gpuChanged = nextGpu !== !!st.gpu_acceleration;
            await invoke('settings_set_performance', { gpu_acceleration: nextGpu, show_ram_metrics: nextRam });
            S.gpuAcceleration = nextGpu;
            startRamMetrics(nextRam);
            const sync = await invoke('settings_set_appearance', {
              theme_mode: selectedThemeMode,
              color_theme: colorTheme.value,
              boost_contrast: boostContrast.value === 'on',
              backdrop_blur: backdropBlur.value === 'on',
            });
            applyAppearance(sync);
            startTableRefresh(refresh_ms);
            const msg = gpuChanged
              ? 'Preferences saved. GPU acceleration change takes effect on next restart.'
              : 'Preferences saved.';
            announce(msg);
            toast(msg, 'ok', gpuChanged ? 4500 : 2000);
          },
        },
      ],
    });
  }

  const UPDATE_UI_COOLDOWN_MAX_SECS = 30;
  let updateCheckInFlight = false;
  let updateCooldownUntil = 0;
  let updateCooldownTimer = 0;
  let lastUpdateResult = null;
  let activeAboutHandles = null;

  function stopUpdateCooldownTimer() {
    if (updateCooldownTimer) {
      clearInterval(updateCooldownTimer);
      updateCooldownTimer = 0;
    }
  }

  function syncAboutUpdateButton() {
    if (!activeAboutHandles) return;
    const { checkBtn } = activeAboutHandles;
    if (updateCheckInFlight) {
      stopUpdateCooldownTimer();
      checkBtn.disabled = true;
      checkBtn.textContent = 'Checking…';
      return;
    }
    const remMs = updateCooldownUntil - Date.now();
    if (remMs > 0) {
      const remSecs = Math.ceil(remMs / 1000);
      checkBtn.disabled = true;
      checkBtn.textContent = `Checked (wait ${remSecs}s)`;
      if (!updateCooldownTimer) {
        updateCooldownTimer = setInterval(() => {
          if (!activeAboutHandles) {
            stopUpdateCooldownTimer();
            return;
          }
          syncAboutUpdateButton();
        }, 1000);
      }
      return;
    }
    stopUpdateCooldownTimer();
    checkBtn.disabled = false;
    checkBtn.textContent = 'Check for Updates…';
  }

  function renderAboutUpdateResult(res) {
    if (!activeAboutHandles || !res) return;
    const { updateStatus, updateMsg, viewReleaseBtn, setReleaseUrl } = activeAboutHandles;
    show(updateStatus, true);
    const msg = neutralizeBidi(res.message ? res.message : 'Unable to check for updates.');
    updateMsg.textContent = msg;
    setReleaseUrl('');
    show(viewReleaseBtn, false);
    if (res.status === 'update_available') {
      updateStatus.className = 'about-update-status status-available';
      if (res.release_url && typeof res.release_url === 'string' && res.release_url.startsWith('https://github.com/cael-apps/caelbit/releases/')) {
        setReleaseUrl(res.release_url);
        show(viewReleaseBtn, true);
      }
    } else if (res.status === 'up_to_date') {
      updateStatus.className = 'about-update-status';
    } else if (res.status === 'in_progress') {
      updateStatus.className = 'about-update-status';
      updateMsg.textContent = 'Checking GitHub Releases…';
    } else {
      updateStatus.className = 'about-update-status status-error';
    }
  }

  function openAbout(autoCheck = false) {
    const repoUrl = 'https://github.com/cael-apps/caelbit';
    const mitUrl = 'https://opensource.org/license/mit';
    const icon = h('img', { class: 'about-icon', src: 'icon-128.png', width: 28, height: 28, alt: '' });

    const updateStatus = h('div', { id: 'about-update-status', class: 'about-update-status hidden', role: 'status', 'aria-live': 'polite' });
    const updateMsg = h('span', { id: 'about-update-msg' });
    const viewReleaseBtn = h('button', { id: 'btn-copy-release', type: 'button', class: 'btn primary small hidden', text: 'View Release on GitHub' });
    let lastReleaseUrl = '';
    viewReleaseBtn.addEventListener('click', () => {
      if (lastReleaseUrl) confirmExternalLink(lastReleaseUrl, 'Release Page');
    });
    updateStatus.append(updateMsg, viewReleaseBtn);

    const checkBtn = h('button', { id: 'btn-check-updates', type: 'button', class: 'btn primary', text: 'Check for Updates…' });
    const repoBtn = h('button', { id: 'btn-about-repo', type: 'button', class: 'btn', text: 'GitHub Repository' });
    repoBtn.addEventListener('click', () => confirmExternalLink(repoUrl, 'GitHub Repository'));

    const mitLink = h('a', { id: 'link-about-license', class: 'about-license-link', href: mitUrl, text: 'MIT License' });
    mitLink.addEventListener('click', e => {
      e.preventDefault();
      confirmExternalLink(mitUrl, 'MIT License');
    });

    activeAboutHandles = {
      checkBtn,
      updateStatus,
      updateMsg,
      viewReleaseBtn,
      setReleaseUrl: u => { lastReleaseUrl = u; },
    };

    const runUpdateCheck = async () => {
      if (updateCheckInFlight || Date.now() < updateCooldownUntil) return;
      updateCheckInFlight = true;
      syncAboutUpdateButton();
      if (activeAboutHandles) {
        show(activeAboutHandles.updateStatus, true);
        activeAboutHandles.updateStatus.className = 'about-update-status';
        activeAboutHandles.updateMsg.textContent = 'Checking GitHub Releases…';
        activeAboutHandles.setReleaseUrl('');
        show(activeAboutHandles.viewReleaseBtn, false);
      }
      try {
        const res = await invoke('check_for_updates');
        if (!res || res.status !== 'in_progress') {
          updateCheckInFlight = false;
          lastUpdateResult = res || { status: 'error', message: 'Unable to check for updates.' };
          if (!res || res.status !== 'not_configured') {
            const rawSecs = Number(res && res.retry_after_secs);
            const uiSecs = Math.min(
              UPDATE_UI_COOLDOWN_MAX_SECS,
              Math.max(5, Number.isFinite(rawSecs) && rawSecs > 0 ? Math.trunc(rawSecs) : UPDATE_UI_COOLDOWN_MAX_SECS),
            );
            updateCooldownUntil = Date.now() + uiSecs * 1000;
          }
        }
        renderAboutUpdateResult(lastUpdateResult || res);
      } catch (e) {
        updateCheckInFlight = false;
        lastUpdateResult = { status: 'error', message: errText(e), retry_after_secs: UPDATE_UI_COOLDOWN_MAX_SECS };
        updateCooldownUntil = Date.now() + UPDATE_UI_COOLDOWN_MAX_SECS * 1000;
        renderAboutUpdateResult(lastUpdateResult);
      } finally {
        syncAboutUpdateButton();
      }
    };
    checkBtn.addEventListener('click', runUpdateCheck);

    openModal({
      title: 'About CaelBit',
      className: 'about-modal',
      body: h('div', { class: 'about-box' },
        h('div', { class: 'about-head' },
          icon,
          h('div', { class: 'about-title-row' },
            h('span', { class: 'about-name', text: 'CaelBit' }),
            h('span', { class: 'about-ver', text: 'v0.16.0' }))),
        h('p', { class: 'about-desc', text: 'Memory editor for single-player games with live value scanning, freezing, pointer chains, Cheat Engine .CT imports, Rhai extensions, and TOML/ZIP tables.' }),
        h('div', { class: 'about-actions' }, checkBtn, repoBtn),
        updateStatus,
        h('div', { class: 'about-credits' }, mitLink)),
      buttons: [],
      onClose: () => {
        stopUpdateCooldownTimer();
        activeAboutHandles = null;
      },
    });
    if (updateCheckInFlight) {
      show(updateStatus, true);
      updateStatus.className = 'about-update-status';
      updateMsg.textContent = 'Checking GitHub Releases…';
    } else if (lastUpdateResult) {
      renderAboutUpdateResult(lastUpdateResult);
    }
    syncAboutUpdateButton();
    if (autoCheck === true) runUpdateCheck();
  }

  function jumpToTableEntry(id) {
    const item = S.table && S.table.entries.find(e => e.id === id);
    if (!item) return;
    const parts = groupParts(item.entry.group);
    for (let d = 1; d <= parts.length; d++) {
      S.collapsed.delete(groupKey(parts.slice(0, d)));
    }
    S.entrySel = new Set([id]);
    S.entryAnchor = id;
    switchTab('table');
    renderTable();
    updateEntrySel();
    refreshTableValues();
    const tr = $(`#entry-table tbody tr[data-id="${id}"]`);
    if (tr) tr.scrollIntoView({ block: 'nearest' });
  }

  function jumpToTableGroup(group) {
    const parts = groupParts(group);
    for (let d = 1; d <= parts.length; d++) {
      S.collapsed.delete(groupKey(parts.slice(0, d)));
    }
    switchTab('table');
    foldChanged();
    const tr = $$('#entry-table tbody tr.group').find(r => r.dataset.group === group);
    if (tr) tr.scrollIntoView({ block: 'nearest' });
  }

  async function applyThemeById(id) {
    try {
      const sync = await invoke('settings_set_appearance', {
        theme_mode: S.appearance.theme_mode || 'system',
        color_theme: id,
        boost_contrast: !!S.appearance.boost_contrast,
        backdrop_blur: !!S.appearance.backdrop_blur,
      });
      applyAppearance(sync);
      const t = themeList().find(x => x.id === id);
      const msg = `Color theme: ${t ? t.name : id}`;
      announce(msg);
      toast(msg, 'info', 2000);
    } catch (e) { fail(e); }
  }

  function openCommandPalette() {
    const commands = [
      { category: 'Command', label: 'Choose a program…', run: () => openProcPicker() },
      S.attached ? { category: 'Command', label: 'Detach from program', run: () => $('#btn-detach').click() } : null,
      { category: 'Command', label: 'Open table…', kbd: 'Ctrl+O', run: tableOpen },
      { category: 'Command', label: 'New table', kbd: 'Ctrl+N', run: tableNew },
      { category: 'Command', label: 'Save table', kbd: 'Ctrl+S', run: () => tableSave(false) },
      { category: 'Command', label: 'Save table as…', kbd: 'Ctrl+Shift+S', run: () => tableSave(true) },
      { category: 'Command', label: 'Import Cheat Engine table (.CT)…', run: ctImport },
      { category: 'Command', label: 'Add address manually…', run: () => openEntryEditor(null) },
      { category: 'Command', label: 'Table details…', run: openTableInfo },
      { category: 'Command', label: 'Choose columns…', run: () => $('#btn-columns').click() },
      { category: 'Command', label: 'Collapse all groups', run: () => setAllGroups(true) },
      { category: 'Command', label: 'Expand all groups', run: () => setAllGroups(false) },
      { category: 'View', label: 'Switch to Table tab', run: () => switchTab('table') },
      { category: 'View', label: 'Switch to Extensions tab', run: () => switchTab('ext') },
      { category: 'View', label: 'Switch to Pointer scan tab', run: () => switchTab('pointer') },
      { category: 'View', label: 'Switch to Memory tab', run: () => switchTab('mem') },
      { category: 'View', label: 'Switch to Log tab', run: () => switchTab('log') },
      { category: 'Toggle', label: 'Cycle theme mode (System / Light / Dark)', kbd: 'Ctrl+Shift+T', run: cycleThemeMode },
      { category: 'Toggle', label: 'Toggle Always on Top', kbd: 'Ctrl+Shift+P', run: toggleOnTop },
      { category: 'Toggle', label: 'Toggle Fullscreen', kbd: 'F11', run: toggleFullscreen },
      { category: 'Command', label: 'Preferences…', kbd: 'Ctrl+,', run: () => openSettings() },
      { category: 'Command', label: 'About CaelBit', run: () => openAbout(false) },
      { category: 'Command', label: 'Check for Updates…', run: () => openAbout(true) },
    ].filter(Boolean);

    const themes = themeList().map(t => ({
      category: 'Theme',
      label: t.is_user ? `${t.name} (Custom)` : t.name,
      sub: t.id === S.appearance.color_theme ? 'active' : t.id,
      run: () => applyThemeById(t.id),
    }));

    const entries = [
      ...groupNames().map(g => ({
        category: 'Group',
        label: neutralizeBidi(g),
        sub: 'group',
        run: () => jumpToTableGroup(g),
      })),
      ...((S.table && S.table.entries) || []).map(e => ({
        category: 'Entry',
        label: neutralizeBidi(e.entry.name),
        sub: neutralizeBidi(e.entry.group || ''),
        run: () => jumpToTableEntry(e.id),
      })),
    ];

    const input = h('input', {
      id: 'palette-input',
      type: 'text',
      class: 'palette-input',
      role: 'combobox',
      'aria-expanded': 'true',
      'aria-controls': 'palette-list',
      'aria-autocomplete': 'list',
      'aria-label': 'Command palette search',
      placeholder: 'Type > for commands, @ for themes, # for entries…',
      spellcheck: 'false',
      autocomplete: 'off',
    });
    const list = h('div', { id: 'palette-list', class: 'palette-list', role: 'listbox', 'aria-label': 'Command palette results' });
    const paletteStatus = h('div', { id: 'palette-status', class: 'sr-only', role: 'status', 'aria-live': 'polite', 'aria-atomic': 'true' });
    let filtered = [];
    let activeIdx = 0;
    let modal = null;

    const scorePaletteMatch = (query, label, sub = '', cat = '', kbd = '') => {
      if (!query) return 1;
      const q = query.toLowerCase();
      const t = String(label || '').toLowerCase();
      const s = `${sub} ${cat} ${kbd}`.toLowerCase();
      if (t === q) return 1000;
      if (t.startsWith(q)) return 800 - t.length;
      if (t.includes(' ' + q) || t.includes('/' + q) || t.includes('-' + q)) return 650 - t.length;
      if (t.includes(q)) return 500 - t.indexOf(q);
      if (s.includes(q)) return 320 - s.indexOf(q);
      const hay = `${t} ${s}`;
      let qi = 0;
      let span = 0;
      for (let i = 0; i < hay.length && qi < q.length; i++) {
        if (hay[i] === q[qi]) qi++;
        else if (qi > 0) span++;
      }
      return qi === q.length ? Math.max(10, 200 - span) : 0;
    };

    const matchItems = (items, query) => {
      const q = query.trim().toLowerCase();
      if (!q) return items;
      const scored = [];
      for (const it of items) {
        const score = scorePaletteMatch(q, it.label, it.sub || '', it.category, it.kbd || '');
        if (score > 0) scored.push({ it, score });
      }
      scored.sort((a, b) => b.score - a.score);
      return scored.map(x => x.it);
    };

    const updateActive = scroll => {
      const buttons = $$('.palette-item', list);
      buttons.forEach((btn, idx) => {
        const on = idx === activeIdx;
        btn.setAttribute('aria-selected', String(on));
        if (on) {
          input.setAttribute('aria-activedescendant', btn.id);
          if (scroll) btn.scrollIntoView({ block: 'nearest' });
        }
      });
      if (!buttons.length) input.removeAttribute('aria-activedescendant');
    };

    const renderList = () => {
      const raw = input.value;
      const trimmed = raw.trimStart();
      if (trimmed.startsWith('>')) filtered = matchItems(commands, trimmed.slice(1));
      else if (trimmed.startsWith('@')) filtered = matchItems(themes, trimmed.slice(1));
      else if (trimmed.startsWith('#')) filtered = matchItems(entries, trimmed.slice(1));
      else filtered = matchItems([...commands, ...themes, ...entries], trimmed);
      filtered = filtered.slice(0, 80);
      activeIdx = 0;
      if (!filtered.length) {
        list.replaceChildren(h('div', { class: 'palette-empty', text: 'No matching commands, themes, or entries.' }));
        input.removeAttribute('aria-activedescendant');
        paletteStatus.textContent = 'No matching results';
        return;
      }
      paletteStatus.textContent = `${filtered.length} ${filtered.length === 1 ? 'result' : 'results'}`;
      const rows = filtered.map((it, idx) => {
        const btn = h('button', {
          type: 'button',
          id: `palette-opt-${idx}`,
          class: 'palette-item',
          role: 'option',
          'aria-selected': String(idx === activeIdx),
          tabindex: '-1',
        },
          h('span', { class: 'palette-badge', text: it.category }),
          h('span', { class: 'palette-item-main', text: it.label }),
          it.sub ? h('span', { class: 'palette-item-sub', text: it.sub }) : null,
          it.kbd ? h('span', { class: 'palette-kbd', text: it.kbd }) : null);
        btn.addEventListener('mousemove', () => {
          if (activeIdx !== idx) {
            activeIdx = idx;
            updateActive(false);
          }
        });
        btn.addEventListener('click', () => runItem(idx));
        return btn;
      });
      list.replaceChildren(...rows);
      updateActive(false);
    };

    const runItem = idx => {
      const it = filtered[idx];
      if (!it) return;
      if (modal) modal.close();
      Promise.resolve(it.run()).catch(fail);
    };

    const setPrefix = p => {
      input.value = p;
      input.focus();
      renderList();
    };
    const prefixes = h('div', { class: 'palette-prefixes' },
      h('button', { type: 'button', class: 'btn small palette-prefix', text: '> Commands', onClick: () => setPrefix('> ') }),
      h('button', { type: 'button', class: 'btn small palette-prefix', text: '@ Themes', onClick: () => setPrefix('@ ') }),
      h('button', { type: 'button', class: 'btn small palette-prefix', text: '# Entries', onClick: () => setPrefix('# ') }));

    input.addEventListener('input', renderList);
    input.addEventListener('keydown', e => {
      if (!filtered.length) return;
      if (e.key === 'ArrowDown') { e.preventDefault(); activeIdx = (activeIdx + 1) % filtered.length; updateActive(true); }
      else if (e.key === 'ArrowUp') { e.preventDefault(); activeIdx = (activeIdx - 1 + filtered.length) % filtered.length; updateActive(true); }
      else if (e.key === 'Home') { e.preventDefault(); activeIdx = 0; updateActive(true); }
      else if (e.key === 'End') { e.preventDefault(); activeIdx = filtered.length - 1; updateActive(true); }
      else if (e.key === 'PageDown') { e.preventDefault(); activeIdx = Math.min(filtered.length - 1, activeIdx + 8); updateActive(true); }
      else if (e.key === 'PageUp') { e.preventDefault(); activeIdx = Math.max(0, activeIdx - 8); updateActive(true); }
      else if (e.key === 'Enter') { e.preventDefault(); runItem(activeIdx); }
    });

    renderList();
    modal = openModal({
      title: 'Command Palette',
      className: 'palette-modal',
      backdropClass: 'palette-back',
      body: [h('div', { class: 'palette-top' }, input, prefixes), list, paletteStatus],
      buttons: [],
    });
  }

  // ------------------------------------------------------------------ extensions
  async function loadExts() {
    try {
      S.exts = await invoke('ext_state');
      renderExts();
    } catch (e) { fail(e); }
  }

  const extSig = exts => JSON.stringify(exts.map(x => [x.file, x.path, x.name, x.about, x.needed, x.readme, x.inside, x.enabled, x.error, x.controls.map(c => [c.kind, c.id, c.label]), x.keys]));

  function renderExts() {
    closePicker(); // its button is about to be replaced
    S.extSig = extSig(S.exts);
    const list = $('#ext-list');
    list.replaceChildren(...S.exts.map(x => {
      const status = x.error ? h('span', { class: 'pill bad', text: 'Error' }) : x.enabled ? h('span', { class: 'pill on', text: 'On' }) : h('span', { class: 'pill', text: 'Off' });
      const toggle = h('button', { class: 'btn small ' + (x.enabled ? '' : 'primary'), text: x.enabled ? 'Turn off' : 'Turn on' });
      toggle.addEventListener('click', () => (x.enabled ? extEnable(x, false) : extEnable(x, true)));
      const reload = h('button', { class: 'btn small', text: 'Reload', title: 'Load the script again (after editing it)', disabled: !x.enabled });
      reload.addEventListener('click', () => extReload(x));
      // (a script inside a one-file table has no file of its own that would stay)
      const remove = h('button', { class: 'btn small', text: 'Remove', title: x.inside ? "Remove from this table. Its script is inside the table's file, and is taken out of it the next time you save" : 'Remove from this table (the file stays on disk)' });
      remove.addEventListener('click', () => removeExt(x));
      // (only an extension the table names a readme for has the button; it works whether the
      // extension is on or off)
      const readme = x.readme ? h('button', { class: 'btn small ext-readme', text: 'Readme', title: 'How this extension is used: its readme' }) : null;
      if (readme) readme.addEventListener('click', () => openReadme(x.index));
      const safePath = neutralizeBidi(x.path);
      const card = h('div', { class: 'ext-card', 'data-index': x.index },
        h('div', { class: 'ext-head' }, h('span', { class: 'name', text: x.name }), status, h('span', { class: 'path', text: safePath, title: safePath }), readme, toggle, reload, remove));
      // what the table says about it: one line, and whether the table's entries need it
      const about = [x.about, x.needed ? 'The table needs this one.' : null].filter(Boolean).join(' ');
      if (about) card.append(h('div', { class: 'ext-about' + (x.needed ? ' needed' : ''), text: about }));
      if (x.error) card.append(h('div', { class: 'ext-err', text: x.error }));
      if (x.enabled && x.controls.length) card.append(...controlBlocks(x));
      if (x.enabled && x.keys.length) {
        card.append(h('div', { class: 'ext-keys' }, 'Hotkeys: ', x.keys.map(([k, f]) => h('span', {}, h('span', { class: 'chip', text: k }), f + '   '))));
      }
      return card;
    }));
    show($('#ext-empty'), S.exts.length === 0);
    const on = S.exts.filter(x => x.enabled).length;
    $('#tab-ext-n').textContent = S.exts.length ? `${on}/${S.exts.length}` : '';
  }

  // ---- readmes. A table, and each of its extensions, can come with a readme: a Markdown file
  // its author wrote that says how it is used. A table can come from anyone, so the text never
  // becomes HTML: the back end reads it into pieces of a few known kinds, and what is drawn here
  // is those pieces, built with h() like everything else in this window. A kind this code
  // doesn't know is left out. A link is shown as its text and its address, and opens nothing.
  /** Show the readme of the table (`index` is null) or of one of its extensions (its place among them). */
  async function openReadme(index) {
    let out;
    try { out = await invoke('readme', { index: index == null ? null : index }); } catch (e) {
      showErrorDialog("Couldn't open readme", "CaelBit couldn't load this readme.", errText(e));
      return;
    }
    const pieces = out.problem ? [] : readmeBlocks(out.blocks);
    const shown = openModal({
      title: `Readme: ${neutralizeBidi(out.title)}`,
      wide: true,
      body: [
        h('p', { class: 'muted small readme-file', text: neutralizeBidi(out.file), title: 'The file this readme is in, as the table lists it' }),
        out.problem ? h('p', { class: 'readme-problem', text: neutralizeBidi(out.problem) })
          : pieces.length ? h('div', { class: 'readme' }, pieces)
            : h('p', { class: 'muted readme-empty', text: 'This readme has nothing in it.' }),
      ],
      buttons: [{ label: 'Close', kind: 'primary' }],
    });
    // The keyboard goes to the readme's own button. (A readme has nothing to type into, so the
    // keyboard would stay on the button that opened it, underneath: Enter or Space there would
    // open a second copy over the first.)
    $('button', shown.foot).focus();
  }

  const README_HEADINGS = ['h1', 'h2', 'h3', 'h4', 'h5', 'h6'];
  /** The pieces of a readme that stand by themselves, as elements. */
  function readmeBlocks(blocks) {
    return (Array.isArray(blocks) ? blocks : []).map(b => {
      switch (b && b.kind) {
        case 'heading': return h(README_HEADINGS[Math.min(6, Math.max(1, Number(b.level) || 1)) - 1], {}, readmeSpans(b.spans));
        case 'para': return h('p', {}, readmeSpans(b.spans));
        case 'code': return h('pre', {}, h('code', { text: String(b.text == null ? '' : b.text) }));
        // (a numbered list counts from the number its author gave it, which can be 0)
        case 'list': return h(b.ordered ? 'ol' : 'ul', { start: !b.ordered ? null : typeof b.start === 'number' && Number.isFinite(b.start) ? b.start : 1 },
          (Array.isArray(b.items) ? b.items : []).map(item => h('li', {}, readmeBlocks(item))));
        case 'quote': return h('blockquote', {}, readmeBlocks(b.blocks));
        case 'rule': return h('hr');
        default: return null;
      }
    }).filter(Boolean);
  }
  /** The pieces of a line of a readme, as text and elements. */
  function readmeSpans(spans) {
    return (Array.isArray(spans) ? spans : []).map(s => {
      switch (s && s.kind) {
        case 'text': return document.createTextNode(String(s.text == null ? '' : s.text));
        case 'strong': return h('strong', {}, readmeSpans(s.spans));
        case 'em': return h('em', {}, readmeSpans(s.spans));
        case 'code': return h('code', { text: String(s.text == null ? '' : s.text) });
        case 'break': return h('br');
        case 'link': return readmeLink(s);
        default: return null;
      }
    }).filter(Boolean);
  }
  /**
   * A link in a readme: its text, then the address it names, written out, and a button that
   * copies the address. CaelBit opens nothing: where a link leads is for its reader to see and
   * to decide about, in a browser of their own.
   */
  function readmeLink(s) {
    const address = String(s.address == null ? '' : s.address);
    const text = readmeSpans(s.spans);
    if (!address) return h('span', { class: 'rd-link' }, text);
    const copy = h('button', { class: 'rd-copy', type: 'button', text: 'Copy address', title: "CaelBit doesn't open links. Copy the address, then open it in your browser if you trust it." });
    copy.addEventListener('click', () => copyText(address, 'the address'));
    // (a link written as nothing but its address is shown once)
    const plain = Array.isArray(s.spans) && s.spans.length === 1 && s.spans[0].kind === 'text' && s.spans[0].text === address;
    return h('span', { class: 'rd-link' },
      plain || !text.length ? null : [h('span', { class: 'rd-link-text' }, text), ' '],
      h('span', { class: 'rd-addr', text: neutralizeBidi(address) }), ' ', copy);
  }

  /**
   * An extension's controls, as the blocks its card shows. A script can start sections
   * (ui_section): each is a block of its own under its title, holding the controls the script
   * added after it. What was added before the first section is a row without a title, which is
   * all there is for a script that has no sections.
   */
  function controlBlocks(x) {
    const blocks = [];
    let row = null;
    for (const c of x.controls) {
      if (c.kind === 'section') {
        row = h('div', { class: 'ext-controls' });
        blocks.push(h('div', { class: 'ext-section', 'data-section': c.id },
          c.label ? h('div', { class: 'ext-section-title', text: c.label }) : null, row));
        continue;
      }
      if (!row) {
        row = h('div', { class: 'ext-controls' });
        blocks.push(row);
      }
      row.append(renderControl(x, c));
    }
    return blocks;
  }

  function renderControl(x, c) {
    const run = async value => {
      try { await invoke('ext_invoke', { index: x.index, control: c.id, value }); } catch (e) { fail(e); }
      pollExts(true);
    };
    if (c.kind === 'button') {
      const b = h('button', { class: 'btn', text: c.label });
      b.addEventListener('click', () => run(null));
      return b;
    }
    if (c.kind === 'toggle') {
      const cb = h('input', { type: 'checkbox', checked: c.on, 'data-ctl': c.id });
      cb.addEventListener('change', () => run(cb.checked ? 'true' : 'false'));
      return h('label', { class: 'check' }, cb, c.label);
    }
    if (c.kind === 'number') {
      const inp = h('input', { type: 'text', value: c.value, spellcheck: 'false' });
      const set = h('button', { class: 'btn small', text: 'Set' });
      set.addEventListener('click', () => run(inp.value));
      inp.addEventListener('keydown', e => { if (e.key === 'Enter') run(inp.value); });
      return h('span', { class: 'ctl-num' }, h('span', { text: c.label }), inp, set);
    }
    if (c.kind === 'picker') {
      // the words the script gave, then a button that shows the choice and opens the list
      const btn = h('button', { class: 'btn pick-btn', type: 'button', 'aria-haspopup': 'listbox', 'aria-expanded': 'false' },
        h('span', { class: 'pick-text' }), h('span', { class: 'pick-arrow', text: '▾' }));
      setPickText(btn, c.text);
      btn.addEventListener('click', () => openPicker(x, c, btn));
      // (Enter still held down from picking a row repeats on the button: that isn't a new press)
      btn.addEventListener('keydown', e => { if (e.repeat && (e.key === 'Enter' || e.key === ' ')) e.preventDefault(); });
      return h('span', { class: 'ctl-pick', 'data-pick': c.id }, c.label ? h('span', { class: 'pick-label', text: c.label }) : null, btn);
    }
    return h('span', { class: 'ctl-label', 'data-label': c.id }, c.label + ': ', h('b', { text: c.text }));
  }

  // ---- pickers. A picker is a control a script adds with ui_picker: a button that shows the
  // current choice, and a list to search and choose from that opens under it. The rows come
  // from the script each time the list is opened. The window is given what each row shows (its
  // text and its note) and tells the back end the position of the row that was picked; what the
  // script gets back for that row (its key) never comes here.
  const PICK_ROW = 26; // how tall a row of the list is, in pixels
  const PICK_ROW_TWO = 44; // the same in a picker's list whose rows have a second line
  const PICK_MOST = 15; // how many rows the list shows at once, at most
  let pick = null; // the list that is open: { el, anchor, close }
  let pickAsked = 0; // goes up whenever a list is closed or is no longer wanted (see closePicker)

  /**
   * Close the picker's list, if one is open, without picking. Rows that are still on their way
   * from a script are no longer waited for either: their list won't open when they arrive.
   */
  function closePicker(refocus = false) {
    pickAsked++;
    if (pick) pick.close(refocus);
  }

  /** What a picker's button shows: the choice, or "Choose…" when there is none. */
  function setPickText(btn, text) {
    const chosen = text && text.trim() ? text : '';
    const t = $('.pick-text', btn);
    if (t.textContent !== (chosen || 'Choose…')) t.textContent = chosen || 'Choose…';
    btn.classList.toggle('unset', !chosen);
    // (a long name is cut off in the button: pointing at it shows all of it)
    if (chosen) btn.title = chosen; else btn.removeAttribute('title');
  }

  /** A picker's button was used: ask the script for the rows and show the list (a second click closes it). */
  async function openPicker(x, c, btn) {
    if (btn.dataset.busy) return; // its rows are on their way already
    const again = pick && pick.anchor === btn;
    closePicker();
    if (again) return;
    const asked = pickAsked;
    btn.dataset.busy = '1';
    let got;
    try {
      got = await invoke('ext_picker_rows', { index: x.index, control: c.id });
    } catch (e) {
      fail(e); // the Log has it too; nothing opens
      return;
    } finally {
      delete btn.dataset.busy;
    }
    // While the script made the rows, another picker may have been opened, the tab left, a dialog
    // shown or the card drawn again: then nobody is waiting for this list any more.
    if (asked !== pickAsked || !btn.isConnected || S.tab !== 'ext' || S.modalOpen) return;
    showPickerList(x, c, btn, got);
  }

  /**
   * Show a picker's list under its button (above it, when there is more room there).
   * `got` is the back end's answer: { list, rows: [[text, note], …], total }, and `off`, the
   * positions of the rows that can't be picked, when there are any. Those are greyed out: the
   * search finds them, so that their note can say why, but nothing marks or picks them.
   * Thousands of rows are fine: the rows that match are worked out from texts made ready once,
   * and only the rows in view are put in the page (the list's height is all that says how many
   * there are, so the scroll bar is right).
   */
  function showPickerList(x, c, btn, got) {
    const rows = got.rows;
    const more = got.more || null; // each row's second line, in a list where any row has one
    const rowTall = more ? PICK_ROW_TWO : PICK_ROW;
    const hay = rows.map((r, i) => (r[0] + '\n' + r[1] + '\n' + (more ? more[i] : '')).toLowerCase()); // what the search looks through
    let shown = null; // the positions in `rows` of the rows that match; null while all of them do
    let active = 0; // which of the rows that match is marked: a position among those, or -1 for none
    let drawn = null; // the range of rows in the page now
    const count = () => (shown ? shown.length : rows.length);
    const rowAt = i => (shown ? shown[i] : i);
    const off = new Set(got.off || []);
    const canPick = i => i >= 0 && i < count() && !off.has(rowAt(i));
    /** The nearest row that can be picked, from `i` on in the direction `by`, or else the other way (-1: none). */
    const nearest = (i, by) => {
      const from = Math.max(0, Math.min(count() - 1, i)), way = by < 0 ? -1 : 1;
      for (let k = from; k >= 0 && k < count(); k += way) if (canPick(k)) return k;
      for (let k = from; k >= 0 && k < count(); k -= way) if (canPick(k)) return k;
      return -1;
    };

    const search = h('input', { type: 'text', class: 'pick-search', spellcheck: 'false', autocomplete: 'off', placeholder: 'Type to narrow the list', 'aria-label': 'Search the list' });
    const countEl = h('div', { class: 'pick-count' });
    const cut = got.total > rows.length
      ? h('div', { class: 'pick-cut', text: `Only the first ${fmtInt(rows.length)} of ${fmtInt(got.total)} rows are in this list.` }) : null;
    const space = h('div', { class: 'pick-space' });
    const none = h('div', { class: 'pick-none hidden' });
    const list = h('div', { class: 'pick-list', role: 'listbox' }, space, none);
    const el = h('div', { class: 'pick-pop' + (more ? ' two' : '') }, search, countEl, cut, list);
    el.style.setProperty('--pick-row', rowTall + 'px');

    /** Put the rows that are in view (and a few around them) in the page. */
    const draw = force => {
      const n = count();
      const first = Math.max(0, Math.floor(list.scrollTop / rowTall) - 3);
      const last = Math.min(n, Math.ceil((list.scrollTop + list.clientHeight) / rowTall) + 3);
      if (!force && drawn && drawn[0] === first && drawn[1] === last) return;
      drawn = [first, last];
      const out = [];
      for (let i = first; i < last; i++) {
        const [text, note] = rows[rowAt(i)], line = more ? more[rowAt(i)] : '';
        const whole = note ? `${text}  (${note})` : text;
        const row = h('div', {
          class: 'pick-row' + (i === active ? ' active' : '') + (canPick(i) ? '' : ' off'), role: 'option', 'aria-selected': i === active ? 'true' : 'false',
          'aria-disabled': canPick(i) ? null : 'true',
          'data-i': i, 'data-row': rowAt(i), title: line ? whole + '\n' + line : text.length + note.length > 48 ? whole : null,
        }, h('span', { class: 't', text }), note ? h('span', { class: 'n', text: note }) : null, line ? h('span', { class: 'm', text: line }) : null);
        row.style.top = i * rowTall + 'px';
        out.push(row);
      }
      list.replaceChildren(space, none, ...out);
    };
    /** Mark another row, without drawing anything again (a click needs its row to stay in the page). */
    const mark = (i, intoView, by = 1) => {
      active = nearest(i, by);
      if (intoView && active >= 0) {
        const top = active * rowTall;
        if (top < list.scrollTop) list.scrollTop = top;
        else if (top + rowTall > list.scrollTop + list.clientHeight) list.scrollTop = top + rowTall - list.clientHeight;
        draw(false);
      }
      for (const r of $$('.pick-row', list)) {
        const on = Number(r.dataset.i) === active;
        if (r.classList.contains('active') !== on) {
          r.classList.toggle('active', on);
          r.setAttribute('aria-selected', on ? 'true' : 'false');
        }
      }
    };
    /** Keep the rows that have every word typed somewhere in their text, note or second line, in any order and any case. */
    const narrow = () => {
      const words = search.value.toLowerCase().split(/\s+/).filter(Boolean);
      if (!words.length) {
        shown = null;
      } else {
        shown = [];
        for (let i = 0; i < hay.length; i++) if (words.every(w => hay[i].includes(w))) shown.push(i);
      }
      const n = count();
      countEl.textContent = !rows.length ? 'This list is empty.'
        : !words.length ? `${fmtInt(n - off.size)} to choose from` + (off.size ? `, ${fmtInt(off.size)} greyed out` : '')
          : `${fmtInt(n)} of ${fmtInt(rows.length)} ${n === 1 ? 'matches' : 'match'}`;
      none.textContent = n || !rows.length ? '' : `Nothing matches "${search.value.trim()}".`;
      show(none, !n && rows.length > 0);
      space.style.height = n * rowTall + 'px';
      list.scrollTop = 0;
      active = nearest(0, 1); // the first match that can be picked is the one Enter picks
      draw(true);
    };

    const onDown = e => { if (!el.contains(e.target) && !btn.contains(e.target)) close(false); };
    const onScroll = e => { if (!el.contains(e.target)) close(false); }; // what is behind the list moved
    const onResize = () => close(false);
    const close = refocus => {
      if (!pick || pick.el !== el) return;
      pick = null;
      el.remove();
      document.removeEventListener('mousedown', onDown, true);
      document.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
      if (!btn.isConnected) return;
      btn.setAttribute('aria-expanded', 'false');
      if (refocus) btn.focus({ preventScroll: true });
    };
    /** Pick the row marked `i` among those that match: the list closes, and the script is told. */
    const choose = async i => {
      if (!canPick(i)) return;
      const row = rowAt(i);
      close(true);
      try {
        await invoke('ext_picker_pick', { index: x.index, control: c.id, list: got.list, row });
      } catch (e) {
        fail(e); // nothing was picked; the Log has it too
      }
      pollExts(true); // what the pickers show now
    };

    search.addEventListener('input', narrow);
    search.addEventListener('keydown', e => {
      const page = Math.max(1, Math.floor(list.clientHeight / rowTall) - 1);
      const move = by => { e.preventDefault(); mark(active + by, true, by); };
      if (e.key === 'ArrowDown') move(1);
      else if (e.key === 'ArrowUp') move(-1);
      else if (e.key === 'PageDown') move(page);
      else if (e.key === 'PageUp') move(-page);
      else if (e.key === 'Enter') {
        e.preventDefault();
        if (!e.repeat) choose(active); // (a held-down Enter that opened the list doesn't pick from it)
      } else if (e.key === 'Escape' || e.key === 'Tab') {
        e.preventDefault();
        e.stopPropagation();
        close(true);
      }
    });
    list.addEventListener('scroll', () => draw(false));
    // The row under the pointer is the one marked, but only once the pointer itself has moved.
    // (The browser also reports a "move" when the list appears or scrolls under a pointer that
    // is resting, at the place it was reported last. Taking those would let a resting pointer
    // undo what the arrow keys just did, so the first report only says where the pointer is.)
    let pointerAt = null;
    list.addEventListener('mousemove', e => {
      const at = e.clientX + ',' + e.clientY;
      const moved = pointerAt !== null && at !== pointerAt;
      pointerAt = at;
      const r = e.target.closest('.pick-row');
      if (moved && r && Number(r.dataset.i) !== active && canPick(Number(r.dataset.i))) mark(Number(r.dataset.i), false);
    });
    list.addEventListener('click', e => {
      const r = e.target.closest('.pick-row');
      if (r) choose(Number(r.dataset.i));
    });
    // a click inside the list leaves the keyboard in the search box, or puts it back there
    el.addEventListener('mousedown', e => {
      if (e.target === search) return;
      e.preventDefault();
      if (document.activeElement !== search) search.focus({ preventScroll: true });
    });

    // where it goes: under the button, or above it when there is too little room below; as tall
    // as its rows, up to PICK_MOST of them, or as many as fit in the window
    list.style.height = '0px'; // (until it has its height, so that no row is drawn that won't be in view)
    document.body.append(el);
    narrow(); // (says how many rows there are, so the line for that has its height)
    const edge = 8; // stay this far inside the window
    const b = btn.getBoundingClientRect();
    const rest = el.getBoundingClientRect().height; // everything but the rows
    const want = Math.max(2, Math.min(rows.length, PICK_MOST));
    const fits = room => Math.floor((room - rest) / rowTall);
    const below = fits(innerHeight - edge - b.bottom - 2), above = fits(b.top - 2 - edge);
    const up = below < Math.min(want, 6) && above > below;
    list.style.height = Math.max(2, Math.min(want, up ? above : below)) * rowTall + 'px';
    const r = el.getBoundingClientRect();
    el.style.left = Math.max(edge, Math.min(b.left, innerWidth - edge - r.width)) + 'px';
    el.style.top = Math.max(edge, up ? b.top - 2 - r.height : b.bottom + 2) + 'px';

    pick = { el, anchor: btn, close };
    btn.setAttribute('aria-expanded', 'true');
    document.addEventListener('mousedown', onDown, true);
    document.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onResize);

    // start at the row that is chosen now, if it is in the list, with a little of what is above it
    const chosen = $('.pick-text', btn).textContent;
    const at = btn.classList.contains('unset') ? -1 : rows.findIndex(row => row[0] === chosen);
    if (at > 0) {
      list.scrollTop = Math.max(0, (at - 2) * rowTall);
      active = nearest(at, 1);
    }
    draw(true); // now that the list has its height
    search.focus({ preventScroll: true });
  }

  async function removeExt(x) {
    const what = x.inside
      ? `Remove "${x.name}" from this table? Its script is inside the table's file, and is taken out of that file the next time you save.`
      : `Remove "${x.name}" from this table? The file itself is not deleted.`;
    const tok = S.stateToken;
    if (!(await confirmBox('Remove extension', what, 'Remove', true)) || S.stateToken !== tok) return;
    try { await invoke('ext_remove', { index: x.index }); await loadExts(); } catch (e) { fail(e); }
  }

  async function extEnable(x, on, quiet = false) {
    if (on && !S.consented.has(x.path)) {
      const tok = S.stateToken;
      const ok = await new Promise(resolve => {
        let r = false;
        openModal({
          title: 'Turn on this extension?',
          level: 'warning',
          body: [
            h('p', {}, 'File: ', h('span', { class: 'mono', text: neutralizeBidi(x.path) })),
            h('div', { class: 'warnbox', text: 'An extension can read and change the memory of the program you attach to — that is what it is for. It cannot open your files, use the internet, or start programs. Only turn on scripts from people you trust, because a bad script could still make a game crash or ruin a save.' }),
          ],
          buttons: [{ label: 'Cancel' }, { label: 'Turn on', kind: 'primary', onClick: () => { r = true; } }],
          onClose: () => resolve(r),
        });
      });
      if (!ok || S.stateToken !== tok) return;
      S.consented.add(x.path);
    }
    try {
      await invoke('ext_enable', { index: x.index, on });
      if (!quiet) toast(on ? `"${x.name}" is on.` : `"${x.name}" is off.`, 'ok');
    } catch (e) {
      fail(e);
    }
    await loadExts();
  }

  /**
   * Reload: read the script again and start it afresh. It has a call of its own, so that CaelBit
   * doesn't take it for the switch being turned off and on (which it remembers for the table).
   */
  async function extReload(x) {
    try { await invoke('ext_reload', { index: x.index }); } catch (e) { fail(e); }
    await loadExts();
  }

  let extBusy = false;
  async function pollExts(force) {
    if (extBusy || (!force && S.tab !== 'ext')) return;
    extBusy = true;
    try {
      const exts = await invoke('ext_state');
      const sig = extSig(exts);
      S.exts = exts;
      const focused = document.activeElement && $('#ext-list').contains(document.activeElement) && document.activeElement.tagName === 'INPUT' && document.activeElement.type === 'text';
      // (a picker's open list hangs on its button: the cards are drawn again once it is closed)
      if (sig !== S.extSig && !focused && !pick) renderExts();
      else {
        for (const x of exts) {
          const card = $(`.ext-card[data-index="${x.index}"]`);
          if (!card) continue;
          for (const c of x.controls) {
            if (c.kind === 'label') {
              const b = $(`[data-label="${c.id}"] b`, card);
              if (b && b.textContent !== c.text) b.textContent = c.text;
            } else if (c.kind === 'toggle') {
              const cb = $(`input[data-ctl="${c.id}"]`, card);
              if (cb && cb.checked !== c.on) cb.checked = c.on;
            } else if (c.kind === 'picker') {
              const btn = $(`[data-pick="${c.id}"] .pick-btn`, card);
              if (btn) setPickText(btn, c.text);
            }
          }
        }
      }
    } catch { /* ignore */ } finally { extBusy = false; }
  }

  async function extAdd() {
    try {
      const added = await invoke('ext_add');
      if (!added) return;
      await loadExts();
      pollStatus();
      switchTab('ext');
      toast('Added. Click "Turn on" to start it.', 'ok');
    } catch (e) {
      showErrorDialog("Couldn't add extension", "The selected extension script couldn't be added.", errText(e));
    }
  }

  // ------------------------------------------------------------------ log
  /** The number on the Log tab: the warnings and errors nobody has seen yet, together. It is yellow
   *  while there are only warnings and red once there is an error; the tab's hint says how many of each. */
  function showUnseen() {
    const { warn, error } = S.unseen;
    const n = $('#tab-log-n');
    n.textContent = warn + error ? String(warn + error) : '';
    n.classList.toggle('warn', !error);
    n.classList.toggle('error', error > 0);
    const hint = [warn && plural(warn, 'warning', 'warnings'), error && plural(error, 'error', 'errors')].filter(Boolean).join(', ');
    const tab = n.closest('.tab');
    if (hint) tab.title = hint; else tab.removeAttribute('title');
  }

  let logBusy = false;
  async function pollLog() {
    if (logBusy) return;
    logBusy = true;
    try {
      const lines = await invoke('log_since', { seq: S.logSeq });
      if (!lines.length) return;
      const list = $('#log-list');
      const atBottom = list.scrollTop + list.clientHeight >= list.scrollHeight - 8;
      const frag = document.createDocumentFragment();
      for (const l of lines) {
        S.logSeq = Math.max(S.logSeq, l.seq);
        const d = new Date(l.time_ms);
        const t = [d.getHours(), d.getMinutes(), d.getSeconds()].map(n => String(n).padStart(2, '0')).join(':');
        frag.append(h('div', { class: 'log-line ' + l.level }, h('span', { class: 't', text: t }), h('span', { class: 's', text: l.source, title: l.source }), h('span', { class: 'x', text: l.text })));
        if (l.level in S.unseen && S.tab !== 'log') S.unseen[l.level]++;
      }
      list.append(frag);
      while (list.children.length > 1000) list.firstChild.remove();
      if ($('#log-follow').checked && (atBottom || S.tab !== 'log')) list.scrollTop = list.scrollHeight;
      const last = lines[lines.length - 1];
      const st = $('#status-text');
      st.textContent = (last.source !== 'CaelBit' ? last.source + ': ' : '') + last.text;
      st.className = last.level === 'warn' || last.level === 'error' ? last.level : '';
      showUnseen();
    } catch { /* ignore */ } finally { logBusy = false; }
  }

  // ------------------------------------------------------------------ status polling
  let statusBusy = false;
  async function pollStatus() {
    if (statusBusy) return;
    statusBusy = true;
    try {
      // (with a dialog open, or a value being typed, Claude can't put another table in its place)
      const st = await invoke('status', { busy: S.modalOpen > 0 || S.editing != null });
      applyStatus(st);
    } catch { /* ignore */ } finally { statusBusy = false; }
  }

  function syncDocumentTitle() {
    const safeName = neutralizeBidi(S.tableName || 'Untitled table');
    const title = (S.dirty ? '● ' : '') + `CaelBit - ${safeName}` + (S.tableVersion ? ` · v${S.tableVersion}` : '');
    if (document.title !== title) document.title = title;
    invoke('window_set_title', { title }).catch(() => {});
  }

  function applyStatus(st) {
    S.job = st.job;
    const was = S.attached;
    S.attached = st.attached;
    if (JSON.stringify(was) !== JSON.stringify(st.attached)) {
      bumpStateToken();
      renderProc();
      if (was && !st.attached) {
        refreshTableValues();
      }
    }
    const version = st.table_version || null;
    let titleChanged = false;
    if (st.table_name !== S.tableName || version !== S.tableVersion) {
      S.tableName = st.table_name;
      S.tableVersion = version;
      titleChanged = true;
    }
    if (st.table_dirty !== S.dirty) {
      S.dirty = st.table_dirty;
      titleChanged = true;
    }
    if (titleChanged) {
      renderToolbar();
      syncDocumentTitle();
    }
    S.canUndo = !!st.scan_can_undo;
    if (!!st.pointer_dirty !== S.ptrDirty) { S.ptrDirty = !!st.pointer_dirty; show($('#ptr-unsaved'), S.ptrDirty); }
    if (was && !st.attached && S.tab === 'mem') memRender();

    const job = st.job;
    const running = job && job.running;
    const scanning = running && job.kind === 'scan';
    const ptrRunning = running && job.kind === 'pointer_scan';
    if (!scanning) {
      const before = S.scanCount;
      S.scanCount = st.scan_count;
      S.passes = st.scan_passes;
      if (before != null && st.scan_count == null) {
        S.res = { page: 0, total: 0, rows: [], sel: new Set(), anchor: null };
        renderResults();
      }
    }
    updateScanUi(scanning);
    setProgress($('#scan-progress'), scanning ? job : null);
    setProgress($('#ptr-progress'), ptrRunning ? job : null);
    show($('#btn-ptr-start'), !ptrRunning);
    show($('#btn-ptr-cancel'), ptrRunning);
    $('#btn-first').disabled = !!running;
    $('#btn-next').disabled = !!running;
    $('#btn-ptr-start').disabled = !!running;

    if (job && !job.running && job.seq !== S.jobSeq) {
      S.jobSeq = job.seq;
      onJobDone(job);
    }
    if (st.log_seq > S.logSeq) pollLog();
    // Claude changed something from outside the window: show it. Not under an open dialog or
    // while a value is being typed; then it is picked up on a later check.
    if (st.external_rev != null && st.external_rev !== S.extRev) {
      if (S.extRev == null) {
        S.extRev = st.external_rev; // the first status: nothing to catch up on
        S.opened = st.tables_opened;
      } else if (!S.modalOpen && S.editing == null) {
        const another = st.tables_opened !== S.opened; // it is another table, not a changed one
        S.extRev = st.external_rev;
        S.opened = st.tables_opened;
        reloadAfterOutsideChange(another);
      }
    }
  }

  async function reloadAfterOutsideChange(another) {
    bumpStateToken();
    if (another) {
      S.entrySel.clear();
      S.expanded.clear();
      await loadTable(true); // with every group folded, as when it is opened here
      await loadExts();
      toast(`Claude opened "${neutralizeBidi(S.table.name)}"${S.table.version ? `, version ${S.table.version}` : ''} (${plural(S.table.entries.length, 'entry', 'entries')})`, 'info', 7000);
    } else {
      await loadTable();
      await pollExts(true); // Claude may have turned one on or off
    }
    await loadResults();
    await loadPointers();
  }

  function onJobDone(job) {
    const what = job.kind === 'scan' ? 'Scan' : 'Pointer scan';
    if (job.error) {
      const cancelled = /cancel/i.test(job.error);
      const msg = cancelled ? `${what} cancelled.` : `${what} stopped: ${neutralizeBidi(job.error)}`;
      toast(msg, cancelled ? 'info' : 'error', 8000);
      announce(msg);
    } else {
      const msg = `${what} finished in ${fmtSecs(job.elapsed_ms)}: ${job.message || ''}`;
      $('#status-text').textContent = msg;
      $('#status-text').className = '';
      announce(msg);
    }
    if (job.kind === 'scan') {
      S.res.page = 0;
      S.res.rows = [];
      loadResults();
    } else {
      S.ptr.page = 0;
      loadPointers();
      if (!job.error) {
        switchTab('pointer');
        if (!S.ptrHintShown) {
          S.ptrHintShown = true;
          toast('Tip: click "Save results…" to keep these chains. Then you can filter them after restarting the game, even if you close CaelBit.', 'info', 9000);
        }
      }
    }
  }

  // ------------------------------------------------------------------ right-click menus
  // A menu is a list of items: { label, action, shortcut, checked, disabled, hint, danger, items } or '-'.
  // `items` makes a submenu. Disabled items show `hint` (why) as a tooltip.
  let ctx = null;

  function closeMenu() {
    if (!ctx) return;
    const c = ctx;
    ctx = null;
    clearTimeout(c.subTimer);
    c.layers.forEach(l => { l.el.remove(); });
    window.removeEventListener('keydown', c.onKey, true);
    document.removeEventListener('mousedown', c.onDown, true);
    document.removeEventListener('scroll', c.onScroll, true);
    window.removeEventListener('blur', closeMenu);
    window.removeEventListener('resize', closeMenu);
  }

  function openMenu(x, y, items, title) {
    closeMenu();
    const c = { layers: [], subTimer: null };
    ctx = c;

    const build = (list, level, anchor) => {
      while (c.layers.length > level) c.layers.pop().el.remove();
      const el = h('div', { class: 'ctx-menu', role: 'menu' });
      if (title && level === 0) el.append(h('div', { class: 'ctx-head', text: title }));
      const layer = { el, items: [], active: -1, level };
      for (const it of list) {
        if (!it) continue;
        if (it === '-') {
          const last = el.lastElementChild;
          if (last && last.classList.contains('ctx-item')) el.append(h('div', { class: 'ctx-sep' }));
          continue;
        }
        const disabled = !!it.disabled;
        const row = h('div', {
          class: 'ctx-item' + (disabled ? ' disabled' : '') + (it.danger ? ' danger' : ''),
          role: 'menuitem',
          'aria-disabled': disabled ? 'true' : null,
          title: disabled ? (it.hint || null) : (it.title || null),
        },
        h('span', { class: 'ck', text: it.checked ? '✓' : '' }),
        h('span', { class: 'lb', text: it.label }),
        h('span', { class: 'sc', text: it.shortcut || '' }),
        h('span', { class: 'sub', text: it.items ? '▸' : '' }));
        const idx = layer.items.length;
        layer.items.push({ it, row, disabled });
        row.addEventListener('mouseenter', () => setActive(layer, idx, true));
        row.addEventListener('mousedown', e => e.preventDefault());
        row.addEventListener('click', e => { e.stopPropagation(); activate(layer, idx); });
        el.append(row);
      }
      while (el.lastElementChild && el.lastElementChild.classList.contains('ctx-sep')) el.lastElementChild.remove();
      document.body.append(el);
      c.layers.push(layer);
      const r = el.getBoundingClientRect();
      let left = x, top = y;
      if (anchor) {
        const a = anchor.getBoundingClientRect();
        left = a.right - 3;
        top = a.top - 5;
        if (left + r.width > innerWidth - 4) left = a.left - r.width + 3;
      }
      if (left + r.width > innerWidth - 4) left = innerWidth - r.width - 4;
      if (top + r.height > innerHeight - 4) top = innerHeight - r.height - 4;
      el.style.left = Math.max(4, left) + 'px';
      el.style.top = Math.max(4, top) + 'px';
      return layer;
    };

    const setActive = (layer, idx, fromMouse) => {
      if (layer.active >= 0 && layer.items[layer.active]) layer.items[layer.active].row.classList.remove('active');
      layer.active = idx;
      const cur = layer.items[idx];
      if (!cur) return;
      cur.row.classList.add('active');
      if (!fromMouse) cur.row.scrollIntoView({ block: 'nearest' });
      clearTimeout(c.subTimer);
      // leaving an item closes the submenus opened from other items
      if (c.layers.length > layer.level + 1 && c.layers[layer.level + 1].from !== idx) {
        while (c.layers.length > layer.level + 1) c.layers.pop().el.remove();
      }
      if (fromMouse && cur.it.items && !cur.disabled) c.subTimer = setTimeout(() => openSub(layer, idx, false), 120);
    };

    const openSub = (layer, idx, focusFirst) => {
      if (!ctx || ctx !== c) return;
      const cur = layer.items[idx];
      if (!cur || !cur.it.items) return;
      if (c.layers.length > layer.level + 1 && c.layers[layer.level + 1].from === idx) {
        if (focusFirst) moveActive(c.layers[layer.level + 1], 1, true);
        return;
      }
      const sub = build(cur.it.items, layer.level + 1, cur.row);
      sub.from = idx;
      if (focusFirst) moveActive(sub, 1, true);
    };

    const moveActive = (layer, dir, fromStart) => {
      const n = layer.items.length;
      if (!n) return;
      let i = fromStart ? (dir > 0 ? -1 : n) : layer.active;
      for (let step = 0; step < n; step++) {
        i = (i + dir + n) % n;
        if (!layer.items[i].disabled) { setActive(layer, i, false); return; }
      }
    };

    const activate = async (layer, idx) => {
      const cur = layer.items[idx];
      if (!cur || cur.disabled) return;
      if (cur.it.items) { openSub(layer, idx, true); return; }
      closeMenu();
      try { await cur.it.action(); } catch (e) { fail(e); }
    };

    c.onKey = e => {
      const layer = c.layers[c.layers.length - 1];
      const handled = () => { e.preventDefault(); e.stopPropagation(); };
      switch (e.key) {
        case 'ArrowDown': handled(); moveActive(layer, 1, layer.active < 0); break;
        case 'ArrowUp': handled(); moveActive(layer, -1, layer.active < 0); break;
        case 'Home': handled(); moveActive(layer, 1, true); break;
        case 'End': handled(); moveActive(layer, -1, true); break;
        case 'ArrowRight': handled(); if (layer.active >= 0) openSub(layer, layer.active, true); break;
        case 'ArrowLeft':
          handled();
          if (c.layers.length > 1) c.layers.pop().el.remove();
          break;
        case 'Enter':
        case ' ':
          handled();
          if (layer.active >= 0) activate(layer, layer.active);
          break;
        case 'Escape':
          handled();
          if (c.layers.length > 1) c.layers.pop().el.remove(); else closeMenu();
          break;
        case 'Shift': case 'Control': case 'Alt': case 'Meta':
          break;
        default:
          closeMenu();
      }
    };
    const inside = t => c.layers.some(l => l.el.contains(t));
    c.onDown = e => { if (!inside(e.target)) closeMenu(); };
    c.onScroll = e => { if (!inside(e.target)) closeMenu(); }; // scrolling a long menu itself is fine

    build(items, 0, null);
    window.addEventListener('keydown', c.onKey, true);
    document.addEventListener('mousedown', c.onDown, true);
    document.addEventListener('scroll', c.onScroll, true);
    window.addEventListener('blur', closeMenu);
    window.addEventListener('resize', closeMenu);
  }

  // ---- shared actions used by the menus
  async function copyText(text, what) {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      const ta = h('textarea', { value: text });
      document.body.append(ta);
      ta.select();
      document.execCommand('copy');
      ta.remove();
    }
    toast(`Copied ${what}.`, 'ok', 2000);
  }

  /** A small window asking for one line of text. `help` adds a line of explanation under the box. */
  /** Ask for a text. The answer is null for Cancel, and for an empty text unless `empty` says that
   *  it is an answer too. */
  function promptBox({ title, label, value = '', placeholder = '', okLabel = 'OK', help = '', empty = false }) {
    return new Promise(resolve => {
      let result = null;
      const inp = h('input', { type: 'text', value, placeholder, spellcheck: 'false' });
      const m = openModal({
        title,
        body: [h('p', { text: label }), inp, help ? h('p', { class: 'help', text: help }) : null],
        buttons: [{ label: 'Cancel' }, { label: okLabel, kind: 'primary', onClick: () => { result = inp.value.trim(); } }],
        onClose: () => resolve(result || (empty ? result : null)),
      });
      inp.addEventListener('keydown', e => {
        if (e.key === 'Enter') {
          // stop here: once the dialog is gone, Enter would also reach the table's shortcut
          e.preventDefault();
          e.stopPropagation();
          result = inp.value.trim();
          m.close();
        }
      });
      setTimeout(() => inp.select(), 0);
    });
  }

  const chainExpr = (address, offsets) => (offsets || []).reduce((acc, o) => {
    const t = stripHex(o).toUpperCase();
    return t.startsWith('-') ? `[${acc}]-${t.slice(1)}` : `[${acc}]+${t}`;
  }, address);
  const entryByteLen = e => ({ u8: 1, i8: 1, u16: 2, i16: 2, u32: 4, i32: 4, f32: 4, u64: 8, i64: 8, f64: 8 }[e.type] || e.length || 16);

  async function patchEntries(ids, patch) {
    try {
      await invoke('entries_patch', { ids, patch });
      await loadTable();
      pollStatus();
    } catch (e) { fail(e); }
  }

  /**
   * Give one level of the groups another place: everything in the group `from` (the groups inside
   * it included) gets `toParts` where the path of `from` was. Renaming a group changes its last
   * part; ungrouping takes that part away, so what was directly in the group moves up one level.
   * `renamed`: the group still exists under its new name, so it stays folded if it was.
   */
  async function moveGroup(from, toParts, renamed) {
    const skip = groupParts(from).length;
    const moved = path => groupKey([...toParts, ...groupParts(path).slice(skip)]);
    const byGroup = new Map(); // new group name -> the entries that get it
    for (const e of S.table.entries) {
      const path = groupPath(e.entry.group);
      if (!inGroup(path, from)) continue;
      const to = moved(path);
      if (!byGroup.has(to)) byGroup.set(to, []);
      byGroup.get(to).push(e.id);
    }
    try {
      for (const [group, ids] of byGroup) await invoke('entries_patch', { ids, patch: { group } });
      // folded groups keep their state under their new paths
      const folded = new Set();
      for (const g of S.collapsed) {
        if (!inGroup(g, from)) folded.add(g);
        else if (g !== from || renamed) folded.add(moved(g));
      }
      folded.delete('');
      S.collapsed = folded;
    } catch (e) { fail(e); }
    await loadTable();
    pollStatus();
  }

  async function restoreEntries(ids) {
    const problems = [];
    for (const id of ids) {
      try {
        const w = await invoke('entry_restore', { id });
        if (w) problems.push(w);
      } catch (e) { problems.push(errText(e)); }
    }
    if (problems.length) toast(problems.join('\n'), 'error', 9000);
    else toast(ids.length > 1 ? `Restored ${ids.length} entries.` : 'Restored the previous value.', 'ok', 2500);
    refreshTableValues();
  }

  /** Freeze or unfreeze entries. Gives the ones it did, or none when not all of it worked (a
   *  notice says what didn't). Entries that can't be read are left out of a freeze. */
  async function freezeEntries(all, on) {
    if (on && !S.attached) { toast('Choose a program first.'); return []; }
    const ids = on ? withoutGone(all) : all;
    let done = [];
    try {
      const warning = ids.length ? await invoke('entries_freeze', { ids, on }) : null;
      if (warning) toast(warning, 'error', 9000);
      else done = ids;
      if (on) sayLeftAlone(all);
    } catch (e) { fail(e); }
    refreshTableValues();
    return done;
  }

  async function duplicateEntries(ids) {
    try {
      const newIds = await invoke('entries_duplicate', { ids });
      S.entrySel = new Set(newIds);
      await loadTable();
      pollStatus();
    } catch (e) { fail(e); }
  }

  async function copyRowAction(id, k, action) {
    try {
      const newId = await invoke('entry_copy_action', { id, k, action });
      if (newId != null) S.entrySel = new Set([newId]);
      await loadTable();
      pollStatus();
      toast({ make_main: 'Values are now read from that copy.', split: 'The copy is a separate entry now.', remove: 'Copy removed.' }[action] || 'Done.', 'ok', 3000);
    } catch (e) { fail(e); }
  }

  async function changeResultValues(addrs) {
    if (!S.attached) { toast('Choose a program first.'); return; }
    const text = await promptBox({
      title: 'Change value',
      label: addrs.length > 1 ? `New value for ${addrs.length} addresses (written straight into the game):` : 'New value (written straight into the game):',
      placeholder: 'new value',
      okLabel: 'Change',
    });
    if (text == null) return;
    try {
      const res = await invoke('write_addresses', { addrs, value_type: S.scanVt, text });
      afterWrite(res, addrs.length > 1 ? `Changed ${addrs.length} addresses.` : 'Changed.');
      loadResults();
    } catch (e) { fail(e); }
  }

  function startPointerFor(addr, vt) {
    $('#ptr-target').value = hexA(addr);
    $('#ptr-vtype').value = isNumeric(vt) ? vt : 'u32';
    switchTab('pointer');
    $('#ptr-target').focus();
  }

  function toggleExpanded(id) {
    S.expanded.has(id) ? S.expanded.delete(id) : S.expanded.add(id);
    renderTable();
    refreshTableValues();
  }

  /** Fold or unfold every group, at every level. */
  function setAllGroups(collapsed) {
    S.collapsed = collapsed ? new Set(groupNames()) : new Set();
    foldChanged();
  }

  function selectAllEntries() {
    S.entrySel = new Set(visibleEntryIds());
    updateEntrySel();
  }

  /** Ask for the multiplier of these entries (numbers), and give it to all of them. */
  async function changeMultiplier(items) {
    const all = new Set(items.map(e => String(e.entry.multiplier ?? '')));
    const same = all.size === 1;
    const now = same ? [...all][0] : '';
    const text = await promptBox({
      title: 'Multiplier',
      label: items.length > 1 ? `How many times larger the game keeps these ${items.length} values than it shows them:` : `How many times larger the game keeps "${items[0].entry.name}" than it shows it:`,
      value: now,
      placeholder: same ? 'none' : 'they have different ones',
      help: "For a game that keeps 500 as 50000000: with 100000, the table shows and takes 500. The step, the hotkeys and the names for values are the game's numbers then too. Ones you typed before aren't converted. "
        + (same ? 'Leave the box empty for no multiplier.' : 'Type 1 for no multiplier.'),
      empty: true,
    });
    if (text != null && text !== now) patchEntries(items.map(e => e.id), { multiplier: text });
  }

  // ---- menu contents
  function entryMenuItems(ids) {
    const items = S.table.entries.filter(e => ids.includes(e.id));
    const n = items.length;
    const one = n === 1 ? items[0] : null;
    const att = !!S.attached;
    const noProg = 'Choose a program first';
    const frozen = allFrozen(ids);
    const gone = att && !withoutGone(ids).length; // (nothing here to change or to freeze)
    const goneHint = n > 1 ? NONE_READ : `It ${CANT_BE_READ}`;
    const types = new Set(items.map(e => e.entry.type));
    const allInts = items.every(e => isInt(e.entry.type));
    const allHex = allInts && items.every(e => e.entry.hex);
    const allNumbers = items.every(e => isNumeric(e.entry.type));
    const multipliers = new Set(items.map(e => e.entry.multiplier ?? null));
    const anyMultiplied = multipliers.size > 1 || !multipliers.has(null);
    const groups = groupNames(); // whole paths, the groups other groups are in included
    const cur = new Set(items.map(e => groupPath(e.entry.group)));
    const copies = one ? (one.entry.copies || []) : [];
    const v = one ? S.vals.get(one.id) : null;
    const addr = v && v.addr != null ? v.addr : null;
    const sameType = types.size === 1 && new Set(items.map(e => entryByteLen(e.entry))).size === 1;
    const exprOf = e => e.pattern ? `pattern ${e.pattern.bytes}${e.pattern.module ? ' in ' + e.pattern.module : ''}` : chainExpr(e.address || '', e.offsets);
    const valsOf = () => items.map(e => { const x = S.vals.get(e.id); return x && x.value != null ? x.value : ''; });
    const addrsOf = () => items.map(e => { const x = S.vals.get(e.id); return x && x.addr != null ? hexA(x.addr) : ''; });
    return [
      { label: n > 1 ? `Set value for ${n} entries…` : 'Set value…', shortcut: 'Enter', disabled: !att || gone, hint: gone ? goneHint : noProg, action: () => openSetValueDialog(ids) },
      { label: frozen ? 'Unfreeze' : 'Freeze', shortcut: 'Space', disabled: (!att || gone) && !frozen, hint: gone ? goneHint : noProg, action: () => freezeEntries(ids, !frozen) },
      (() => {
        const ways = new Set(items.map(e => freezeWay(e.entry)));
        return {
          label: 'When frozen', disabled: !allNumbers, hint: 'Only numbers can be frozen one way: text is neither higher nor lower',
          items: FREEZE_WAYS.map(([key, label, about]) => ({ label, title: about, checked: ways.size === 1 && ways.has(key), action: () => patchEntries(ids, { freeze: key }) })),
        };
      })(),
      (() => {
        const can = items.filter(e => { const x = S.vals.get(e.id); return x && x.restorable && !x.error; }).map(e => e.id);
        return { label: n > 1 ? 'Restore previous values' : 'Restore previous value', disabled: !att || !can.length, hint: !att ? noProg : gone ? goneHint : "CaelBit hasn't changed this since attaching", title: 'Put back what was there before the last change CaelBit made', action: () => restoreEntries(can) };
      })(),
      { label: 'Browse memory here', disabled: !one || addr == null, hint: !one ? 'Select just one entry' : "The address can't be read right now", action: () => openMemory(addr, one.entry.type) },
      '-',
      { label: 'Edit…', shortcut: 'F2', disabled: !one, hint: 'Select just one entry to edit it', action: () => openEntryEditor(one) },
      { label: n > 1 ? `Duplicate ${n} entries` : 'Duplicate', action: () => duplicateEntries(ids) },
      { label: 'Value type', items: VTYPES.map(([k, l]) => ({ label: l, checked: types.size === 1 && types.has(k), action: () => patchEntries(ids, { value_type: k }) })) },
      { label: 'Show as hex', checked: allHex, disabled: !allInts || anyMultiplied, hint: anyMultiplied ? "An entry with a multiplier can't be shown as hex" : 'Only whole numbers can be shown in hex', title: 'Values you type for these entries are then read as hex too', action: () => patchEntries(ids, { hex: !allHex }) },
      { label: 'Multiplier…', checked: !multipliers.has(null), disabled: !allNumbers, hint: 'Only numbers can have a multiplier', title: 'For a game that keeps its numbers a fixed number of times larger than it shows them', action: () => changeMultiplier(items) },
      { label: 'Group', items: [
        ...groups.map(g => ({ label: g, checked: cur.size === 1 && cur.has(g), action: () => patchEntries(ids, { group: g }) })),
        groups.length ? '-' : null,
        { label: 'New group…', action: async () => {
          const g = await promptBox({ title: 'New group', label: n > 1 ? `Name of the group for these ${n} entries:` : 'Name of the group:', placeholder: 'e.g. Camp resources', help: GROUP_PATH_HELP });
          if (g) patchEntries(ids, { group: g });
        } },
        { label: 'Remove from group', disabled: !items.some(e => e.entry.group), hint: 'Not in a group', action: () => patchEntries(ids, { group: '' }) },
      ] },
      '-',
      n >= 2 ? { label: 'Link as copies', disabled: !sameType || multipliers.size > 1, hint: sameType ? 'Only entries with the same multiplier can be linked' : 'Only entries of the same value type can be linked', title: 'One entry that writes to all of them at once', action: linkOrUnlink } : null,
      copies.length ? { label: S.expanded.has(one.id) ? 'Hide copies' : 'Show copies', action: () => toggleExpanded(one.id) } : null,
      copies.length ? { label: 'Unlink copies', action: linkOrUnlink } : null,
      '-',
      { label: 'Pointer scan for this address…', disabled: !one || !att || addr == null, hint: !one ? 'Select just one entry' : !att ? noProg : "The address can't be read right now", action: () => startPointerFor(addr, one.entry.type) },
      { label: 'Copy', items: one ? [
        { label: 'Address', disabled: addr == null, hint: "The address can't be read right now", action: () => copyText(hexA(addr), 'the address') },
        { label: 'Address as written', title: exprOf(one.entry), action: () => copyText(exprOf(one.entry), 'the address') },
        { label: 'Value', disabled: !v || v.value == null, hint: "The value can't be read right now", action: () => copyText(v.value, 'the value') },
        { label: 'Name', action: () => copyText(one.entry.name, 'the name') },
      ] : [
        { label: 'Addresses', action: () => copyText(addrsOf().join('\n'), `${n} addresses`) },
        { label: 'Values', action: () => copyText(valsOf().join('\n'), `${n} values`) },
        { label: 'Names', action: () => copyText(items.map(e => e.entry.name).join('\n'), `${n} names`) },
      ] },
      '-',
      { label: 'Move up', disabled: !one, hint: 'Select just one entry', action: () => moveSelected(-1) },
      { label: 'Move down', disabled: !one, hint: 'Select just one entry', action: () => moveSelected(1) },
      { label: n > 1 ? `Delete ${n} entries` : 'Delete', shortcut: 'Del', danger: true, action: deleteSelectedEntries },
    ];
  }

  /** The menu of a group heading. `g` is the group's whole path; everything acts on all that is inside it. */
  function groupMenuItems(g) {
    const ids = idsInGroup(g);
    const att = !!S.attached, frozen = allFrozen(ids);
    const gone = att && !withoutGone(ids).length;
    const hint = gone ? NONE_READ : 'Choose a program first';
    const collapsed = S.collapsed.has(g);
    const parts = groupParts(g);
    const own = parts[parts.length - 1]; // the name of this level
    const above = parts.slice(0, -1); // the groups it is inside
    return [
      { label: 'Select all in group', action: () => {
        // unfold it, and the groups inside it, so that everything selected can be seen
        for (const c of [...S.collapsed]) if (inGroup(c, g)) S.collapsed.delete(c);
        S.entrySel = new Set(ids);
        foldChanged();
      } },
      { label: frozen ? 'Unfreeze all in group' : 'Freeze all in group', disabled: (!att || gone) && !frozen, hint, action: () => setGroupFrozen(g, !frozen) },
      { label: 'Set value for all in group…', disabled: !att || gone, hint, action: () => openSetValueDialog(ids) },
      '-',
      { label: 'Rename group…', action: async () => {
        const name = await promptBox({ title: 'Rename group', label: 'New name for the group:', value: own, help: GROUP_PATH_HELP });
        const to = groupParts(name); // more than one part puts the group inside another one
        if (!to.length || groupKey(to) === own) return;
        moveGroup(g, [...above, ...to], true);
      } },
      { label: 'Ungroup (keep the entries)', action: () => moveGroup(g, above, false) },
      '-',
      { label: collapsed ? 'Expand' : 'Collapse', action: () => toggleFold(g) },
      { label: 'Collapse all groups', action: () => setAllGroups(true) },
      { label: 'Expand all groups', action: () => setAllGroups(false) },
    ];
  }

  function copyRowMenuItems(id, k) {
    const item = S.table.entries.find(e => e.id === id);
    if (!item) return [];
    const expr = (item.entry.copies || [])[k];
    const pv = S.vals.get(id);
    const cv = pv && pv.copies ? pv.copies[k] : null;
    return [
      { label: 'Copy address', action: () => copyText(cv && cv.addr != null ? hexA(cv.addr) : expr, 'the address') },
      { label: 'Copy value', disabled: !cv || cv.value == null, hint: "The value can't be read right now", action: () => copyText(cv.value, 'the value') },
      { label: 'Browse memory here', disabled: !cv || cv.addr == null, hint: "The address can't be read right now", action: () => openMemory(cv.addr, item.entry.type) },
      '-',
      { label: 'Make this the main copy', title: 'The value shown (and frozen) is read from the main copy', disabled: !!item.entry.pattern, hint: 'The main place is found with a byte pattern, so it stays the main one', action: () => copyRowAction(id, k, 'make_main') },
      { label: 'Split off as its own entry', action: () => copyRowAction(id, k, 'split') },
      { label: 'Remove this copy', danger: true, action: () => copyRowAction(id, k, 'remove') },
    ];
  }

  function tableBackgroundItems() {
    const has = !!(S.table && S.table.entries.length);
    const groups = groupNames().length > 0;
    return [
      { label: 'Add address manually…', action: () => openEntryEditor(null) },
      { label: 'Select all', shortcut: 'Ctrl+A', disabled: !has, hint: 'The table is empty', action: selectAllEntries },
      '-',
      { label: 'Collapse all groups', disabled: !groups, hint: 'No groups yet', action: () => setAllGroups(true) },
      { label: 'Expand all groups', disabled: !groups, hint: 'No groups yet', action: () => setAllGroups(false) },
      '-',
      { label: 'Readme', disabled: !(S.table && S.table.readme), hint: 'This table has no readme', action: () => openReadme(null) },
    ];
  }

  function resultMenuItems(addrs) {
    const n = addrs.length;
    const rows = S.res.rows.filter(r => addrs.includes(r.addr));
    return [
      { label: n > 1 ? `Add ${n} to table` : 'Add to table', shortcut: n === 1 ? 'Double-click' : '', action: () => addResultsToTable(addrs) },
      { label: 'Add as copies (one entry)', disabled: n < 2, hint: 'Select two or more results that hold the same value', action: () => addResultsAsCopies(addrs) },
      { label: n > 1 ? `Change value of ${n} addresses…` : 'Change value…', disabled: !S.attached, hint: 'Choose a program first', action: () => changeResultValues(addrs) },
      { label: 'Pointer scan for this address…', disabled: n !== 1, hint: 'Select just one result', action: () => startPointerFor(addrs[0], S.scanVt) },
      { label: 'Browse memory here', disabled: n !== 1, hint: 'Select just one result', action: () => openMemory(addrs[0], S.scanVt) },
      '-',
      { label: 'Copy', items: [
        { label: n > 1 ? 'Addresses' : 'Address', action: () => copyText(addrs.map(hexA).join('\n'), n > 1 ? `${n} addresses` : 'the address') },
        { label: n > 1 ? 'Values' : 'Value', action: () => copyText(rows.map(r => r.value ?? '').join('\n'), n > 1 ? `${n} values` : 'the value') },
        { label: 'Address and value', action: () => copyText(rows.map(r => `${hexA(r.addr)}\t${r.value ?? ''}`).join('\n'), n > 1 ? `${n} rows` : 'the row') },
      ] },
      '-',
      { label: 'Select all on this page', action: () => { S.res.rows.forEach(r => { S.res.sel.add(r.addr); }); updateResultSel(); } },
    ];
  }

  function pointerMenuItems(row) {
    const expr = chainExpr(row.base, row.offsets);
    return [
      { label: 'Add to table', action: () => addPointerToTable(row.index, S.ptrTarget) },
      { label: 'Browse memory where it points', disabled: row.points_to == null, hint: "It can't be followed right now", action: () => openMemory(row.points_to, S.ptrVt) },
      '-',
      { label: 'Copy', items: [
        { label: 'Address as written', title: expr, action: () => copyText(expr, 'the address') },
        { label: 'Where it points now', disabled: row.points_to == null, hint: "It can't be followed right now", action: () => copyText(hexA(row.points_to), 'the address') },
        { label: 'Starting point', action: () => copyText(row.base, 'the starting point') },
      ] },
    ];
  }

  function logMenuItems(line) {
    const sel = String(window.getSelection() || '').trim();
    const text = l => $$('span', l).map(x => x.textContent).join('  ');
    return [
      sel ? { label: 'Copy selected text', action: () => copyText(sel, 'the selected text') } : null,
      line ? { label: 'Copy this line', action: () => copyText(text(line), 'the line') } : null,
      { label: 'Copy all lines', disabled: !$$('.log-line').length, hint: 'The log is empty', action: () => copyText($$('.log-line').map(text).join('\n'), 'the log') },
      '-',
      { label: 'Clear view', action: () => $('#log-list').replaceChildren() },
    ];
  }

  function extMenuItems(x) {
    return [
      { label: x.enabled ? 'Turn off' : 'Turn on', action: () => extEnable(x, !x.enabled) },
      { label: 'Reload', disabled: !x.enabled, hint: 'Turn it on first', action: () => extReload(x) },
      { label: 'Readme', disabled: !x.readme, hint: 'This extension has no readme', action: () => openReadme(x.index) },
      { label: 'Copy file path', action: () => copyText(x.path, 'the path') },
      '-',
      { label: 'Remove from table', danger: true, action: () => removeExt(x) },
    ];
  }

  // ---- where menus open
  function onEntryContext(e) {
    const copyRow = e.target.closest('tr.copy-row');
    const gr = e.target.closest('tr.group');
    const tr = e.target.closest('tr[data-id]');
    if (!copyRow && !gr && !tr) return; // the table background menu takes it
    e.preventDefault();
    S.lastArea = 'table';
    if (copyRow) {
      const k = Number(copyRow.dataset.k);
      openMenu(e.clientX, e.clientY, copyRowMenuItems(Number(copyRow.dataset.parent), k), `Copy ${k + 1}`);
      return;
    }
    if (gr) { openMenu(e.clientX, e.clientY, groupMenuItems(gr.dataset.group), `Group: ${gr.dataset.group}`); return; }
    const id = Number(tr.dataset.id);
    if (!S.entrySel.has(id)) {
      S.entrySel = new Set([id]);
      S.entryAnchor = id;
      updateEntrySel();
    }
    openEntryMenuAt(e.clientX, e.clientY);
  }

  function openEntryMenuAt(x, y) {
    const ids = [...S.entrySel];
    const first = S.table.entries.find(it => it.id === ids[0]);
    openMenu(x, y, entryMenuItems(ids), ids.length > 1 ? `${ids.length} entries` : (first ? first.entry.name : ''));
  }

  function onResultContext(e) {
    const tr = e.target.closest('tr[data-addr]');
    if (!tr) return;
    e.preventDefault();
    S.lastArea = 'results';
    const addr = Number(tr.dataset.addr);
    if (!S.res.sel.has(addr)) {
      S.res.sel = new Set([addr]);
      S.res.anchor = addr;
      updateResultSel();
    }
    openResultMenuAt(e.clientX, e.clientY);
  }

  function openResultMenuAt(x, y) {
    const addrs = S.res.rows.map(r => r.addr).filter(a => S.res.sel.has(a));
    if (!addrs.length) return;
    openMenu(x, y, resultMenuItems(addrs), addrs.length > 1 ? `${addrs.length} results` : hexA(addrs[0]));
  }

  /** Shift+F10 or the Menu key: the menu for the selected rows, next to the first one. */
  function openMenuForSelection() {
    if (S.tab === 'mem') { memMenuAtSel(); return; }
    const tableFirst = S.lastArea === 'table' || !S.res.sel.size;
    if (tableFirst && S.tab === 'table' && S.entrySel.size) {
      const tr = $$('#entry-table tbody tr[data-id]').find(t => S.entrySel.has(Number(t.dataset.id)));
      const r = tr ? tr.getBoundingClientRect() : { left: innerWidth / 2, bottom: innerHeight / 2 };
      openEntryMenuAt(r.left + 30, r.bottom - 2);
    } else if (S.res.sel.size) {
      const tr = $$('#res-table tbody tr[data-addr]').find(t => S.res.sel.has(Number(t.dataset.addr)));
      const r = tr ? tr.getBoundingClientRect() : { left: 40, bottom: innerHeight / 2 };
      openResultMenuAt(r.left + 30, r.bottom - 2);
    }
  }

  // ------------------------------------------------------------------ tabs
  const TAB_NAMES = {
    table: 'Table',
    ext: 'Extensions',
    pointer: 'Pointer scan',
    mem: 'Memory',
    log: 'Log',
  };

  function switchTab(name, { focusTab = false, quiet = false } = {}) {
    closePicker();
    S.tab = name;
    for (const t of $$('.tab')) {
      const active = t.dataset.tab === name;
      t.classList.toggle('active', active);
      t.setAttribute('aria-selected', String(active));
      t.setAttribute('tabindex', active ? '0' : '-1');
      if (active && focusTab) t.focus();
    }
    for (const b of $$('.tab-body')) show(b, b.id === 'tab-' + name);
    if (!quiet && TAB_NAMES[name]) announce(`${TAB_NAMES[name]} tab`);
    if (name === 'log') {
      S.unseen = { warn: 0, error: 0 };
      showUnseen();
      const list = $('#log-list');
      list.scrollTop = list.scrollHeight;
    }
    if (name === 'ext') pollExts(true);
    if (name === 'pointer') loadPointers();
    if (name === 'table') refreshTableValues();
    if (name === 'mem') memShow();
  }

  function refreshValuesWithSpin() {
    refreshTableValues();
    window.CaelUI?.spinIconButton($('#btn-entry-refresh'));
  }

  function openToolbarMenu(kind, anchorId, focusFirst = true) {
    if (!window.CaelUI) return;
    if (kind === 'file') {
      window.CaelUI.openMenuPopover({
        kind,
        anchorId,
        ariaLabel: 'File menu',
        focusFirst,
        items: [
          { id: 'menu-file-new', label: 'New Table', shortcut: 'Ctrl+N', shortcutAria: 'Control+N', onClick: tableNew },
          { id: 'menu-file-open', label: 'Open Table…', shortcut: 'Ctrl+O', shortcutAria: 'Control+O', onClick: tableOpen },
          { id: 'menu-file-save', label: 'Save', shortcut: 'Ctrl+S', shortcutAria: 'Control+S', onClick: () => tableSave(false) },
          { id: 'menu-file-saveas-toml', label: 'Save As Table (.toml)…', shortcut: 'Ctrl+Shift+S', shortcutAria: 'Control+Shift+S', onClick: () => tableSave(true, 'table') },
          { id: 'menu-file-saveas-zip', label: 'Save As One-File Package (.zip)…', onClick: () => tableSave(true, 'one_file') },
          { type: 'divider' },
          { id: 'menu-file-import', label: 'Import .CT…', onClick: ctImport },
          { id: 'menu-file-info', label: 'Table Info & Notes…', restoreFocus: false, onClick: openTableInfo },
          { id: 'menu-file-readme', label: 'Table Readme', disabled: !(S.table && S.table.readme), restoreFocus: false, onClick: () => openReadme(null) },
          { type: 'divider' },
          { id: 'menu-file-proc', label: 'Choose Program…', restoreFocus: false, onClick: () => openProcPicker() },
          { id: 'menu-file-detach', label: 'Detach from Program', disabled: !S.attached, onClick: detachProc },
          { type: 'divider' },
          { id: 'menu-file-prefs', label: 'Preferences…', shortcut: 'Ctrl+,', shortcutAria: 'Control+,', restoreFocus: false, onClick: () => openSettings() },
        ],
      });
      return;
    }
    if (kind === 'edit') {
      const undoBtn = $('#btn-undo-scan');
      const resetBtn = $('#btn-reset');
      window.CaelUI.openMenuPopover({
        kind,
        anchorId,
        ariaLabel: 'Edit menu',
        focusFirst,
        items: [
          { id: 'menu-edit-add', label: 'Add Entry Manually…', restoreFocus: false, onClick: () => { switchTab('table'); $('#btn-entry-add').click(); } },
          { id: 'menu-edit-entry', label: 'Edit Selected Entry…', disabled: S.entrySel.size !== 1, restoreFocus: false, onClick: () => { switchTab('table'); editSelected(); } },
          { id: 'menu-edit-set', label: 'Set Value…', disabled: S.entrySel.size === 0, restoreFocus: false, onClick: () => { switchTab('table'); openSetValueDialog([...S.entrySel]); } },
          { id: 'menu-edit-del', label: 'Delete Selected', disabled: S.entrySel.size === 0, onClick: () => { switchTab('table'); deleteSelectedEntries(); } },
          { type: 'divider' },
          { id: 'menu-edit-undo-scan', label: 'Undo Scan', disabled: !undoBtn || undoBtn.classList.contains('hidden'), onClick: undoScan },
          { id: 'menu-edit-reset-scan', label: 'New Scan', disabled: !resetBtn || resetBtn.classList.contains('hidden'), onClick: resetScan },
          { type: 'divider' },
          { id: 'menu-edit-columns', label: 'Table Columns…', restoreFocus: false, onClick: () => { switchTab('table'); $('#btn-columns').click(); } },
        ],
      });
      return;
    }
    if (kind === 'view') {
      const mode = S.appearance.theme_mode || 'system';
      window.CaelUI.openMenuPopover({
        kind,
        anchorId,
        ariaLabel: 'View menu',
        focusFirst,
        items: [
          { type: 'section', label: 'Workspace' },
          { id: 'menu-view-tab-table', label: 'Table', role: 'menuitemradio', checked: S.tab === 'table', onClick: () => switchTab('table') },
          { id: 'menu-view-tab-ext', label: 'Extensions', role: 'menuitemradio', checked: S.tab === 'ext', onClick: () => switchTab('ext') },
          { id: 'menu-view-tab-pointer', label: 'Pointer Scan', role: 'menuitemradio', checked: S.tab === 'pointer', onClick: () => switchTab('pointer') },
          { id: 'menu-view-tab-mem', label: 'Memory', role: 'menuitemradio', checked: S.tab === 'mem', onClick: () => switchTab('mem') },
          { id: 'menu-view-tab-log', label: 'Log', role: 'menuitemradio', checked: S.tab === 'log', onClick: () => switchTab('log') },
          { type: 'divider' },
          { id: 'menu-view-refresh', label: 'Refresh Values', shortcut: 'Ctrl+R', shortcutAria: 'Control+R', onClick: refreshValuesWithSpin },
          { type: 'divider' },
          { type: 'section', label: 'Theme' },
          { id: 'menu-view-theme-system', label: 'System', role: 'menuitemradio', checked: mode === 'system', onClick: () => applyAndSaveThemeMode('system') },
          { id: 'menu-view-theme-light', label: 'Light', role: 'menuitemradio', checked: mode === 'light', onClick: () => applyAndSaveThemeMode('light') },
          { id: 'menu-view-theme-dark', label: 'Dark', role: 'menuitemradio', checked: mode === 'dark', onClick: () => applyAndSaveThemeMode('dark') },
          { type: 'divider' },
          { id: 'menu-view-pin', label: 'Always on Top', role: 'menuitemcheckbox', checked: S.onTop, shortcut: 'Ctrl+Shift+P', shortcutAria: 'Control+Shift+P', onClick: toggleOnTop },
          { id: 'menu-view-fullscreen', label: 'Toggle Fullscreen', shortcut: 'F11', shortcutAria: 'F11', onClick: toggleFullscreen },
        ],
      });
    }
  }

  function renderToolbar() {
    const toolbarEl = $('#toolbar');
    if (!toolbarEl || !window.CaelUI) return;
    const tableInfoBtn = h('button', {
      id: 'btn-table-info',
      type: 'button',
      class: 'tb-btn table-name',
      title: 'Table name, game, version and notes',
      onclick: openTableInfo,
    },
      h('span', { id: 'table-name', text: neutralizeBidi(S.tableName || 'Untitled table') }),
      h('span', {
        id: 'table-version',
        class: `table-version${S.tableVersion ? '' : ' hidden'}`,
        title: "The table's version",
        text: S.tableVersion ? `· v${S.tableVersion}` : '',
      }),
      h('span', {
        id: 'dirty-dot',
        class: `dirty${S.dirty ? '' : ' hidden'}`,
        title: 'Unsaved changes',
        text: '●',
      }),
    );
    const tableReadmeBtn = h('button', {
      id: 'btn-table-readme',
      type: 'button',
      class: `tb-btn${S.hasReadme ? '' : ' hidden'}`,
      title: 'How this table is used: its readme',
      text: 'Readme',
      onclick: () => openReadme(null),
    });
    const sep = h('span', { class: 'tb-sep', 'aria-hidden': 'true' });

    window.CaelUI.renderStandardToolbar(toolbarEl, {
      menus: [
        { id: 'file', kind: 'file', label: 'File', title: 'File menu' },
        { id: 'edit', kind: 'edit', label: 'Edit', title: 'Edit menu' },
        { id: 'view', kind: 'view', label: 'View', title: 'View menu' },
      ],
      onOpenMenu: openToolbarMenu,
      onCommands: () => openCommandPalette(),
      onAbout: () => openAbout(false),
      quickActions: [],
      rightControls: [tableInfoBtn, tableReadmeBtn, sep],
      theme: {
        mode: S.appearance.theme_mode || 'system',
        onCycle: () => cycleThemeMode(),
      },
      pin: {
        active: !!S.onTop,
        onToggle: toggleOnTop,
      },
    });

    const pin = $('#btn-pin');
    if (pin) {
      const title = S.onTop
        ? 'CaelBit stays on top of other windows. Click to let go.'
        : 'Keep CaelBit on top of other windows, also of a game that runs in a window or in borderless full screen';
      pin.setAttribute('aria-pressed', String(!!S.onTop));
      pin.setAttribute('aria-label', title);
      pin.title = title;
    }
  }

  async function toggleOnTop() {
    const on = !S.onTop;
    try { await invoke('window_on_top', { on }); } catch (e) { fail(e); return; }
    showOnTop(on);
    announce(on ? 'Always on top enabled.' : 'Always on top disabled.');
  }

  async function toggleFullscreen() {
    try {
      const on = await invoke('window_toggle_fullscreen');
      announce(on ? 'Fullscreen enabled.' : 'Fullscreen disabled.');
    } catch {
      try {
        if (!document.fullscreenElement) {
          await document.documentElement.requestFullscreen();
          announce('Fullscreen enabled.');
        } else {
          await document.exitFullscreen();
          announce('Fullscreen disabled.');
        }
      } catch (err) { fail(err); }
    }
  }

  function cyclePaneFocus(reverse = false) {
    const targets = [
      () => $('#btn-menu-file'),
      () => $('#btn-proc'),
      () => $('.tab[aria-selected="true"]'),
    ];
    const resolved = targets.map(fn => fn()).filter(Boolean);
    if (!resolved.length) return;
    const regions = [$('#toolbar'), $('#scanner'), $('#right')];
    const curRegion = regions.findIndex(r => r && r.contains(document.activeElement));
    let nextIdx;
    if (curRegion < 0) nextIdx = reverse ? resolved.length - 1 : 0;
    else nextIdx = (curRegion + (reverse ? -1 : 1) + resolved.length) % resolved.length;
    const target = resolved[nextIdx];
    if (target) target.focus();
  }

  // ------------------------------------------------------------------ wiring
  function wire() {
    renderToolbar();
    $('#btn-proc').addEventListener('click', () => openProcPicker());
    $('#btn-detach').addEventListener('click', detachProc);
    $('#btn-open-empty').addEventListener('click', tableOpen);
    $('#btn-entry-refresh').addEventListener('click', refreshValuesWithSpin);

    fillVtypeSelect($('#scan-vtype'), 'u32');
    fillVtypeSelect($('#ptr-vtype'), 'u32');
    $('#scan-vtype').addEventListener('change', renderScanTypes);
    $('#scan-type').addEventListener('change', onScanTypeChange);
    renderScanTypes();
    $('#btn-first').addEventListener('click', () => startScan(true));
    $('#btn-next').addEventListener('click', () => startScan(false));
    $('#btn-reset').addEventListener('click', resetScan);
    $('#btn-undo-scan').addEventListener('click', undoScan);
    $('#btn-cancel').addEventListener('click', () => invoke('job_cancel').catch(fail));
    for (const id of ['#scan-value', '#scan-value2']) {
      $(id).addEventListener('keydown', e => {
        if (e.key === 'Enter') {
          e.preventDefault();
          if (S.job && S.job.running) return;
          startScan(scanMode() === 'first');
        }
      });
    }
    $('#res-prev').addEventListener('click', () => { if (S.res.page > 0) { S.res.page--; S.res.sel.clear(); loadResults(); } });
    $('#res-next').addEventListener('click', () => { S.res.page++; S.res.sel.clear(); loadResults(); });
    $('#res-table tbody').addEventListener('click', onResultClick);
    $('#res-table tbody').addEventListener('dblclick', e => {
      const tr = e.target.closest('tr[data-addr]');
      if (tr) addResultsToTable([Number(tr.dataset.addr)]);
    });
    $('#btn-res-add').addEventListener('click', () => addResultsToTable(S.res.rows.map(r => r.addr).filter(a => S.res.sel.has(a))));
    $('#btn-res-link').addEventListener('click', () => addResultsAsCopies(S.res.rows.map(r => r.addr).filter(a => S.res.sel.has(a))));
    $('#btn-res-ptr').addEventListener('click', () => {
      const [a] = [...S.res.sel];
      if (a == null) return;
      $('#ptr-target').value = hexA(a);
      $('#ptr-vtype').value = isNumeric(S.scanVt) ? S.scanVt : 'u32';
      switchTab('pointer');
      $('#ptr-target').focus();
    });

    $('#entry-table tbody').addEventListener('click', onEntryClick);
    $('#entry-table tbody').addEventListener('dblclick', e => {
      const tr = e.target.closest('tr[data-id]');
      if (!tr || e.target.closest('td.val') || e.target.closest('td.c-frz')) return;
      const item = S.table.entries.find(x => x.id === Number(tr.dataset.id));
      if (item) openEntryEditor(item);
    });
    wireColumns();
    $('#btn-fold-all').addEventListener('click', () => setAllGroups(anyGroupOpen()));
    // an entry's whole notes, or all of a name, value or address that is cut off, while the
    // pointer rests on the cell
    $('#entry-table tbody').addEventListener('mouseover', onCellHover);
    $('#entry-table tbody').addEventListener('mouseleave', hideNoteTip);
    for (const ev of ['scroll', 'mousedown', 'keydown']) document.addEventListener(ev, hideNoteTip, true);
    for (const ev of ['blur', 'resize']) window.addEventListener(ev, hideNoteTip);
    $('#btn-entry-add').addEventListener('click', () => openEntryEditor(null));
    $('#btn-entry-edit').addEventListener('click', editSelected);
    $('#btn-entry-set').addEventListener('click', () => openSetValueDialog([...S.entrySel]));
    $('#btn-entry-link').addEventListener('click', linkOrUnlink);
    $('#btn-entry-del').addEventListener('click', deleteSelectedEntries);
    $('#btn-entry-up').addEventListener('click', () => moveSelected(-1));
    $('#btn-entry-down').addEventListener('click', () => moveSelected(1));

    $('#btn-ptr-start').addEventListener('click', startPointerScan);
    $('#btn-ptr-cancel').addEventListener('click', () => invoke('job_cancel').catch(fail));
    $('#btn-ptr-clear').addEventListener('click', async () => {
      const tok = S.stateToken;
      if (!(await confirmBox('Clear pointer results', 'Forget all pointer chains found so far?', 'Clear', true)) || S.stateToken !== tok) return;
      try { await invoke('pointer_clear'); bumpStateToken(); S.ptr.page = 0; loadPointers(); } catch (e) { fail(e); }
    });
    $('#ptr-prev').addEventListener('click', () => { if (S.ptr.page > 0) { S.ptr.page--; loadPointers(); } });
    $('#ptr-next').addEventListener('click', () => { S.ptr.page++; loadPointers(); });
    $('#btn-ptr-save').addEventListener('click', savePointers);
    $('#btn-ptr-open').addEventListener('click', openPointers);
    $('#btn-ptr-f-addr').addEventListener('click', () => filterPointers('address'));
    $('#btn-ptr-f-val').addEventListener('click', () => filterPointers('value'));

    wireMemory();
    $('#btn-ext-add').addEventListener('click', extAdd);
    $('#btn-log-clear').addEventListener('click', () => $('#log-list').replaceChildren());
    const tabs = $$('.tab');
    for (const t of tabs) t.addEventListener('click', () => switchTab(t.dataset.tab));
    $('nav.tabs').addEventListener('keydown', e => {
      const idx = tabs.indexOf(document.activeElement);
      if (idx < 0) return;
      let next = -1;
      if (e.key === 'ArrowRight') next = (idx + 1) % tabs.length;
      else if (e.key === 'ArrowLeft') next = (idx - 1 + tabs.length) % tabs.length;
      else if (e.key === 'Home') next = 0;
      else if (e.key === 'End') next = tabs.length - 1;
      if (next >= 0) {
        e.preventDefault();
        switchTab(tabs[next].dataset.tab, { focusTab: true });
      }
    });

    // keep WebView browser shortcuts (reload, print, view-source) from interfering; leave Ctrl+F unblocked
    document.addEventListener('keydown', e => {
      const k = e.key.toLowerCase();
      if (e.key === 'F5' || ((e.ctrlKey || e.metaKey) && ['r', 'j', 'u'].includes(k)) || ((e.ctrlKey || e.metaKey) && !e.shiftKey && k === 'p')) e.preventDefault();
      else if ((e.ctrlKey || e.metaKey) && k === 'g' && S.tab !== 'mem') e.preventDefault();
    }, true);
    document.addEventListener('keydown', e => {
      if (S.modalOpen || e.defaultPrevented) return;
      if (e.key === 'Escape' && window.CaelUI && window.CaelUI.getActivePopover()) {
        e.preventDefault();
        window.CaelUI.closeMenuPopover(true);
        return;
      }
      const tag = document.activeElement && document.activeElement.tagName;
      const inField = /^(INPUT|TEXTAREA|SELECT)$/.test(tag);
      const onButton = tag === 'BUTTON';
      const tableKeys = !inField && !onButton && S.tab === 'table';
      const k = e.key.toLowerCase();
      if (e.key === 'F5' || ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && k === 'r')) { e.preventDefault(); refreshValuesWithSpin(); }
      else if ((e.ctrlKey || e.metaKey) && k === ',') { e.preventDefault(); openSettings(); }
      else if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && k === 'k') { e.preventDefault(); openCommandPalette(); }
      else if ((e.ctrlKey || e.metaKey) && e.shiftKey && k === 't') { e.preventDefault(); cycleThemeMode(); }
      else if ((e.ctrlKey || e.metaKey) && e.shiftKey && k === 'p') { e.preventDefault(); toggleOnTop(); }
      else if (e.key === 'F11') { e.preventDefault(); toggleFullscreen(); }
      else if (e.key === 'F6') { e.preventDefault(); cyclePaneFocus(e.shiftKey); }
      else if ((e.ctrlKey || e.metaKey) && !e.shiftKey && k === 'n') { e.preventDefault(); tableNew(); }
      else if ((e.ctrlKey || e.metaKey) && k === 's') { e.preventDefault(); tableSave(e.shiftKey); }
      else if ((e.ctrlKey || e.metaKey) && k === 'o') { e.preventDefault(); tableOpen(); }
      else if ((e.ctrlKey || e.metaKey) && k === 'g' && S.tab === 'mem') { e.preventDefault(); $('#mem-addr').focus(); $('#mem-addr').select(); }
      else if (e.key === 'Delete' && !inField && S.tab === 'table' && S.entrySel.size) { e.preventDefault(); deleteSelectedEntries(); }
      else if (e.key === 'F2' && !inField && S.tab === 'table' && S.entrySel.size === 1) { e.preventDefault(); editSelected(); }
      else if ((e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10')) && !inField) { e.preventDefault(); openMenuForSelection(); }
      else if (e.key === 'Enter' && tableKeys && S.entrySel.size) { e.preventDefault(); openSetValueDialog([...S.entrySel]); }
      else if (e.key === ' ' && tableKeys && S.entrySel.size) { e.preventDefault(); toggleFreezeSelected(); }
      else if ((e.ctrlKey || e.metaKey) && k === 'a' && !inField && S.tab === 'table') {
        e.preventDefault();
        selectAllEntries();
      }
    });
    // stop the WebView's own menu and text-selection quirks from getting in the way
    document.addEventListener('contextmenu', e => { if (!e.target.closest('input, textarea, .preview, .toast, .ext-err')) e.preventDefault(); });
    // right-click menus
    $('#entry-table tbody').addEventListener('contextmenu', onEntryContext);
    $('#tab-table .tbl-wrap').addEventListener('contextmenu', e => {
      if (e.defaultPrevented) return;
      e.preventDefault();
      openMenu(e.clientX, e.clientY, tableBackgroundItems());
    });
    $('#res-table tbody').addEventListener('contextmenu', onResultContext);
    $('#ptr-table tbody').addEventListener('contextmenu', e => {
      const tr = e.target.closest('tr[data-index]');
      if (!tr) return;
      e.preventDefault();
      const row = S.ptrRows.find(r => String(r.index) === tr.dataset.index);
      if (row) openMenu(e.clientX, e.clientY, pointerMenuItems(row), row.base);
    });
    $('#log-list').addEventListener('contextmenu', e => {
      e.preventDefault();
      openMenu(e.clientX, e.clientY, logMenuItems(e.target.closest('.log-line')));
    });
    $('#ext-list').addEventListener('contextmenu', e => {
      const card = e.target.closest('.ext-card');
      if (!card || e.target.closest('input')) return;
      e.preventDefault();
      const x = S.exts.find(it => String(it.index) === card.dataset.index);
      if (x) openMenu(e.clientX, e.clientY, extMenuItems(x), x.name);
    });

    T.event.listen('theme-changed', ev => {
      if (ev && ev.payload) applyAppearance(ev.payload);
    });
    T.event.listen('file-drag-hover', ev => {
      const app = $('#app');
      if (app) app.classList.toggle('drag-over', !!(ev && ev.payload && ev.payload.active));
    });
    T.event.listen('file-drop-rejected', ev => {
      const p = (ev && ev.payload) || {};
      const name = neutralizeBidi(p.name || 'file');
      const reason = neutralizeBidi(p.reason || 'This file type is not supported.');
      showErrorDialog("Can't open dropped file", `CaelBit couldn't open "${name}".`, reason);
    });
    T.event.listen('file-dropped', async ev => {
      const p = ev && ev.payload;
      if (!p || p.token == null) return;
      const discard = () => invoke('drop_discard', { token: p.token }).catch(() => {});
      if (S.modalOpen) {
        discard();
        toast('Close the open dialog before dropping a file.', 'info', 4000);
        return;
      }
      const tok = S.stateToken;
      if (p.kind === 'table' && !(await guardDirty())) { discard(); return; }
      if (p.kind === 'pointers' && !(await guardPointers('Opening dropped pointer results'))) { discard(); return; }
      if (S.stateToken !== tok) { discard(); return; }
      try {
        const res = await invoke('drop_accept', { token: p.token });
        if (!res) return;
        if (res.kind === 'table' && res.table) {
          await afterTableOpened(res.table);
          await offerAttach();
        } else if (res.kind === 'ct' && res.import) {
          await afterCtImported(res.import);
        } else if (res.kind === 'pointers' && res.pointers) {
          afterPointersOpened(res.pointers);
        }
      } catch (e) {
        showErrorDialog("Couldn't open dropped file", `CaelBit couldn't open "${neutralizeBidi(p.name || 'file')}".`, errText(e));
      }
    });
    const mqDark = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)');
    if (mqDark && mqDark.addEventListener) {
      mqDark.addEventListener('change', ev => {
        if (S.appearance.theme_mode !== 'system') return;
        const nextDark = !!ev.matches;
        const nextResolved = nextDark ? 'dark' : 'light';
        S.appearance.system_dark = nextDark;
        if (S.appearance.resolved_theme !== nextResolved) {
          S.appearance.resolved_theme = nextResolved;
          document.documentElement.dataset.theme = nextResolved;
        }
      });
    }

    T.event.listen('close-requested', async () => {
      const tok = S.stateToken;
      let st = null;
      try { st = await invoke('status'); } catch { /* use what we know */ }
      if (S.stateToken !== tok) return;
      const tableDirty = st ? st.table_dirty : S.dirty;
      const ptrDirty = st ? st.pointer_dirty : S.ptrDirty;
      if (!tableDirty && !ptrDirty) { invoke('app_quit'); return; }
      const what = [];
      if (tableDirty) what.push(`The table "${neutralizeBidi(S.tableName || 'Untitled table')}" has changes that aren't saved.`);
      if (ptrDirty) what.push(`The pointer scan results (${plural(st ? st.pointer_count : S.ptr.total, 'chain', 'chains')}) aren't saved to a file.`);
      openModal({
        title: 'Save before closing?',
        level: 'warning',
        body: h('ul', { class: 'close-list' }, what.map(w => h('li', { text: w }))),
        buttons: [
          { label: 'Cancel' },
          { label: 'Close without saving', kind: 'danger', onClick: () => { if (S.stateToken === tok) invoke('app_quit'); } },
          {
            label: 'Save and close', kind: 'primary', onClick: async () => {
              if (S.stateToken !== tok) return;
              if (tableDirty && !(await tableSave(false))) return true;
              if (ptrDirty && !(await savePointers())) return true;
              await invoke('app_quit');
            },
          },
        ],
      });
    });
  }

  /** Show on the pin whether the window stays on top of the others. */
  function showOnTop(on) {
    S.onTop = !!on;
    renderToolbar();
  }

  // ------------------------------------------------------------------ start
  async function start() {
    wire();
    showOnTop(false);
    renderProc();
    renderResults();
    // what the settings file says about the window: the table's columns, and how often its values
    // are read again
    let settings = {};
    try { settings = await invoke('settings_get'); } catch { /* the usual columns, the normal speed */ }
    S.gpuAcceleration = !!settings.gpu_acceleration;
    await loadThemes();
    try {
      const sync = await invoke('window_sync_theme');
      applyAppearance(sync);
    } catch {
      applyAppearance(settings);
    }
    startRamMetrics(!!settings.show_ram_metrics);
    setColumns(settings.columns);
    showOnTop(!!settings.on_top); // (the window itself was told by the back end)
    await loadTable(true);
    await loadExts();
    await pollStatus();
    pollLog();
    setInterval(pollStatus, 250);
    // the table's values: as often as Settings says (about 3 times a second unless changed)
    startTableRefresh(settings.refresh_ms || 300);
    setInterval(() => { if (S.scanCount && !(S.job && S.job.running) && !document.hidden) loadResults(); }, 800);
    setInterval(() => { if (S.tab === 'pointer' && S.ptr.total && !document.hidden) loadPointers(); }, 1000);
    setInterval(() => { if (S.tab === 'mem' && !document.hidden) memRefresh(); }, 500);
    setInterval(() => pollExts(false), 600);
    setInterval(pollLog, 700);
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
})();
