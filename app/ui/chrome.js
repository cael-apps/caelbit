(() => {
  "use strict";

  let activeModalEl = null;
  let activeModalKeyHandler = null;
  let modalReturnFocus = null;
  const modalStack = [];
  let announceTimer = 0;
  let toastTimer = 0;
  const inertHiddenMarked = new WeakSet();

  // AppDialog state
  let activeAppDialogId = 0;
  let activeAppDialogCancelId = "cancel";
  let activeAppDialogOnResponse = null;
  let activeAppDialogSpec = null;
  const pendingAppNotices = [];

  // Prefs state
  let prefsState = null;

  // About state
  let aboutState = null;
  const UPDATE_UI_COOLDOWN_MAX_SECS = 30;
  let updateCheckInFlight = false;
  let updateCooldownUntil = 0;
  let updateCooldownTimer = 0;
  let lastUpdateResult = null;

  // Palette state
  let paletteState = null;

  // Tab bar drag cleanup
  let cleanupTabDrag = null;
  let suppressTabClickUntil = 0;

  // Shared font system state & constants
  const FONT_STACKS = {
    DEFAULT_UI:
      '"Atkinson Hyperlegible Next", "Segoe UI Variable", "Segoe UI", system-ui, -apple-system, sans-serif',
    SYSTEM_UI: '"Segoe UI Variable", "Segoe UI", system-ui, -apple-system, sans-serif',
    SERIF: '"Georgia", "Cambria", "Times New Roman", serif',
    DEFAULT_MONO:
      '"Atkinson Hyperlegible Mono", "Cascadia Mono", "Consolas", "Courier New", monospace',
    SYSTEM_MONO: '"Cascadia Mono", "Consolas", "Courier New", monospace',
  };
  const MAX_FONT_FAMILY_LEN = 100;
  const loadedUserFontFaces = [];
  const USER_FONT_ID_RE = /^[a-z0-9-]+$/;
  const FONT_WEIGHT_RE = /^[0-9]{3}(?: [0-9]{3})?$/;
  const SAFE_FONT_URL_PREFIX_RE =
    /^(?:https?:\/\/[a-z0-9.-]+(?::[0-9]+)?|[a-z][a-z0-9+.-]*:\/\/[a-z0-9.-]+)$/i;
  const FORBIDDEN_FONT_CHARS_RE = /[;{}\\"'<>`]/;
  const BIDI_CONTROL_RE = /[\u061C\u200E\u200F\u202A-\u202E\u2066-\u2069]/g;

  function stripControlChars(str) {
    let out = "";
    for (let i = 0; i < str.length; i += 1) {
      const code = str.charCodeAt(i);
      if (code >= 0x20 && code !== 0x7f) {
        out += str[i];
      }
    }
    return out;
  }

  function sanitizeFontFamily(raw) {
    if (typeof raw !== "string") return null;
    const cleaned = stripControlChars(raw.replace(BIDI_CONTROL_RE, "").replace(/\s+/g, " ")).trim();
    if (!cleaned) return null;
    if (Array.from(cleaned).length > MAX_FONT_FAMILY_LEN) return null;
    if (FORBIDDEN_FONT_CHARS_RE.test(cleaned)) return null;
    if (cleaned.includes("/*") || cleaned.includes("*/")) return null;
    return cleaned;
  }

  function resolveFontStack(value, kind) {
    const mode = kind === "mono" ? "mono" : kind === "content" ? "content" : "ui";
    const raw = typeof value === "string" ? value.trim() : "";
    const lower = raw.toLowerCase();
    if (!raw || lower === "default") return null;
    if (lower === "system") {
      return mode === "mono" ? FONT_STACKS.SYSTEM_MONO : FONT_STACKS.SYSTEM_UI;
    }
    if (mode === "content" && lower === "serif") {
      return FONT_STACKS.SERIF;
    }
    if (mode === "content" && lower === "monospace") {
      return FONT_STACKS.SYSTEM_MONO;
    }
    const clean = sanitizeFontFamily(raw);
    if (!clean) return null;
    const fallback = mode === "mono" ? FONT_STACKS.SYSTEM_MONO : FONT_STACKS.SYSTEM_UI;
    return `${JSON.stringify(clean)}, ${fallback}`;
  }

  function setOrRemoveCssVar(style, name, value) {
    if (value) {
      style.setProperty(name, value);
    } else {
      style.removeProperty(name);
    }
  }

  function applyFontPreferences(opts = {}) {
    const root =
      opts.root && opts.root.style
        ? opts.root
        : typeof document !== "undefined"
          ? document.documentElement
          : null;
    if (!root || !root.style) return;
    const style = root.style;
    const uiStack = resolveFontStack(opts.uiFont, "ui");
    const monoStack = resolveFontStack(opts.monoFont, "mono");

    if (opts.separateContentFont === true) {
      const contentStack = resolveFontStack(opts.contentFont, "content");
      setOrRemoveCssVar(style, "--ui-font", uiStack);
      setOrRemoveCssVar(style, "--body-font", contentStack);
      setOrRemoveCssVar(style, "--content-font", contentStack);
    } else {
      setOrRemoveCssVar(style, "--ui-font", uiStack);
      setOrRemoveCssVar(style, "--body-font", uiStack);
      setOrRemoveCssVar(style, "--content-font", uiStack);
    }
    setOrRemoveCssVar(style, "--code-font", monoStack);
  }

  function syncUserFontFaces(faces, opts = {}) {
    if (typeof document === "undefined" || !document.fonts || typeof FontFace !== "function") {
      return;
    }
    while (loadedUserFontFaces.length > 0) {
      const prev = loadedUserFontFaces.pop();
      try {
        document.fonts.delete(prev);
      } catch (_err) {
        // Ignore fonts already removed by the browser.
      }
    }
    if (!Array.isArray(faces) || faces.length === 0) return;

    const rawPrefix =
      typeof opts.urlPrefix === "string" ? opts.urlPrefix.trim().replace(/\/+$/, "") : "";
    const prefix = rawPrefix && SAFE_FONT_URL_PREFIX_RE.test(rawPrefix) ? rawPrefix : "";

    faces.forEach((entry) => {
      if (!entry || typeof entry !== "object") return;
      const id = typeof entry.id === "string" ? entry.id : "";
      if (!id || id.length > 64 || !USER_FONT_ID_RE.test(id)) return;
      const family = sanitizeFontFamily(entry.family);
      if (!family) return;
      const fmt =
        entry.format === "woff2"
          ? "woff2"
          : entry.format === "truetype" || entry.format === "ttf"
            ? "truetype"
            : entry.format === "opentype" || entry.format === "otf"
              ? "opentype"
              : null;
      if (!fmt) return;
      const style = entry.style === "italic" ? "italic" : "normal";
      const weight =
        typeof entry.weight === "string" && FONT_WEIGHT_RE.test(entry.weight.trim())
          ? entry.weight.trim()
          : "100 900";
      const url = `${prefix}/cael/user-fonts/${id}`;
      try {
        const ff = new FontFace(JSON.stringify(family), `url("${url}") format("${fmt}")`, {
          weight,
          style,
          display: "swap",
        });
        document.fonts.add(ff);
        loadedUserFontFaces.push(ff);
        if (typeof ff.load === "function") {
          ff.load().catch(() => {});
        }
      } catch (_err) {
        // Skip invalid font declarations without interrupting the UI.
      }
    });
  }

  function makeLocaleCollator() {
    const locale = window.CaelI18n?.getLocale?.() || "en-US";
    if (typeof Intl !== "undefined" && typeof Intl.Collator === "function") {
      try {
        return new Intl.Collator(locale, { sensitivity: "base", numeric: true });
      } catch (_err) {
        return null;
      }
    }
    return null;
  }

  function sortFontNames(names, collator) {
    const seen = new Set();
    const out = [];
    if (!Array.isArray(names)) return out;
    names.forEach((raw) => {
      const clean = sanitizeFontFamily(raw);
      if (!clean) return;
      const key = clean.toLowerCase();
      if (seen.has(key)) return;
      seen.add(key);
      out.push(clean);
    });
    out.sort((a, b) => (collator ? collator.compare(a, b) : a.localeCompare(b)));
    return out;
  }

  function normalizeFontPrefValue(raw, allowContentPresets) {
    const trimmed = typeof raw === "string" ? raw.trim() : "";
    const lower = trimmed.toLowerCase();
    if (!trimmed || lower === "default") return "default";
    if (lower === "system") return "system";
    if (allowContentPresets && lower === "serif") return "serif";
    if (allowContentPresets && lower === "monospace") return "monospace";
    return sanitizeFontFamily(trimmed) || "default";
  }

  function appendOption(parent, value, label) {
    const opt = document.createElement("option");
    opt.value = value;
    opt.textContent = label;
    parent.appendChild(opt);
  }

  function populateFontSelect(selectEl, kind, currentValue, state) {
    const allowContentPresets = kind === "content";
    const isMono = kind === "mono";
    const normalized = normalizeFontPrefValue(currentValue, allowContentPresets);
    const collator = makeLocaleCollator();

    selectEl.textContent = "";

    appendOption(
      selectEl,
      "default",
      isMono
        ? tr("common.prefs.font.default_mono", "Default (Atkinson Hyperlegible Mono)")
        : tr("common.prefs.font.default_ui", "Default (Atkinson Hyperlegible Next)"),
    );
    appendOption(selectEl, "system", tr("common.prefs.font.system_default", "System Default"));

    if (allowContentPresets) {
      appendOption(selectEl, "serif", tr("common.prefs.font.preset_serif", "Serif"));
      appendOption(selectEl, "monospace", tr("common.prefs.font.preset_monospace", "Monospace"));
    }

    const customList = sortFontNames(state.userFonts?.families, collator);
    const customKeys = new Set(customList.map((n) => n.toLowerCase()));
    if (customList.length > 0) {
      const grp = document.createElement("optgroup");
      grp.label = tr("common.prefs.font.group_custom", "Custom Fonts");
      customList.forEach((name) => {
        appendOption(grp, name, name);
      });
      selectEl.appendChild(grp);
    }

    if (state.loadingSystemFonts && !state.systemFonts) {
      const loadingOpt = document.createElement("option");
      loadingOpt.value = "__loading__";
      loadingOpt.disabled = true;
      loadingOpt.textContent = tr("common.prefs.font.loading", "Loading installed fonts…");
      selectEl.appendChild(loadingOpt);
    } else if (state.systemFonts) {
      const allSorted = sortFontNames(state.systemFonts.all, collator).filter(
        (n) => !customKeys.has(n.toLowerCase()),
      );
      if (isMono) {
        const monoSorted = sortFontNames(state.systemFonts.monospace, collator).filter(
          (n) => !customKeys.has(n.toLowerCase()),
        );
        const monoKeys = new Set(monoSorted.map((n) => n.toLowerCase()));
        if (monoSorted.length > 0) {
          const grp = document.createElement("optgroup");
          grp.label = tr("common.prefs.font.group_monospace", "Monospace Fonts");
          monoSorted.forEach((name) => {
            appendOption(grp, name, name);
          });
          selectEl.appendChild(grp);
        }
        const otherSorted = allSorted.filter((n) => !monoKeys.has(n.toLowerCase()));
        if (otherSorted.length > 0) {
          const grp = document.createElement("optgroup");
          grp.label = tr("common.prefs.font.group_other_installed", "Other Installed Fonts");
          otherSorted.forEach((name) => {
            appendOption(grp, name, name);
          });
          selectEl.appendChild(grp);
        }
      } else if (allSorted.length > 0) {
        const grp = document.createElement("optgroup");
        grp.label = tr("common.prefs.font.group_installed", "Installed Fonts");
        allSorted.forEach((name) => {
          appendOption(grp, name, name);
        });
        selectEl.appendChild(grp);
      }
    }

    const match = Array.from(selectEl.options).find(
      (opt) => !opt.disabled && opt.value.toLowerCase() === normalized.toLowerCase(),
    );
    if (match) {
      selectEl.value = match.value;
    } else if (
      normalized !== "default" &&
      normalized !== "system" &&
      !(allowContentPresets && (normalized === "serif" || normalized === "monospace"))
    ) {
      appendOption(selectEl, normalized, normalized);
      selectEl.value = normalized;
    } else {
      selectEl.value = "default";
    }
  }

  function renderFontWarnings(container, warnings) {
    container.textContent = "";
    const list = Array.isArray(warnings) ? warnings : [];
    if (list.length === 0) {
      container.classList.add("hidden");
      return;
    }
    container.classList.remove("hidden");
    const title = document.createElement("strong");
    title.textContent = tr("common.prefs.font.warnings_title", "Font warnings");
    container.appendChild(title);
    const ul = document.createElement("ul");
    list.forEach((w) => {
      if (!w || typeof w !== "object") return;
      const li = document.createElement("li");
      const safeFile =
        typeof w.file === "string"
          ? stripControlChars(w.file.replace(BIDI_CONTROL_RE, "")).slice(0, 128)
          : "";
      const safeMsg =
        typeof w.message === "string"
          ? stripControlChars(w.message.replace(BIDI_CONTROL_RE, ""))
          : "";
      if (safeFile) {
        const span = document.createElement("span");
        span.className = "cael-ltr-isolate";
        span.textContent = safeFile;
        li.appendChild(span);
        li.appendChild(document.createTextNode(": "));
      }
      li.appendChild(document.createTextNode(safeMsg));
      ul.appendChild(li);
    });
    container.appendChild(ul);
  }

  function renderThemeWarnings(container, warnings) {
    container.textContent = "";
    const list = Array.isArray(warnings) ? warnings : [];
    if (list.length === 0) {
      container.classList.add("hidden");
      return;
    }
    container.classList.remove("hidden");
    const title = document.createElement("strong");
    title.textContent = tr("common.prefs.theme.warnings_title", "Theme warnings");
    container.appendChild(title);
    const ul = document.createElement("ul");
    list.forEach((w) => {
      if (!w || typeof w !== "object") return;
      const li = document.createElement("li");
      const safeFile =
        typeof w.file === "string"
          ? stripControlChars(w.file.replace(BIDI_CONTROL_RE, "")).slice(0, 128)
          : "";
      const safeMsg =
        typeof w.message === "string"
          ? stripControlChars(w.message.replace(BIDI_CONTROL_RE, ""))
          : "";
      if (safeFile) {
        const span = document.createElement("span");
        span.className = "cael-ltr-isolate";
        span.textContent = safeFile;
        li.appendChild(span);
        li.appendChild(document.createTextNode(": "));
      }
      li.appendChild(document.createTextNode(safeMsg));
      ul.appendChild(li);
    });
    container.appendChild(ul);
  }

  const ACCENT_PRESETS = [
    { id: "blue", label: "Blue", lightHex: "#0969da", darkHex: "#58a6ff" },
    { id: "emerald", label: "Emerald", lightHex: "#0d7a52", darkHex: "#2dd49c" },
    { id: "teal", label: "Teal", lightHex: "#0c7489", darkHex: "#38d9e8" },
    { id: "amber", label: "Amber", lightHex: "#9a5b00", darkHex: "#f5b83d" },
    { id: "coral", label: "Coral", lightHex: "#c82829", darkHex: "#ff7b72" },
    { id: "rose", label: "Rose", lightHex: "#c12767", darkHex: "#f778ba" },
    { id: "violet", label: "Violet", lightHex: "#7c3aed", darkHex: "#b392f0" },
    { id: "slate", label: "Slate", lightHex: "#475569", darkHex: "#cbd5e1" },
  ];

  function parseAccentHexRgb(raw) {
    if (typeof raw !== "string") return null;
    const hex = raw.trim().replace(/^#/, "");
    if (/^[0-9a-fA-F]{6}$/.test(hex)) {
      return [
        Number.parseInt(hex.slice(0, 2), 16),
        Number.parseInt(hex.slice(2, 4), 16),
        Number.parseInt(hex.slice(4, 6), 16),
      ];
    }
    if (/^[0-9a-fA-F]{3}$/.test(hex)) {
      return [
        Number.parseInt(hex[0] + hex[0], 16),
        Number.parseInt(hex[1] + hex[1], 16),
        Number.parseInt(hex[2] + hex[2], 16),
      ];
    }
    return null;
  }

  function normalizeAccentValue(raw) {
    if (typeof raw !== "string") return "default";
    const trimmed = raw.trim().toLowerCase();
    if (!trimmed || trimmed === "default" || trimmed === "theme") return "default";
    if (ACCENT_PRESETS.some((p) => p.id === trimmed)) return trimmed;
    const rgb = parseAccentHexRgb(trimmed);
    if (!rgb) return "default";
    return "#" + rgb.map((v) => v.toString(16).padStart(2, "0")).join("");
  }

  function accentSrgbLinear(ch) {
    const c = ch / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }

  function accentLuminance(rgb) {
    return (
      0.2126 * accentSrgbLinear(rgb[0]) +
      0.7152 * accentSrgbLinear(rgb[1]) +
      0.0722 * accentSrgbLinear(rgb[2])
    );
  }

  function accentContrastRatio(a, b) {
    const la = accentLuminance(a);
    const lb = accentLuminance(b);
    const lighter = Math.max(la, lb);
    const darker = Math.min(la, lb);
    return (lighter + 0.05) / (darker + 0.05);
  }

  function accentBestFgHex(rgb) {
    return accentContrastRatio(rgb, [0, 0, 0]) >= accentContrastRatio(rgb, [255, 255, 255])
      ? "#000000"
      : "#ffffff";
  }

  function resolveAccentHex(val, isDark) {
    const clean = normalizeAccentValue(val);
    if (clean === "default") return null;
    const preset = ACCENT_PRESETS.find((p) => p.id === clean);
    if (preset) return isDark ? preset.darkHex : preset.lightHex;
    return clean;
  }

  function accentDisplayLabel(val) {
    const clean = normalizeAccentValue(val);
    if (clean === "default") return tr("common.prefs.accent.default", "Theme Default");
    const preset = ACCENT_PRESETS.find((p) => p.id === clean);
    if (preset) return tr(`common.prefs.accent.${preset.id}`, preset.label);
    return clean;
  }

  function renderAccentOverrideCss(accentLight, accentDark) {
    const blocks = [];
    const lightHex = resolveAccentHex(accentLight, false);
    if (lightHex) {
      const rgb = parseAccentHexRgb(lightHex);
      if (rgb) {
        blocks.push(
          `html[data-theme="light"] {\n  --accent: ${lightHex};\n  --accent-fg: ${accentBestFgHex(rgb)};\n  --bg-active: rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.14);\n}`,
        );
      }
    }
    const darkHex = resolveAccentHex(accentDark, true);
    if (darkHex) {
      const rgb = parseAccentHexRgb(darkHex);
      if (rgb) {
        blocks.push(
          `html[data-theme="dark"] {\n  --accent: ${darkHex};\n  --accent-fg: ${accentBestFgHex(rgb)};\n  --bg-active: rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.24);\n}`,
        );
      }
    }
    return blocks.join("\n");
  }

  function clearAccentPreviewCss() {
    document.getElementById("cael-accent-preview")?.remove();
  }

  function setAccentPreviewCss(mode, value) {
    const isDark = mode === "dark";
    const hex = resolveAccentHex(value, isDark);
    if (!hex) {
      clearAccentPreviewCss();
      return;
    }
    const rgb = parseAccentHexRgb(hex);
    if (!rgb) return;
    const fg = accentBestFgHex(rgb);
    const alpha = isDark ? "0.24" : "0.14";
    let styleEl = document.getElementById("cael-accent-preview");
    if (!styleEl) {
      styleEl = document.createElement("style");
      styleEl.id = "cael-accent-preview";
      const anchor =
        document.getElementById("user-accent-css") ||
        document.getElementById("cael-theme-style") ||
        document.getElementById("user-theme-css");
      if (anchor && anchor.parentNode) {
        anchor.parentNode.insertBefore(styleEl, anchor.nextSibling);
      } else {
        document.head.appendChild(styleEl);
      }
    }
    styleEl.textContent = `html[data-theme="${isDark ? "dark" : "light"}"] { --accent: ${hex}; --accent-fg: ${fg}; --bg-active: rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${alpha}); }`;
  }

  function buildAccentPrefsSection(opts = {}) {
    const controlled = Boolean(opts.controlled);
    const group = document.createElement("div");
    group.className = "prefs-row accent-prefs-group";

    let curLight = normalizeAccentValue(opts.accentLight);
    let curDark = normalizeAccentValue(opts.accentDark);
    let curEffective = opts.effectiveTheme === "dark" ? "dark" : "light";

    const rowApis = {};

    function emitPreview(mode, val) {
      if (typeof opts.onPreview === "function") {
        opts.onPreview(mode, val);
      } else {
        setAccentPreviewCss(mode, val);
      }
    }

    function makeModeRow(mode) {
      const isDark = mode === "dark";
      const labelText = isDark
        ? tr("common.prefs.accent.dark", "Dark Accent")
        : tr("common.prefs.accent.light", "Light Accent");
      const bgRgb = isDark ? [0, 0, 0] : [255, 255, 255];
      let debounceTimer = 0;

      const row = document.createElement("div");
      row.className = "accent-mode-row";
      row.setAttribute("data-accent-mode", mode);

      const head = document.createElement("div");
      head.className = "accent-row-head";
      const titleWrap = document.createElement("div");
      titleWrap.className = "accent-row-title";
      const lbl = document.createElement("span");
      lbl.className = "prefs-row-label";
      lbl.textContent = labelText;
      const badge = document.createElement("span");
      badge.className = "accent-active-badge hidden";
      badge.textContent = tr("common.prefs.accent.active", "Active");
      titleWrap.appendChild(lbl);
      titleWrap.appendChild(badge);
      const currentReadout = document.createElement("span");
      currentReadout.className = "accent-current-label";
      head.appendChild(titleWrap);
      head.appendChild(currentReadout);
      row.appendChild(head);

      const strip = document.createElement("div");
      strip.className = "accent-swatch-row";
      strip.setAttribute("role", "radiogroup");
      strip.setAttribute("aria-label", labelText);

      const defaultBtn = document.createElement("button");
      defaultBtn.type = "button";
      defaultBtn.className = "accent-default-btn";
      defaultBtn.textContent = tr("common.prefs.accent.default", "Theme Default");
      defaultBtn.setAttribute("role", "radio");
      defaultBtn.setAttribute("data-accent-preset", "default");
      defaultBtn.addEventListener("click", () => {
        if (debounceTimer) {
          clearTimeout(debounceTimer);
          debounceTimer = 0;
        }
        if (isDark) curDark = "default";
        else curLight = "default";
        if (!controlled) {
          clearAccentPreviewCss();
          opts.onChange?.(mode, "default");
        } else {
          emitPreview(mode, "default");
        }
        updateRow("default");
      });
      strip.appendChild(defaultBtn);

      const swatchButtons = ACCENT_PRESETS.map((preset) => {
        const hex = isDark ? preset.darkHex : preset.lightHex;
        const rgb = parseAccentHexRgb(hex) || [88, 166, 255];
        const localized = tr(`common.prefs.accent.${preset.id}`, preset.label);
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "accent-swatch";
        btn.setAttribute("role", "radio");
        btn.setAttribute("data-accent-preset", preset.id);
        btn.setAttribute("aria-label", localized);
        btn.title = `${localized} (${hex})`;
        btn.style.setProperty("--swatch-color", hex);
        btn.style.setProperty("--swatch-fg", accentBestFgHex(rgb));
        btn.addEventListener("click", () => {
          if (debounceTimer) {
            clearTimeout(debounceTimer);
            debounceTimer = 0;
          }
          if (isDark) curDark = preset.id;
          else curLight = preset.id;
          if (!controlled) {
            clearAccentPreviewCss();
            opts.onChange?.(mode, preset.id);
          } else {
            emitPreview(mode, preset.id);
          }
          updateRow(preset.id);
        });
        strip.appendChild(btn);
        return { id: preset.id, btn };
      });

      const customGroup = document.createElement("div");
      customGroup.className = "accent-custom-group";
      const colorInput = document.createElement("input");
      colorInput.type = "color";
      colorInput.className = "accent-color-input";
      colorInput.id = `pref-accent-${mode}-picker`;
      colorInput.setAttribute(
        "aria-label",
        isDark
          ? tr("common.prefs.accent.dark_custom", "Custom dark accent")
          : tr("common.prefs.accent.light_custom", "Custom light accent"),
      );
      colorInput.title = tr("common.prefs.accent.custom_title", "Pick a custom accent");

      const hexInput = document.createElement("input");
      hexInput.type = "text";
      hexInput.className = "accent-hex-input";
      hexInput.id = `pref-accent-${mode}-hex`;
      hexInput.maxLength = 7;
      hexInput.dir = "ltr";
      hexInput.spellcheck = false;
      hexInput.autocomplete = "off";
      hexInput.placeholder = "#rrggbb";
      hexInput.setAttribute(
        "aria-label",
        isDark
          ? tr("common.prefs.accent.dark_hex", "Dark accent hex code")
          : tr("common.prefs.accent.light_hex", "Light accent hex code"),
      );

      colorInput.addEventListener("input", () => {
        const picked = normalizeAccentValue(colorInput.value);
        if (picked === "default") return;
        if (isDark) curDark = picked;
        else curLight = picked;
        emitPreview(mode, picked);
        updateRow(picked);
        if (!controlled) {
          if (debounceTimer) clearTimeout(debounceTimer);
          debounceTimer = setTimeout(() => {
            debounceTimer = 0;
            opts.onChange?.(mode, picked);
          }, 150);
        }
      });

      colorInput.addEventListener("change", () => {
        if (debounceTimer) {
          clearTimeout(debounceTimer);
          debounceTimer = 0;
        }
        const picked = normalizeAccentValue(colorInput.value);
        if (picked === "default") return;
        if (isDark) curDark = picked;
        else curLight = picked;
        updateRow(picked);
        if (!controlled) {
          opts.onChange?.(mode, picked);
        } else {
          emitPreview(mode, picked);
        }
      });

      const commitHexInput = () => {
        if (debounceTimer) {
          clearTimeout(debounceTimer);
          debounceTimer = 0;
        }
        const raw = hexInput.value.trim();
        if (!raw) {
          if (isDark) curDark = "default";
          else curLight = "default";
          if (!controlled) {
            clearAccentPreviewCss();
            opts.onChange?.(mode, "default");
          } else {
            emitPreview(mode, "default");
          }
          updateRow("default");
          return;
        }
        const candidate = raw.startsWith("#") ? raw : `#${raw}`;
        const rgb = parseAccentHexRgb(candidate);
        if (!rgb) {
          updateRow(isDark ? curDark : curLight);
          return;
        }
        const normalized = normalizeAccentValue(candidate);
        if (isDark) curDark = normalized;
        else curLight = normalized;
        updateRow(normalized);
        if (!controlled) {
          opts.onChange?.(mode, normalized);
        } else {
          emitPreview(mode, normalized);
        }
      };

      hexInput.addEventListener("change", commitHexInput);
      hexInput.addEventListener("keydown", (e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          commitHexInput();
        }
      });

      customGroup.appendChild(colorInput);
      customGroup.appendChild(hexInput);
      strip.appendChild(customGroup);
      row.appendChild(strip);

      const warn = document.createElement("div");
      warn.className = "prefs-notice warn accent-contrast-warn hidden";
      warn.setAttribute("role", "status");
      warn.setAttribute("aria-live", "polite");
      row.appendChild(warn);

      function updateRow(rawVal) {
        const val = normalizeAccentValue(rawVal);
        const isDefault = val === "default";
        const isPreset = ACCENT_PRESETS.some((p) => p.id === val);
        const isCustom = !isDefault && !isPreset;

        badge.classList.toggle("hidden", curEffective !== mode);
        currentReadout.textContent = accentDisplayLabel(val);

        defaultBtn.classList.toggle("is-selected", isDefault);
        defaultBtn.setAttribute("aria-checked", String(isDefault));

        for (const item of swatchButtons) {
          const active = val === item.id;
          item.btn.classList.toggle("is-selected", active);
          item.btn.setAttribute("aria-checked", String(active));
          item.btn.textContent = active ? "✓" : "";
        }

        const resolvedHex = resolveAccentHex(val, isDark) || (isDark ? "#58a6ff" : "#0969da");
        if (document.activeElement !== colorInput) {
          colorInput.value = resolvedHex;
        }
        colorInput.classList.toggle("is-selected", isCustom);
        if (document.activeElement !== hexInput) {
          hexInput.value = isCustom ? val : "";
        }

        if (isCustom) {
          const rgb = parseAccentHexRgb(val);
          const ratio = rgb ? accentContrastRatio(rgb, bgRgb) : 21;
          if (ratio < 4.5) {
            warn.textContent = tr(
              "common.prefs.accent.low_contrast",
              "Low contrast ({ratio}:1) against background — may be hard to read.",
              { ratio: ratio.toFixed(1) },
            );
            warn.classList.remove("hidden");
          } else {
            warn.textContent = "";
            warn.classList.add("hidden");
          }
        } else {
          warn.textContent = "";
          warn.classList.add("hidden");
        }
      }

      rowApis[mode] = updateRow;
      updateRow(isDark ? curDark : curLight);
      return row;
    }

    group.appendChild(makeModeRow("light"));
    group.appendChild(makeModeRow("dark"));

    return {
      element: group,
      getValues: () => ({ accentLight: curLight, accentDark: curDark }),
      sync: (next = {}) => {
        if (typeof next.accentLight === "string") curLight = normalizeAccentValue(next.accentLight);
        if (typeof next.accentDark === "string") curDark = normalizeAccentValue(next.accentDark);
        if (next.effectiveTheme === "dark" || next.effectiveTheme === "light") {
          curEffective = next.effectiveTheme;
        }
        rowApis.light(curLight);
        rowApis.dark(curDark);
      },
    };
  }

  function buildThemeActionsSection(opts = {}) {
    const section = document.createElement("div");
    section.className = "prefs-row prefs-themes-actions";

    const desc = document.createElement("p");
    desc.className = "prefs-desc";
    desc.textContent = tr(
      "common.prefs.theme.description",
      "Drop 27-token .css themes into your themes folder to add or override color palettes.",
    );
    section.appendChild(desc);

    const actions = document.createElement("div");
    actions.className = "prefs-actions-row";

    const openBtn = document.createElement("button");
    openBtn.id = "btn-themes-open-folder";
    openBtn.className = "about-btn";
    openBtn.type = "button";
    openBtn.textContent = tr("common.prefs.theme.open_folder", "Open Themes Folder");
    openBtn.addEventListener("click", () => {
      if (typeof opts.onOpenFolder === "function") {
        opts.onOpenFolder();
      } else {
        postIpcFallback("open_themes_folder", {});
      }
    });
    actions.appendChild(openBtn);

    if (opts.showCustomCss) {
      const customCssBtn = document.createElement("button");
      customCssBtn.id = "btn-themes-open-custom-css";
      customCssBtn.className = "about-btn";
      customCssBtn.type = "button";
      customCssBtn.textContent = opts.customCssLabel || "Open custom.css";
      customCssBtn.addEventListener("click", () => {
        if (typeof opts.onOpenCustomCss === "function") {
          opts.onOpenCustomCss();
        } else {
          postIpcFallback("open_custom_css", {});
        }
      });
      actions.appendChild(customCssBtn);
    }

    const exportBtn = document.createElement("button");
    exportBtn.id = "btn-themes-export";
    exportBtn.className = "about-btn";
    exportBtn.type = "button";
    exportBtn.textContent = tr("common.prefs.theme.export_current", "Export Current Theme…");
    exportBtn.addEventListener("click", () => {
      if (typeof opts.onExportCurrent === "function") {
        opts.onExportCurrent();
      } else {
        postIpcFallback("export_theme", {});
      }
    });
    actions.appendChild(exportBtn);

    const reloadBtn = document.createElement("button");
    reloadBtn.id = "btn-themes-reload";
    reloadBtn.className = "about-btn";
    reloadBtn.type = "button";
    reloadBtn.textContent = tr("common.prefs.theme.reload", "Reload Themes");
    reloadBtn.addEventListener("click", () => {
      if (typeof opts.onReload === "function") {
        opts.onReload();
      } else {
        postIpcFallback("reload_themes", {});
      }
      if (!opts.deferReloadStatus) {
        status.textContent = tr("common.prefs.theme.reloaded", "Themes reloaded.");
      }
    });
    actions.appendChild(reloadBtn);

    section.appendChild(actions);

    const status = document.createElement("div");
    status.id = "pref-themes-status";
    status.className = "prefs-notice";
    status.setAttribute("role", "status");
    status.setAttribute("aria-live", "polite");
    section.appendChild(status);

    const warnBox = document.createElement("div");
    warnBox.id = "pref-themes-warnings";
    warnBox.className = "prefs-notice warn hidden";
    warnBox.setAttribute("role", "status");
    renderThemeWarnings(warnBox, opts.warnings);
    section.appendChild(warnBox);

    return {
      element: section,
      updateWarnings: (warnings, statusMessage) => {
        renderThemeWarnings(warnBox, warnings);
        if (typeof statusMessage === "string") {
          status.textContent = statusMessage;
        }
      },
    };
  }

  function buildFontPrefsSection(opts = {}) {
    const showContentFont = Boolean(opts.showContentFont);
    const state = {
      uiFont: normalizeFontPrefValue(opts.uiFont, false),
      contentFont: normalizeFontPrefValue(opts.contentFont, true),
      monoFont: normalizeFontPrefValue(opts.monoFont, false),
      systemFonts: opts.systemFonts || null,
      userFonts: opts.userFonts || null,
      loadingSystemFonts: Boolean(opts.loadingSystemFonts),
    };

    const section = document.createElement("div");
    section.className = "prefs-row prefs-fonts-section";

    const heading = document.createElement("h3");
    heading.className = "prefs-section-title";
    heading.textContent = tr("common.prefs.font.heading", "Fonts");
    section.appendChild(heading);

    const makeRow = (id, labelText, kind, initialVal, onChange) => {
      const wrap = document.createElement("div");
      wrap.className = "prefs-font-field";
      const lbl = document.createElement("label");
      lbl.className = "prefs-row-label";
      lbl.setAttribute("for", id);
      lbl.textContent = labelText;
      const sel = document.createElement("select");
      sel.id = id;
      sel.className = "pop-select";
      sel.setAttribute(`data-pref-font-${kind}`, "select");
      populateFontSelect(sel, kind, initialVal, state);
      sel.addEventListener("change", () => {
        const val = sel.value || "default";
        if (kind === "ui") state.uiFont = val;
        else if (kind === "content") state.contentFont = val;
        else state.monoFont = val;
        if (!opts.controlled && typeof onChange === "function") {
          onChange(val);
        }
      });
      wrap.appendChild(lbl);
      wrap.appendChild(sel);
      section.appendChild(wrap);
      return sel;
    };

    const uiSelect = makeRow(
      "pref-ui-font",
      tr("common.prefs.font.ui_label", "UI Font"),
      "ui",
      state.uiFont,
      opts.onUiFontChange,
    );
    const contentSelect = showContentFont
      ? makeRow(
          "pref-content-font",
          tr("common.prefs.font.content_label", "Content / Reading Font"),
          "content",
          state.contentFont,
          opts.onContentFontChange,
        )
      : null;
    const monoSelect = makeRow(
      "pref-mono-font",
      tr("common.prefs.font.mono_label", "Monospace Font"),
      "mono",
      state.monoFont,
      opts.onMonoFontChange,
    );

    const desc = document.createElement("p");
    desc.className = "prefs-desc";
    desc.textContent = tr(
      "common.prefs.font.description",
      "Drop .woff2, .ttf, or .otf files into your fonts folder to use portable custom fonts.",
    );
    section.appendChild(desc);

    const actions = document.createElement("div");
    actions.className = "prefs-actions-row";

    const openBtn = document.createElement("button");
    openBtn.id = "btn-fonts-open-folder";
    openBtn.className = "about-btn";
    openBtn.type = "button";
    openBtn.textContent = tr("common.prefs.font.open_folder", "Open Fonts Folder");
    openBtn.addEventListener("click", () => {
      if (typeof opts.onOpenFontsFolder === "function") {
        opts.onOpenFontsFolder();
      } else {
        postIpcFallback("open_fonts_folder", {});
      }
    });
    actions.appendChild(openBtn);

    const reloadBtn = document.createElement("button");
    reloadBtn.id = "btn-fonts-reload";
    reloadBtn.className = "about-btn";
    reloadBtn.type = "button";
    reloadBtn.textContent = tr("common.prefs.font.reload", "Reload Fonts");
    reloadBtn.addEventListener("click", () => {
      if (typeof opts.onReloadFonts === "function") {
        opts.onReloadFonts();
      } else {
        postIpcFallback("reload_fonts", {});
      }
      if (!opts.deferReloadStatus) {
        status.textContent = tr("common.prefs.font.reloaded", "Fonts reloaded.");
      }
    });
    actions.appendChild(reloadBtn);

    section.appendChild(actions);

    const status = document.createElement("div");
    status.id = "pref-fonts-status";
    status.className = "prefs-notice";
    status.setAttribute("role", "status");
    status.setAttribute("aria-live", "polite");
    section.appendChild(status);

    const warnBox = document.createElement("div");
    warnBox.id = "pref-fonts-warnings";
    warnBox.className = "prefs-notice warn hidden";
    warnBox.setAttribute("role", "status");
    renderFontWarnings(warnBox, state.userFonts?.warnings);
    section.appendChild(warnBox);

    return {
      element: section,
      getUiFont: () => uiSelect.value || "default",
      getContentFont: () => (contentSelect ? contentSelect.value || "default" : "default"),
      getMonoFont: () => monoSelect.value || "default",
      updateLists: (next = {}) => {
        if (Object.hasOwn(next, "systemFonts")) state.systemFonts = next.systemFonts;
        if (Object.hasOwn(next, "userFonts")) state.userFonts = next.userFonts;
        if (Object.hasOwn(next, "loadingSystemFonts")) {
          state.loadingSystemFonts = Boolean(next.loadingSystemFonts);
        }
        if (typeof next.uiFont === "string")
          state.uiFont = normalizeFontPrefValue(next.uiFont, false);
        else state.uiFont = uiSelect.value || state.uiFont;
        if (contentSelect) {
          if (typeof next.contentFont === "string") {
            state.contentFont = normalizeFontPrefValue(next.contentFont, true);
          } else {
            state.contentFont = contentSelect.value || state.contentFont;
          }
        }
        if (typeof next.monoFont === "string") {
          state.monoFont = normalizeFontPrefValue(next.monoFont, false);
        } else {
          state.monoFont = monoSelect.value || state.monoFont;
        }
        populateFontSelect(uiSelect, "ui", state.uiFont, state);
        if (contentSelect) {
          populateFontSelect(contentSelect, "content", state.contentFont, state);
        }
        populateFontSelect(monoSelect, "mono", state.monoFont, state);
        renderFontWarnings(warnBox, state.userFonts?.warnings);
        if (typeof next.statusMessage === "string") {
          status.textContent = next.statusMessage;
        }
      },
    };
  }

  function escapeHtml(str) {
    return String(str)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function tr(key, fallback, vars) {
    const i18n = window.CaelI18n;
    if (i18n && typeof i18n.t === "function") {
      const val = i18n.t(key, vars);
      if (typeof val === "string" && val !== key) return val;
    }
    if (typeof fallback === "string" && vars && typeof vars === "object") {
      return fallback.replace(/\{([A-Za-z0-9_]+)\}/g, (match, name) =>
        Object.hasOwn(vars, name) ? String(vars[name]) : match,
      );
    }
    return fallback;
  }

  function safeInt(val, fallback = 0) {
    const n = Math.trunc(Number(val));
    return Number.isFinite(n) ? n : fallback;
  }

  function isSafeExternalUrl(url) {
    if (typeof url !== "string") return false;
    const trimmed = url.trim();
    return /^https?:\/\//i.test(trimmed) || /^mailto:/i.test(trimmed);
  }

  function isSafeIconUrl(url) {
    if (typeof url !== "string") return false;
    const trimmed = url.trim();
    if (!trimmed) return false;
    if (trimmed.startsWith("/") && !trimmed.startsWith("//")) return true;
    return (
      /^(https?:|cael:|caelapp:)/i.test(trimmed) ||
      /^data:image\/(png|jpeg|webp);base64,/i.test(trimmed)
    );
  }

  function prefersReducedMotion() {
    return (
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    );
  }

  function ensureElement(id, createFn, parentSelector) {
    let el = document.getElementById(id);
    if (el) return el;
    el = createFn();
    el.id = id;
    const parent =
      (parentSelector ? document.querySelector(parentSelector) : null) ||
      document.getElementById("app-root") ||
      document.body;
    if (parent) parent.appendChild(el);
    return el;
  }

  function announce(message) {
    if (!message) return;
    const el = ensureElement("sr-announcer", () => {
      const div = document.createElement("div");
      div.className = "sr-only";
      div.setAttribute("role", "status");
      div.setAttribute("aria-live", "polite");
      div.setAttribute("aria-atomic", "true");
      return div;
    });
    if (!el) return;
    if (announceTimer) {
      clearTimeout(announceTimer);
      announceTimer = 0;
    }
    el.textContent = "";
    announceTimer = setTimeout(() => {
      announceTimer = 0;
      el.textContent = String(message);
    }, 30);
  }

  function safeFocusFallback(fallback) {
    if (fallback && fallback instanceof HTMLElement && fallback.isConnected) {
      return fallback;
    }
    if (typeof fallback === "string") {
      const bySel = document.querySelector(fallback);
      if (bySel instanceof HTMLElement) return bySel;
    }
    return (
      document.querySelector('[role="main"]') ||
      document.getElementById("main-content") ||
      document.getElementById("reader-pane") ||
      document.getElementById("empty-state") ||
      document.body
    );
  }

  function restoreFocusTarget(target, fallback) {
    const resolved =
      target && target instanceof HTMLElement && target.isConnected && target !== document.body
        ? target
        : safeFocusFallback(fallback);
    if (resolved && typeof resolved.focus === "function") {
      resolved.focus({ preventScroll: true });
    }
  }

  function getFocusableElements(root) {
    if (!root) return [];
    const selector =
      'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
    return Array.from(root.querySelectorAll(selector)).filter((el) => {
      if (el.tabIndex < 0) return false;
      if (el.closest(".hidden")) return false;
      return el.getClientRects().length > 0;
    });
  }

  function collectOpenModals(opts = {}) {
    const set = new Set();
    if (Array.isArray(opts.modalIds)) {
      opts.modalIds.forEach((id) => {
        const el = document.getElementById(id);
        if (el && !el.classList.contains("hidden")) set.add(el);
      });
    }
    const sel = opts.modalSelector || '[aria-modal="true"]';
    document.querySelectorAll(sel).forEach((el) => {
      if (!el.classList.contains("hidden")) set.add(el);
    });
    if (activeModalEl && !activeModalEl.classList.contains("hidden") && !set.has(activeModalEl)) {
      set.add(activeModalEl);
    }
    return Array.from(set);
  }

  function setNodeInertState(el, inert) {
    if (!el || !(el instanceof HTMLElement)) return;
    if (inert) {
      el.inert = true;
      if (!el.hasAttribute("aria-hidden")) {
        el.setAttribute("aria-hidden", "true");
        inertHiddenMarked.add(el);
      }
    } else {
      el.inert = false;
      if (inertHiddenMarked.has(el)) {
        el.removeAttribute("aria-hidden");
        inertHiddenMarked.delete(el);
      }
    }
  }

  function isAnnouncerElement(el) {
    return (
      el.id === "sr-announcer" || (el.hasAttribute("aria-live") && el.classList.contains("sr-only"))
    );
  }

  function syncModalBackgroundInert(opts = {}) {
    const rootEl =
      opts.rootEl instanceof HTMLElement
        ? opts.rootEl
        : (opts.rootSelector ? document.querySelector(opts.rootSelector) : null) ||
          document.getElementById("app-root") ||
          document.body;
    const openModals = collectOpenModals(opts);
    const topModal =
      activeModalEl && !activeModalEl.classList.contains("hidden")
        ? activeModalEl
        : openModals.length > 0
          ? openModals[openModals.length - 1]
          : null;
    const anyModalOpen = Boolean(topModal);

    if (rootEl) {
      Array.from(rootEl.children).forEach((child) => {
        if (!(child instanceof HTMLElement)) return;
        if (isAnnouncerElement(child)) return;
        if (openModals.includes(child)) {
          setNodeInertState(child, anyModalOpen && child !== topModal);
          return;
        }
        if (topModal && child.contains(topModal)) {
          setNodeInertState(child, false);
          let cur = topModal;
          while (cur && cur !== child && cur.parentElement) {
            const parent = cur.parentElement;
            Array.from(parent.children).forEach((sib) => {
              if (!(sib instanceof HTMLElement)) return;
              if (sib === cur || isAnnouncerElement(sib)) return;
              if (openModals.includes(sib)) {
                setNodeInertState(sib, sib !== topModal);
              } else {
                setNodeInertState(sib, anyModalOpen);
              }
            });
            cur = parent;
          }
          return;
        }
        setNodeInertState(child, anyModalOpen);
      });
    }

    if (rootEl && rootEl !== document.body && document.body) {
      Array.from(document.body.children).forEach((child) => {
        if (!(child instanceof HTMLElement)) return;
        if (child === rootEl || child.contains(rootEl) || isAnnouncerElement(child)) return;
        if (openModals.includes(child)) {
          setNodeInertState(child, anyModalOpen && child !== topModal);
        } else if (topModal && child.contains(topModal)) {
          setNodeInertState(child, false);
        } else {
          setNodeInertState(child, anyModalOpen);
        }
      });
    }

    openModals.forEach((m) => {
      setNodeInertState(m, anyModalOpen && m !== topModal);
    });
  }

  function activateModal(modalEl, initialFocusSelector, opts = {}) {
    if (!modalEl) return;
    if (
      !opts.preserveReturnFocus &&
      !activeModalEl &&
      document.activeElement instanceof HTMLElement &&
      document.activeElement !== document.body
    ) {
      modalReturnFocus = document.activeElement;
    }
    if (activeModalKeyHandler) {
      document.removeEventListener("keydown", activeModalKeyHandler, true);
      activeModalKeyHandler = null;
    }
    const existingIdx = modalStack.indexOf(modalEl);
    if (existingIdx >= 0) modalStack.splice(existingIdx, 1);
    modalStack.push(modalEl);
    activeModalEl = modalEl;
    syncModalBackgroundInert(opts);

    activeModalKeyHandler = (e) => {
      if (!activeModalEl || activeModalEl.classList.contains("hidden")) return;
      if (e.key === "Escape" && !e.ctrlKey && !e.altKey && !e.metaKey) {
        if (activeModalEl.id === "app-dialog-modal") {
          e.preventDefault();
          e.stopPropagation();
          closeAppDialog(activeAppDialogCancelId);
          return;
        }
        if (activeModalEl.id === "palette-modal") {
          e.preventDefault();
          e.stopPropagation();
          closeCommandPalette(true);
          return;
        }
        if (activeModalEl.id === "prefs-modal") {
          e.preventDefault();
          e.stopPropagation();
          closePrefsModal(true);
          return;
        }
        if (activeModalEl.id === "about-modal") {
          e.preventDefault();
          e.stopPropagation();
          closeAboutModal(true);
          return;
        }
        if (typeof opts.onEscape === "function") {
          e.preventDefault();
          e.stopPropagation();
          opts.onEscape(e);
          return;
        }
      }
      if (e.key !== "Tab") return;
      const focusables = getFocusableElements(activeModalEl);
      if (focusables.length === 0) {
        e.preventDefault();
        return;
      }
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      const cur = document.activeElement;
      if (!activeModalEl.contains(cur)) {
        e.preventDefault();
        first.focus();
        return;
      }
      if (e.shiftKey && cur === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && cur === last) {
        e.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", activeModalKeyHandler, true);

    requestAnimationFrame(() => {
      if (!activeModalEl || activeModalEl !== modalEl || modalEl.classList.contains("hidden")) {
        return;
      }
      const preferred = initialFocusSelector ? modalEl.querySelector(initialFocusSelector) : null;
      const target = preferred || getFocusableElements(modalEl)[0];
      if (target && typeof target.focus === "function") {
        target.focus();
      } else {
        modalEl.setAttribute("tabindex", "-1");
        modalEl.focus();
      }
    });
  }

  function deactivateModal(modalEl, restoreFocus = true, opts = {}) {
    const stackIdx = modalStack.indexOf(modalEl);
    if (stackIdx >= 0) modalStack.splice(stackIdx, 1);
    for (let i = modalStack.length - 1; i >= 0; i--) {
      const m = modalStack[i];
      if (!m || !m.isConnected || m.classList.contains("hidden")) {
        modalStack.splice(i, 1);
      }
    }
    if (activeModalEl === modalEl) {
      if (activeModalKeyHandler) {
        document.removeEventListener("keydown", activeModalKeyHandler, true);
        activeModalKeyHandler = null;
      }
      activeModalEl = null;
    }
    const openModals = collectOpenModals(opts);
    const nextModal =
      modalStack.length > 0
        ? modalStack[modalStack.length - 1]
        : openModals.length > 0
          ? openModals[openModals.length - 1]
          : null;
    if (nextModal) {
      activateModal(nextModal, null, {
        ...opts,
        preserveReturnFocus: true,
      });
      return;
    }
    syncModalBackgroundInert(opts);
    if (modalReturnFocus) {
      const target = modalReturnFocus;
      modalReturnFocus = null;
      if (restoreFocus) {
        restoreFocusTarget(target, opts.fallbackFocus);
      }
    }
  }

  function postIpcFallback(action, payload) {
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(JSON.stringify({ action, ...payload }));
    }
  }

  function copyDialogTextToClipboard(text, onOk, onErr) {
    const fallback = () => {
      try {
        const ta = document.createElement("textarea");
        ta.value = text;
        ta.setAttribute("readonly", "");
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        const ok = document.execCommand("copy");
        ta.remove();
        if (ok) {
          onOk?.();
        } else {
          onErr?.();
        }
      } catch (_err) {
        onErr?.();
      }
    };
    if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
      navigator.clipboard
        .writeText(text)
        .then(() => onOk?.())
        .catch(() => fallback());
    } else {
      fallback();
    }
  }

  // --- App Dialog ---
  function closeAppDialog(choice) {
    const modal = document.getElementById("app-dialog-modal");
    const id = activeAppDialogId;
    const spec = activeAppDialogSpec;
    const onResponse = activeAppDialogOnResponse;
    const resolvedChoice = choice !== undefined ? String(choice) : activeAppDialogCancelId;
    activeAppDialogId = 0;
    activeAppDialogOnResponse = null;
    activeAppDialogSpec = null;

    if (
      resolvedChoice === "copy" &&
      spec &&
      typeof spec.detail === "string" &&
      spec.detail.length > 0
    ) {
      const copiedMsg = tr("common.dialog.external_link_copied", "Link copied to clipboard.");
      const failedMsg = tr("common.dialog.external_link_copy_failed", "Could not copy link.");
      copyDialogTextToClipboard(
        spec.detail,
        () => showToast(copiedMsg),
        () => showToast(failedMsg),
      );
    }

    if (modal && !modal.classList.contains("hidden")) {
      modal.classList.add("hidden");
      modal.innerHTML = "";
      deactivateModal(modal, true);
    }
    if (typeof onResponse === "function") {
      onResponse(resolvedChoice, spec);
    } else if (id > 0) {
      postIpcFallback("dialog_response", { id, choice: resolvedChoice });
    }
    if (pendingAppNotices.length > 0) {
      setTimeout(() => {
        const curModal = document.getElementById("app-dialog-modal");
        if (
          activeAppDialogId === 0 &&
          curModal &&
          curModal.classList.contains("hidden") &&
          pendingAppNotices.length > 0
        ) {
          const next = pendingAppNotices.shift();
          if (next) openAppDialog(next.spec, next.onResponse);
        }
      }, 80);
    }
  }

  function openAppDialog(spec, onResponse) {
    if (!spec || typeof spec !== "object") return;
    const modal = ensureElement("app-dialog-modal", () => {
      const div = document.createElement("div");
      div.className = "cael-modal-backdrop hidden";
      div.setAttribute("aria-modal", "true");
      div.setAttribute("role", "dialog");
      div.setAttribute("aria-labelledby", "app-dialog-title");
      return div;
    });
    const incomingId = Math.max(0, safeInt(spec.id, 0));
    if (incomingId === 0 && activeAppDialogId > 0 && !modal.classList.contains("hidden")) {
      if (pendingAppNotices.length < 8) {
        pendingAppNotices.push({ spec, onResponse });
      }
      return;
    }

    const level =
      spec.level === "error" || spec.level === "warning" || spec.level === "info"
        ? spec.level
        : "info";
    const iconSvg =
      level === "error"
        ? '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M2.343 13.657A8 8 0 1 1 13.658 2.343 8 8 0 0 1 2.343 13.657ZM6.03 4.97a.751.751 0 0 0-1.042.018.751.751 0 0 0-.018 1.042L6.94 8 4.97 9.97a.749.749 0 0 0 .326 1.275.749.749 0 0 0 .734-.215L8 9.06l1.97 1.97a.749.749 0 0 0 1.275-.326.749.749 0 0 0-.215-.734L9.06 8l1.97-1.97a.749.749 0 0 0-.326-1.275.749.749 0 0 0-.734.215L8 6.94Z"/></svg>'
        : level === "warning"
          ? '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M6.457 1.047c.659-1.234 2.427-1.234 3.086 0l6.082 11.378A1.75 1.75 0 0 1 14.082 15H1.918a1.75 1.75 0 0 1-1.543-2.575Zm1.763.707a.25.25 0 0 0-.44 0L1.698 13.132a.25.25 0 0 0 .22.368h12.164a.25.25 0 0 0 .22-.368Zm.53 3.996v2.5a.75.75 0 0 1-1.5 0v-2.5a.75.75 0 0 1 1.5 0ZM9 11a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z"/></svg>'
          : '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M0 8a8 8 0 1 1 16 0A8 8 0 0 1 0 8Zm8-6.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13ZM6.5 7.75A.75.75 0 0 1 7.25 7h1a.75.75 0 0 1 .75.75v2.75h.25a.75.75 0 0 1 0 1.5h-2a.75.75 0 0 1 0-1.5h.25v-2h-.25a.75.75 0 0 1-.75-.75ZM8 6a1 1 0 1 1 0-2 1 1 0 0 1 0 2Z"/></svg>';

    const rawButtons =
      Array.isArray(spec.buttons) && spec.buttons.length > 0
        ? spec.buttons
        : [{ id: "ok", label: tr("common.dialog.close", "Close"), variant: "primary" }];
    const defaultFocusId = String(spec.default_focus_id || rawButtons[0].id || "ok");
    activeAppDialogId = incomingId;
    activeAppDialogCancelId = String(spec.cancel_id || "cancel");
    activeAppDialogOnResponse = typeof onResponse === "function" ? onResponse : null;
    activeAppDialogSpec = spec;

    const buttonsHtml = rawButtons
      .map((btn) => {
        const choiceId = String(btn.id || "ok");
        const label = String(btn.label || tr("common.dialog.close", "Close"));
        const cls =
          btn.variant === "primary"
            ? "about-btn about-btn-primary"
            : btn.variant === "danger"
              ? "about-btn cael-btn-danger"
              : "about-btn";
        const idAttr = choiceId === defaultFocusId ? ' id="app-dialog-default-btn"' : "";
        return `<button class="${cls}"${idAttr} type="button" data-dialog-choice="${escapeHtml(choiceId)}">${escapeHtml(label)}</button>`;
      })
      .join("");

    const detailText = typeof spec.detail === "string" && spec.detail.length > 0 ? spec.detail : "";
    const detailHtml = detailText
      ? `<div class="cael-dialog-detail app-dialog-detail" tabindex="0">${escapeHtml(detailText)}</div>`
      : "";
    const closeDialogLabel = tr("common.a11y.close_dialog", "Close dialog");
    const defaultNoticeTitle = tr("common.dialog.notice_title", "Notice");

    modal.classList.add("cael-modal-backdrop");
    modal.setAttribute("role", level === "error" || level === "warning" ? "alertdialog" : "dialog");
    modal.setAttribute("aria-modal", "true");
    modal.setAttribute("aria-labelledby", "app-dialog-title");
    modal.setAttribute("aria-describedby", "app-dialog-message");
    modal.innerHTML = `
      <div class="cael-modal-card app-dialog-card">
        <div class="app-dialog-header">
          <div class="app-dialog-title-wrap">
            <span class="app-dialog-icon level-${level}" aria-hidden="true">${iconSvg}</span>
            <h2 id="app-dialog-title">${escapeHtml(spec.title || defaultNoticeTitle)}</h2>
          </div>
          <button class="tb-btn" id="app-dialog-close" type="button" title="${escapeHtml(closeDialogLabel)} (Esc)" aria-label="${escapeHtml(closeDialogLabel)}">✕</button>
        </div>
        <p class="app-dialog-message" id="app-dialog-message">${escapeHtml(spec.message || "")}</p>
        ${detailHtml}
        <div class="app-dialog-actions">${buttonsHtml}</div>
      </div>
    `;
    modal.classList.remove("hidden");
    modal.onclick = (e) => {
      if (e.target === modal) closeAppDialog(activeAppDialogCancelId);
    };
    modal.querySelector("#app-dialog-close")?.addEventListener("click", () => {
      closeAppDialog(activeAppDialogCancelId);
    });
    modal.querySelectorAll("[data-dialog-choice]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const choice = btn.getAttribute("data-dialog-choice") || activeAppDialogCancelId;
        closeAppDialog(choice);
      });
    });
    activateModal(modal, "#app-dialog-default-btn");
  }

  // --- Theme Display & Ordering ---
  function themeDisplayName(theme) {
    if (!theme || typeof theme !== "object") {
      return typeof theme === "string" ? theme : "";
    }
    const fallback = String(theme.name || theme.id || "");
    if (theme.is_user) return fallback;
    const id = typeof theme.id === "string" ? theme.id : "";
    if (id === "default") {
      return tr("common.theme.default", fallback || "Default");
    }
    if (id === "high-contrast") {
      return tr("common.theme.high_contrast", fallback || "High Contrast");
    }
    return fallback;
  }

  function orderThemes(themes) {
    if (!Array.isArray(themes)) return [];
    const list = themes.filter((t) => t && typeof t === "object" && typeof t.id === "string");
    const locale = window.CaelI18n?.getLocale?.() || "en-US";
    let collator = null;
    if (typeof Intl !== "undefined" && typeof Intl.Collator === "function") {
      try {
        collator = new Intl.Collator(locale, { sensitivity: "base", numeric: true });
      } catch (_err) {
        collator = null;
      }
    }
    return list.slice().sort((a, b) => {
      const aDef = a.id === "default";
      const bDef = b.id === "default";
      if (aDef !== bDef) return aDef ? -1 : 1;
      const aUser = Boolean(a.is_user);
      const bUser = Boolean(b.is_user);
      if (aUser !== bUser) return aUser ? 1 : -1;
      const la = themeDisplayName(a);
      const lb = themeDisplayName(b);
      if (collator) return collator.compare(la, lb);
      return la.localeCompare(lb);
    });
  }

  // --- Preferences Modal ---
  function orderPrefsCategories(categories) {
    if (!Array.isArray(categories)) return [];
    const list = categories.filter((c) => c && typeof c.id === "string");
    const locale = window.CaelI18n?.getLocale?.() || "en-US";
    let collator = null;
    if (typeof Intl !== "undefined" && typeof Intl.Collator === "function") {
      try {
        collator = new Intl.Collator(locale, { sensitivity: "base", numeric: true });
      } catch (_err) {
        collator = null;
      }
    }
    return list.slice().sort((a, b) => {
      const la = String(a.label || a.id);
      const lb = String(b.label || b.id);
      if (collator) return collator.compare(la, lb);
      return la.localeCompare(lb);
    });
  }

  function orderLocales(locales, localeTag) {
    if (!Array.isArray(locales)) return [];
    const list = locales.filter((entry) => entry && typeof entry.code === "string");
    const loc =
      typeof localeTag === "string" && localeTag.trim()
        ? localeTag.trim()
        : window.CaelI18n?.getLocale?.() || "en-US";
    let collator = null;
    if (typeof Intl !== "undefined" && typeof Intl.Collator === "function") {
      try {
        collator = new Intl.Collator(loc, { sensitivity: "base", numeric: true });
      } catch (_err) {
        collator = null;
      }
    }
    return list.slice().sort((a, b) => {
      const la = String(a.native_name || a.name || a.code);
      const lb = String(b.native_name || b.name || b.code);
      const cmp = collator ? collator.compare(la, lb) : la.localeCompare(lb);
      return cmp !== 0 ? cmp : a.code.localeCompare(b.code);
    });
  }

  function resolveLocaleNativeName(availableLocales, code) {
    if (!code) return "";
    const target = String(code).toLowerCase();
    const exact = availableLocales.find(
      (entry) => entry && typeof entry.code === "string" && entry.code.toLowerCase() === target,
    );
    if (exact) return String(exact.native_name || exact.name || exact.code);
    const base = target.split("-")[0];
    if (base) {
      const prefix = availableLocales.find(
        (entry) =>
          entry &&
          typeof entry.code === "string" &&
          entry.code.toLowerCase().split("-")[0] === base,
      );
      if (prefix) return String(prefix.native_name || prefix.name || prefix.code);
    }
    return String(code);
  }

  function buildLanguagePrefsCategory(opts = {}) {
    return {
      id: "language",
      icon: "globe",
      label: tr("common.prefs.language.tab", "Language"),
      render: (panel) => {
        const i18nPayload = window.CaelI18n?.getPayload?.() || {};
        const configLanguage = String(
          opts.configLanguage ?? i18nPayload.config_language ?? "system",
        );
        const activeLocale = String(
          opts.activeLocale ??
            i18nPayload.active_locale ??
            window.CaelI18n?.getLocale?.() ??
            "en-US",
        );
        const systemLocale = String(opts.systemLocale ?? i18nPayload.system_locale ?? "en-US");
        const availableLocales = Array.isArray(opts.availableLocales)
          ? opts.availableLocales
          : Array.isArray(i18nPayload.available_locales)
            ? i18nPayload.available_locales
            : [];
        const localesDirDisplay = String(
          opts.localesDirDisplay ?? i18nPayload.locales_dir_display ?? "",
        );
        const sharedLocalesDirDisplay = String(
          opts.sharedLocalesDirDisplay ?? i18nPayload.shared_locales_dir_display ?? "",
        );
        const loadWarnings = Array.isArray(opts.loadWarnings)
          ? opts.loadWarnings
          : Array.isArray(i18nPayload.load_warnings)
            ? i18nPayload.load_warnings
            : [];

        panel.textContent = "";

        const heading = document.createElement("h3");
        heading.className = "prefs-section-title";
        heading.textContent = tr("common.prefs.language.heading", "Language");
        panel.appendChild(heading);

        const row = document.createElement("div");
        row.className = "prefs-row";

        const label = document.createElement("label");
        label.className = "prefs-row-label";
        label.setAttribute("for", "pref-language-select");
        label.textContent = tr("common.prefs.language.label", "Display language");
        row.appendChild(label);

        const select = document.createElement("select");
        select.id = "pref-language-select";
        select.className = "pop-select";
        select.setAttribute("data-pref-language", "select");

        const resolvedSystemName = resolveLocaleNativeName(availableLocales, systemLocale);
        const sysOpt = document.createElement("option");
        sysOpt.value = "system";
        sysOpt.textContent = tr(
          "common.prefs.language.system_default",
          "System default ({locale})",
          { locale: resolvedSystemName },
        );
        select.appendChild(sysOpt);

        let langCollator = null;
        if (typeof Intl !== "undefined" && typeof Intl.Collator === "function") {
          try {
            langCollator = new Intl.Collator(activeLocale, { sensitivity: "base", numeric: true });
          } catch (_err) {
            langCollator = null;
          }
        }
        const customBadge = tr("common.prefs.language.badge_custom", "Custom");
        const modifiedBadge = tr("common.prefs.language.badge_modified", "Modified");
        const orderedLocales = availableLocales
          .filter((entry) => entry && typeof entry.code === "string")
          .map((entry) => {
            const nativeName = String(entry.native_name || entry.name || entry.code);
            let suffix = "";
            if (entry.source === "custom") {
              suffix = ` (${customBadge})`;
            } else if (entry.source === "modified") {
              suffix = ` (${modifiedBadge})`;
            }
            return { entry, label: `${nativeName}${suffix}` };
          })
          .sort((a, b) => {
            const cmp = langCollator
              ? langCollator.compare(a.label, b.label)
              : a.label.localeCompare(b.label);
            return cmp !== 0 ? cmp : a.entry.code.localeCompare(b.entry.code);
          });

        orderedLocales.forEach(({ entry, label: optLabel }) => {
          const opt = document.createElement("option");
          opt.value = entry.code;
          opt.textContent = optLabel;
          select.appendChild(opt);
        });

        const hasMatch = Array.from(select.options).some(
          (opt) => opt.value.toLowerCase() === configLanguage.toLowerCase(),
        );
        if (hasMatch) {
          const exactOpt = Array.from(select.options).find(
            (opt) => opt.value.toLowerCase() === configLanguage.toLowerCase(),
          );
          select.value = exactOpt ? exactOpt.value : "system";
        } else {
          select.value = "system";
        }
        row.appendChild(select);

        const desc = document.createElement("p");
        desc.className = "prefs-desc";
        desc.textContent = tr(
          "common.prefs.language.description",
          "Changes apply across windows after reloading. Drop customized .json catalogs into your locales folder to override or add languages.",
        );
        row.appendChild(desc);

        if (localesDirDisplay) {
          const dirWrap = document.createElement("div");
          dirWrap.className = "prefs-desc";
          const codeEl = document.createElement("code");
          codeEl.className = "cael-ltr-isolate";
          codeEl.textContent = localesDirDisplay;
          dirWrap.appendChild(codeEl);
          row.appendChild(dirWrap);
        }

        if (sharedLocalesDirDisplay && sharedLocalesDirDisplay !== localesDirDisplay) {
          const sharedWrap = document.createElement("div");
          sharedWrap.className = "prefs-desc";
          const codeEl = document.createElement("code");
          codeEl.className = "cael-ltr-isolate";
          codeEl.textContent = sharedLocalesDirDisplay;
          sharedWrap.appendChild(codeEl);
          row.appendChild(sharedWrap);
        }

        const actions = document.createElement("div");
        actions.className = "prefs-actions-row";

        const openFolderBtn = document.createElement("button");
        openFolderBtn.id = "btn-lang-open-folder";
        openFolderBtn.className = "about-btn";
        openFolderBtn.type = "button";
        openFolderBtn.setAttribute("data-pref-language", "open-folder");
        openFolderBtn.textContent = tr("common.prefs.language.open_folder", "Open Locales Folder");
        actions.appendChild(openFolderBtn);

        const exportTemplateBtn = document.createElement("button");
        exportTemplateBtn.id = "btn-lang-export-template";
        exportTemplateBtn.className = "about-btn";
        exportTemplateBtn.type = "button";
        exportTemplateBtn.setAttribute("data-pref-language", "export-template");
        exportTemplateBtn.textContent = tr(
          "common.prefs.language.export_template",
          "Export Translation Template…",
        );
        actions.appendChild(exportTemplateBtn);

        const exportCurrentBtn = document.createElement("button");
        exportCurrentBtn.id = "btn-lang-export-current";
        exportCurrentBtn.className = "about-btn";
        exportCurrentBtn.type = "button";
        exportCurrentBtn.setAttribute("data-pref-language", "export-current");
        exportCurrentBtn.textContent = tr(
          "common.prefs.language.export_current",
          "Export Current Locale…",
        );
        actions.appendChild(exportCurrentBtn);

        const reloadBtn = document.createElement("button");
        reloadBtn.id = "btn-lang-reload";
        reloadBtn.className = "about-btn";
        reloadBtn.type = "button";
        reloadBtn.setAttribute("data-pref-language", "reload");
        reloadBtn.textContent = tr("common.prefs.language.reload", "Reload Locales");
        actions.appendChild(reloadBtn);

        row.appendChild(actions);

        const status = document.createElement("div");
        status.id = "pref-language-status";
        status.className = "prefs-notice";
        status.setAttribute("role", "status");
        status.setAttribute("aria-live", "polite");
        row.appendChild(status);

        if (loadWarnings.length > 0) {
          const warnBox = document.createElement("div");
          warnBox.className = "prefs-notice warn";
          warnBox.setAttribute("role", "status");
          const warnTitle = document.createElement("strong");
          warnTitle.textContent = tr("common.prefs.language.warnings_title", "Locale warnings");
          warnBox.appendChild(warnTitle);
          const list = document.createElement("ul");
          loadWarnings.forEach((w) => {
            if (!w || typeof w !== "object") return;
            const li = document.createElement("li");
            if (typeof w.file === "string" && w.file) {
              const fileEl = document.createElement("span");
              fileEl.className = "cael-ltr-isolate";
              fileEl.textContent = w.file;
              li.appendChild(fileEl);
              li.appendChild(document.createTextNode(": "));
            }
            li.appendChild(document.createTextNode(String(w.message || "")));
            list.appendChild(li);
          });
          warnBox.appendChild(list);
          row.appendChild(warnBox);
        }

        panel.appendChild(row);

        select.addEventListener("change", () => {
          const nextLang = select.value || "system";
          const selectedOption = select.options[select.selectedIndex];
          const chosenLabel = selectedOption ? selectedOption.textContent : nextLang;
          if (typeof opts.onChange === "function") {
            opts.onChange(nextLang);
          } else {
            postIpcFallback("set_language", { language: nextLang });
          }
          status.textContent = tr(
            "common.prefs.language.changed",
            "Language updated to {language}.",
            { language: chosenLabel },
          );
        });

        openFolderBtn.addEventListener("click", () => {
          if (typeof opts.onOpenFolder === "function") {
            opts.onOpenFolder();
          } else {
            postIpcFallback("open_locales_folder", {});
          }
        });

        exportTemplateBtn.addEventListener("click", () => {
          if (typeof opts.onExportTemplate === "function") {
            opts.onExportTemplate();
          } else {
            postIpcFallback("export_locale_template", { mode: "english" });
          }
        });

        exportCurrentBtn.addEventListener("click", () => {
          const currentLocale =
            typeof window.CaelI18n?.getLocale === "function"
              ? window.CaelI18n.getLocale()
              : activeLocale;
          if (typeof opts.onExportCurrent === "function") {
            opts.onExportCurrent(currentLocale);
          } else {
            postIpcFallback("export_locale_template", { mode: "current" });
          }
        });

        reloadBtn.addEventListener("click", () => {
          if (typeof opts.onReload === "function") {
            opts.onReload();
          } else {
            postIpcFallback("reload_locales", {});
          }
          status.textContent = tr("common.prefs.language.reloaded", "Locales reloaded.");
        });
      },
    };
  }

  function capturePrefsFocusSelector(modal) {
    const active = document.activeElement;
    if (!(active instanceof HTMLElement) || !modal.contains(active)) return null;
    if (active.id) return `#${CSS.escape(active.id)}`;
    const tabAttr = active.getAttribute("data-prefs-tab");
    if (tabAttr) return `[data-prefs-tab="${CSS.escape(tabAttr)}"]`;
    for (const attr of Array.from(active.attributes)) {
      if (attr.name.startsWith("data-pref-") && attr.value) {
        return `[${attr.name}="${CSS.escape(attr.value)}"]`;
      }
    }
    return null;
  }

  function closePrefsModal(restoreFocus = true) {
    const modal = document.getElementById("prefs-modal");
    const onClose = prefsState?.onClose;
    prefsState = null;
    if (!modal) return;
    const wasOpen = !modal.classList.contains("hidden");
    modal.classList.add("hidden");
    modal.innerHTML = "";
    if (wasOpen) deactivateModal(modal, restoreFocus);
    if (typeof onClose === "function") onClose();
  }

  function renderPrefsModal(isInitialOpen) {
    if (!prefsState) return;
    const modal = ensureElement("prefs-modal", () => {
      const div = document.createElement("div");
      div.className = "cael-modal-backdrop hidden";
      div.setAttribute("aria-modal", "true");
      div.setAttribute("role", "dialog");
      div.setAttribute("aria-labelledby", "prefs-modal-title");
      return div;
    });
    const restoreSelector = isInitialOpen ? null : capturePrefsFocusSelector(modal);
    const categories = prefsState.categories;
    if (categories.length === 0) return;
    if (!categories.some((c) => c.id === prefsState.activeTab)) {
      prefsState.activeTab = categories[0].id;
    }

    const activeCat = categories.find((c) => c.id === prefsState.activeTab) || categories[0];
    const navHtml = categories
      .map((c) => {
        const isCur = c.id === activeCat.id;
        const iconSvg =
          typeof c.icon === "string" && Object.hasOwn(ICONS, c.icon) ? ICONS[c.icon] : "";
        const iconHtml = iconSvg
          ? `<span class="prefs-nav-icon" aria-hidden="true">${iconSvg}</span>`
          : "";
        return `<button class="prefs-nav-btn ${isCur ? "active cael-active" : ""}" data-prefs-tab="${escapeHtml(c.id)}" type="button" ${isCur ? 'aria-current="page"' : ""}>${iconHtml}<span class="prefs-nav-label">${escapeHtml(c.label || c.id)}</span></button>`;
      })
      .join("");

    const closePrefsLabel = tr("common.a11y.close_preferences", "Close preferences");
    const prefSectionsLabel = tr("common.a11y.pref_sections", "Preference sections");
    const defaultPrefsTitle = tr("common.prefs.title", "Preferences");

    modal.classList.add("cael-modal-backdrop");
    modal.setAttribute("role", "dialog");
    modal.setAttribute("aria-modal", "true");
    modal.setAttribute("aria-labelledby", "prefs-modal-title");
    modal.innerHTML = `
      <div class="cael-modal-card prefs-card">
        <div class="prefs-header">
          <h2 id="prefs-modal-title">${escapeHtml(prefsState.title || defaultPrefsTitle)}</h2>
          <button class="tb-btn" id="prefs-close" title="${escapeHtml(closePrefsLabel)} (Esc)" aria-label="${escapeHtml(closePrefsLabel)}" type="button">✕</button>
        </div>
        <div class="prefs-body">
          <nav class="prefs-nav" aria-label="${escapeHtml(prefSectionsLabel)}">${navHtml}</nav>
          <div class="prefs-panel" id="prefs-panel"></div>
        </div>
      </div>
    `;
    modal.classList.remove("hidden");

    const panel = modal.querySelector("#prefs-panel");
    const ctx = {
      activeTab: activeCat.id,
      setActiveTab: (id) => {
        if (!prefsState) return;
        prefsState.activeTab = id;
        renderPrefsModal(false);
      },
      rerender: () => {
        renderPrefsModal(false);
      },
      close: (restore = true) => closePrefsModal(restore),
    };

    if (panel) {
      if (typeof activeCat.render === "function") {
        const out = activeCat.render(panel, ctx);
        if (typeof out === "string") {
          panel.innerHTML = out;
        }
      } else if (typeof activeCat.html === "string") {
        panel.innerHTML = activeCat.html;
      }
      if (typeof activeCat.onMount === "function") {
        activeCat.onMount(panel, ctx);
      } else if (typeof activeCat.onBind === "function") {
        activeCat.onBind(panel, ctx);
      }
    }

    modal.onclick = (e) => {
      if (e.target === modal) closePrefsModal(true);
    };
    modal.querySelector("#prefs-close")?.addEventListener("click", () => closePrefsModal(true));

    const navButtons = Array.from(modal.querySelectorAll("[data-prefs-tab]"));
    navButtons.forEach((btn, idx) => {
      btn.addEventListener("click", () => {
        if (!prefsState) return;
        prefsState.activeTab = btn.getAttribute("data-prefs-tab") || categories[0].id;
        renderPrefsModal(false);
      });
      btn.addEventListener("keydown", (e) => {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          navButtons[(idx + 1) % navButtons.length]?.focus();
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          navButtons[(idx - 1 + navButtons.length) % navButtons.length]?.focus();
        } else if (e.key === "Home") {
          e.preventDefault();
          navButtons[0]?.focus();
        } else if (e.key === "End") {
          e.preventDefault();
          navButtons[navButtons.length - 1]?.focus();
        }
      });
    });

    if (isInitialOpen) {
      activateModal(modal, "#prefs-close");
    } else if (restoreSelector) {
      const target = modal.querySelector(restoreSelector);
      if (target && !target.disabled && typeof target.focus === "function") {
        target.focus({ preventScroll: true });
      }
    }
  }

  function openPrefsModal(opts = {}) {
    const categories = orderPrefsCategories(opts.categories || []);
    const activeTab = opts.activeTab || (categories[0] ? categories[0].id : "appearance");
    const modal = document.getElementById("prefs-modal");
    const alreadyOpen = Boolean(modal && !modal.classList.contains("hidden"));
    const isInitialOpen = !(opts.preserveFocus === true && alreadyOpen);
    prefsState = {
      title: opts.title || tr("common.prefs.title", "Preferences"),
      categories,
      activeTab,
      onClose: opts.onClose,
    };
    renderPrefsModal(isInitialOpen);
  }

  // --- About Modal ---
  function stopUpdateCooldownTimer() {
    if (updateCooldownTimer) {
      clearInterval(updateCooldownTimer);
      updateCooldownTimer = 0;
    }
  }

  function syncUpdateButtonState(modal) {
    if (!modal) return;
    const btn = modal.querySelector("#btn-check-updates");
    if (!btn) return;
    if (updateCheckInFlight) {
      stopUpdateCooldownTimer();
      btn.disabled = true;
      btn.textContent = tr("common.about.checking", "Checking…");
      return;
    }
    const remMs = updateCooldownUntil - Date.now();
    if (remMs > 0) {
      const remSecs = Math.ceil(remMs / 1000);
      btn.disabled = true;
      btn.textContent = tr("common.about.checked_wait", "Checked (wait {seconds}s)", {
        seconds: remSecs,
      });
      if (!updateCooldownTimer) {
        updateCooldownTimer = setInterval(() => {
          const openModal = document.getElementById("about-modal");
          if (!openModal || openModal.classList.contains("hidden")) {
            stopUpdateCooldownTimer();
            return;
          }
          syncUpdateButtonState(openModal);
        }, 1000);
      }
      return;
    }
    stopUpdateCooldownTimer();
    btn.disabled = false;
    btn.textContent = tr("common.about.check_updates", "Check for Updates…");
  }

  function renderUpdateStatus(modal, res) {
    const statusBox = modal.querySelector("#about-update-status");
    if (!statusBox || !res) return;

    const statusClass =
      res.status === "update_available"
        ? "about-update-status status-available"
        : res.status === "error"
          ? "about-update-status status-error"
          : "about-update-status";
    statusBox.className = statusClass;

    if (res.status === "update_available" && isSafeExternalUrl(res.release_url)) {
      const relUrl = res.release_url.trim();
      const availMsg = res.message || tr("common.about.update_available", "Update available.");
      const viewReleaseLabel = tr("common.about.view_release", "View Release on GitHub");
      statusBox.innerHTML = `
        <span>${escapeHtml(availMsg)}</span>
        <div><button class="about-btn about-btn-primary" id="btn-open-release" type="button" title="${escapeHtml(relUrl)}">${escapeHtml(viewReleaseLabel)}</button></div>
      `;
      statusBox.querySelector("#btn-open-release")?.addEventListener("click", () => {
        if (aboutState && typeof aboutState.onOpenUrl === "function") {
          aboutState.onOpenUrl(relUrl);
        } else {
          postIpcFallback("open_external", { url: relUrl });
        }
      });
    } else {
      statusBox.textContent =
        res.message || tr("common.about.update_finished", "Update check finished.");
    }
  }

  function closeAboutModal(restoreFocus = true) {
    stopUpdateCooldownTimer();
    const modal = document.getElementById("about-modal");
    const onClose = aboutState?.onClose;
    aboutState = null;
    if (!modal) return;
    const wasOpen = !modal.classList.contains("hidden");
    modal.classList.add("hidden");
    modal.innerHTML = "";
    if (wasOpen) deactivateModal(modal, restoreFocus);
    if (typeof onClose === "function") onClose();
  }

  function openAboutModal(opts = {}) {
    const modal = ensureElement("about-modal", () => {
      const div = document.createElement("div");
      div.className = "cael-modal-backdrop hidden";
      div.setAttribute("aria-modal", "true");
      div.setAttribute("role", "dialog");
      div.setAttribute("aria-labelledby", "about-modal-title");
      return div;
    });
    aboutState = opts;
    const OFFICIAL_MIT_LICENSE_URL = "https://opensource.org/license/mit";
    const OFFICIAL_OFL_LICENSE_URL = "https://openfontlicense.org/";
    const name = String(opts.name || "CaelApp");
    const ver = String(opts.version || "0.1.0");
    const desc = String(opts.description || "");
    const repoUrl = isSafeExternalUrl(opts.repoUrl) ? opts.repoUrl.trim() : "";
    const licenseUrl = isSafeExternalUrl(opts.licenseUrl)
      ? opts.licenseUrl.trim()
      : OFFICIAL_MIT_LICENSE_URL;
    const iconUrl = isSafeIconUrl(opts.iconUrl) ? opts.iconUrl.trim() : "";
    const hasUpdater = typeof opts.onCheckUpdates === "function";

    const iconHtml = iconUrl ? `<img class="about-icon" src="${escapeHtml(iconUrl)}" alt="">` : "";
    const updateLabel = tr("common.about.check_updates", "Check for Updates…");
    const repoLabel = tr("common.about.github_repo", "GitHub Repository");
    const licenseLabel = tr("common.about.license", "License");
    const mitLabel = tr("common.about.mit_license", "MIT License");
    const closeAboutLabel = tr("common.a11y.close_about", "Close about dialog");
    const updateBtnHtml = hasUpdater
      ? `<button class="about-btn about-btn-primary" id="btn-check-updates" type="button">${escapeHtml(updateLabel)}</button>`
      : "";
    const repoBtnHtml = repoUrl
      ? `<button class="about-btn" id="btn-about-repo" type="button" title="${escapeHtml(repoUrl)}">${escapeHtml(repoLabel)}</button>`
      : "";
    const licenseBtnHtml =
      opts.showLicenseButton === true && licenseUrl
        ? `<button class="about-btn" id="btn-about-license" type="button" title="${escapeHtml(licenseUrl)}">${escapeHtml(licenseLabel)}</button>`
        : "";
    const oflLinkHtml = `<a class="about-license-link" id="link-about-ofl" href="${escapeHtml(OFFICIAL_OFL_LICENSE_URL)}" title="${escapeHtml(OFFICIAL_OFL_LICENSE_URL)}">SIL OFL 1.1</a>`;
    const fontsCreditTemplate = escapeHtml(
      tr("common.about.fonts_credit", "Fonts: Atkinson Hyperlegible ({license})"),
    ).replace("{license}", oflLinkHtml);
    const creditsHtml =
      typeof opts.credits === "string" && opts.credits.trim().length > 0
        ? escapeHtml(opts.credits)
        : `<a class="about-license-link" id="link-about-license" href="${escapeHtml(licenseUrl)}" title="${escapeHtml(licenseUrl)}">${escapeHtml(mitLabel)}</a> · ${fontsCreditTemplate}`;

    modal.classList.add("cael-modal-backdrop");
    modal.setAttribute("role", "dialog");
    modal.setAttribute("aria-modal", "true");
    modal.setAttribute("aria-labelledby", "about-modal-title");
    modal.innerHTML = `
      <div class="cael-modal-card about-card">
        <div class="about-header">
          <div class="about-title-row">
            ${iconHtml}
            <h2 class="about-title" id="about-modal-title">${escapeHtml(name)}</h2>
            <span class="about-version">v${escapeHtml(ver)}</span>
          </div>
          <button class="tb-btn" id="about-close" type="button" title="${escapeHtml(closeAboutLabel)} (Esc)" aria-label="${escapeHtml(closeAboutLabel)}">✕</button>
        </div>
        ${desc ? `<p class="about-desc">${escapeHtml(desc)}</p>` : ""}
        <div class="about-actions">
          ${updateBtnHtml}
          ${repoBtnHtml}
          ${licenseBtnHtml}
        </div>
        <div class="about-update-status hidden" id="about-update-status" role="status" aria-atomic="true"></div>
        <div class="about-credits">${creditsHtml}</div>
      </div>
    `;
    modal.classList.remove("hidden");

    const openUrl = (url) => {
      if (!isSafeExternalUrl(url)) return;
      if (typeof opts.onOpenUrl === "function") {
        opts.onOpenUrl(url);
      } else {
        postIpcFallback("open_external", { url });
      }
    };

    modal.onclick = (e) => {
      if (e.target === modal) closeAboutModal(true);
    };
    modal.querySelector("#about-close")?.addEventListener("click", () => closeAboutModal(true));
    modal.querySelector("#btn-about-repo")?.addEventListener("click", () => openUrl(repoUrl));
    modal.querySelector("#btn-about-license")?.addEventListener("click", () => openUrl(licenseUrl));
    modal.querySelector("#link-about-license")?.addEventListener("click", (e) => {
      e.preventDefault();
      openUrl(licenseUrl);
    });
    modal.querySelector("#link-about-ofl")?.addEventListener("click", (e) => {
      e.preventDefault();
      openUrl(OFFICIAL_OFL_LICENSE_URL);
    });
    modal.querySelector("#btn-check-updates")?.addEventListener("click", () => {
      if (updateCheckInFlight || Date.now() < updateCooldownUntil) return;
      updateCheckInFlight = true;
      syncUpdateButtonState(modal);
      const statusBox = modal.querySelector("#about-update-status");
      if (statusBox) {
        statusBox.className = "about-update-status";
        statusBox.textContent = tr("common.about.checking_github", "Checking GitHub Releases…");
      }
      opts.onCheckUpdates();
    });

    if (updateCheckInFlight) {
      const statusBox = modal.querySelector("#about-update-status");
      if (statusBox) {
        statusBox.className = "about-update-status";
        statusBox.textContent = tr("common.about.checking_github", "Checking GitHub Releases…");
      }
    } else if (lastUpdateResult) {
      renderUpdateStatus(modal, lastUpdateResult);
    }
    syncUpdateButtonState(modal);

    const canFocusUpdate = hasUpdater && !updateCheckInFlight && Date.now() >= updateCooldownUntil;
    activateModal(modal, canFocusUpdate ? "#btn-check-updates" : "#about-close");
  }

  function setUpdateResult(res) {
    if (res?.status !== "in_progress") {
      updateCheckInFlight = false;
    }
    if (res && res.status !== "in_progress") {
      lastUpdateResult = res;
      if (res.status !== "not_configured") {
        const uiSecs = Math.min(
          UPDATE_UI_COOLDOWN_MAX_SECS,
          Math.max(5, safeInt(res.retry_after_secs, UPDATE_UI_COOLDOWN_MAX_SECS)),
        );
        updateCooldownUntil = Date.now() + uiSecs * 1000;
      }
    }
    const modal = document.getElementById("about-modal");
    if (!modal || modal.classList.contains("hidden")) return;
    if (res) {
      renderUpdateStatus(modal, res);
    }
    syncUpdateButtonState(modal);
  }

  // --- Command Palette ---
  function scorePaletteMatch(query, title, sub = "") {
    if (!query) return 1;
    const q = query.toLowerCase();
    const t = String(title || "").toLowerCase();
    const s = String(sub || "").toLowerCase();
    if (t === q) return 1000;
    if (t.startsWith(q)) return 800 - t.length;
    if (t.includes(` ${q}`) || t.includes(`/${q}`) || t.includes(`-${q}`)) return 650 - t.length;
    if (t.includes(q)) return 500 - t.indexOf(q);
    if (s.includes(q)) return 320 - s.indexOf(q);
    const hay = `${t} ${s}`;
    let qi = 0;
    let span = 0;
    for (let i = 0; i < hay.length && qi < q.length; i++) {
      if (hay[i] === q[qi]) {
        qi++;
      } else if (qi > 0) {
        span++;
      }
    }
    if (qi === q.length) {
      return Math.max(10, 200 - span);
    }
    return 0;
  }

  function parsePaletteInput(rawQuery) {
    const trimmed = String(rawQuery || "").trim();
    if (trimmed.startsWith("#")) {
      return { mode: "headings", query: trimmed.slice(1).trim() };
    }
    if (trimmed.startsWith("@")) {
      return { mode: "themes", query: trimmed.slice(1).trim() };
    }
    if (trimmed.startsWith(">")) {
      return { mode: "commands", query: trimmed.slice(1).trim() };
    }
    return { mode: "all", query: trimmed };
  }

  function closeCommandPalette(restoreFocus = true) {
    const modal = document.getElementById("palette-modal");
    paletteState = null;
    if (!modal) return;
    const wasOpen = !modal.classList.contains("hidden");
    modal.classList.add("hidden");
    modal.innerHTML = "";
    if (wasOpen) deactivateModal(modal, restoreFocus);
  }

  function renderPaletteResults() {
    const modal = document.getElementById("palette-modal");
    if (!modal || modal.classList.contains("hidden") || !paletteState) return;
    const input = modal.querySelector("#palette-input");
    const list = modal.querySelector("#palette-list");
    const status = modal.querySelector("#palette-status");
    if (!input || !list) return;

    const parsed = parsePaletteInput(input.value);
    const provider = paletteState.provider;
    let rawItems = [];
    if (typeof provider === "function") {
      rawItems = provider(parsed.query, parsed.mode) || [];
    } else if (provider && typeof provider.getItems === "function") {
      rawItems = provider.getItems(parsed.query, parsed.mode) || [];
    } else if (Array.isArray(provider)) {
      rawItems = provider;
    }

    let items = Array.isArray(rawItems) ? rawItems : [];
    const preFiltered = Boolean(provider && typeof provider === "object" && provider.preFiltered);
    if (!preFiltered) {
      if (parsed.mode !== "all") {
        items = items.filter((it) => !it.mode || it.mode === parsed.mode);
      }
      const scored = [];
      items.forEach((it) => {
        const score = scorePaletteMatch(parsed.query, it.title, it.sub);
        if (score > 0) scored.push({ item: it, score });
      });
      if (parsed.query) {
        scored.sort((a, b) => b.score - a.score);
      }
      items = scored.slice(0, 50).map((s) => s.item);
    } else {
      items = items.slice(0, 50);
    }

    paletteState.filtered = items;
    if (paletteState.selectedIndex >= items.length) {
      paletteState.selectedIndex = 0;
    }

    if (items.length === 0) {
      list.innerHTML = `<div class="palette-empty">${escapeHtml(tr("common.palette.no_results", "No matching results."))}</div>`;
      input.removeAttribute("aria-activedescendant");
      if (status)
        status.textContent = tr("common.palette.no_results_status", "No matching results");
      return;
    }

    const defaultCmdBadge = tr("common.palette.badge_cmd", "Cmd");
    list.innerHTML = items
      .map((item, idx) => {
        const selected = idx === paletteState.selectedIndex;
        const badge = item.badge || defaultCmdBadge;
        return `<button class="palette-item ${selected ? "selected cael-active" : ""}" id="pal-opt-${idx}" type="button" role="option" tabindex="-1" aria-selected="${selected ? "true" : "false"}" data-pal-idx="${idx}">
          <span class="palette-item-main">
            <span class="palette-badge">${escapeHtml(badge)}</span>
            <span class="palette-title">${escapeHtml(item.title || "")}</span>
          </span>
          ${item.sub ? `<span class="palette-sub">${escapeHtml(item.sub)}</span>` : ""}
        </button>`;
      })
      .join("");

    const activeOpt = list.querySelector(`#pal-opt-${paletteState.selectedIndex}`);
    if (activeOpt) {
      input.setAttribute("aria-activedescendant", activeOpt.id);
      activeOpt.scrollIntoView({ block: "nearest" });
    }
    if (status) {
      status.textContent = tr(
        "common.palette.result_count",
        items.length === 1 ? "{count} result" : "{count} results",
        { count: items.length },
      );
    }

    list.querySelectorAll(".palette-item").forEach((btn) => {
      btn.addEventListener("click", (e) => {
        if (!paletteState) return;
        const idx = Number(btn.getAttribute("data-pal-idx"));
        const item = paletteState.filtered[idx];
        if (!item) return;
        const restore = item.restoreFocus !== false;
        closeCommandPalette(restore);
        if (typeof item.run === "function") {
          item.run({ ctrlKey: e.ctrlKey, metaKey: e.metaKey, shiftKey: e.shiftKey });
        }
      });
    });
  }

  function updatePaletteSelection(nextIdx) {
    const modal = document.getElementById("palette-modal");
    if (!modal || !paletteState || paletteState.filtered.length === 0) return;
    const len = paletteState.filtered.length;
    paletteState.selectedIndex = ((nextIdx % len) + len) % len;
    const input = modal.querySelector("#palette-input");
    const list = modal.querySelector("#palette-list");
    if (!list) return;
    list.querySelectorAll(".palette-item").forEach((el, idx) => {
      const sel = idx === paletteState.selectedIndex;
      el.classList.toggle("selected", sel);
      el.classList.toggle("cael-active", sel);
      el.setAttribute("aria-selected", sel ? "true" : "false");
    });
    const activeOpt = list.querySelector(`#pal-opt-${paletteState.selectedIndex}`);
    if (activeOpt) {
      input?.setAttribute("aria-activedescendant", activeOpt.id);
      activeOpt.scrollIntoView({ block: "nearest" });
    }
  }

  function openCommandPalette(provider, initialPrefix = "") {
    const paletteLabel = tr("common.a11y.command_palette", "Command Palette");
    const paletteResultsLabel = tr(
      "common.a11y.command_palette_results",
      "Command palette results",
    );
    const modal = ensureElement("palette-modal", () => {
      const div = document.createElement("div");
      div.className = "cael-modal-backdrop hidden";
      div.setAttribute("aria-modal", "true");
      div.setAttribute("role", "dialog");
      div.setAttribute("aria-label", paletteLabel);
      return div;
    });
    const placeholder =
      (provider && typeof provider === "object" && provider.placeholder) ||
      tr("common.palette.placeholder", "Type to search commands, themes, or headings…");
    const hints =
      provider && typeof provider === "object" && Array.isArray(provider.hints)
        ? provider.hints
        : [
            { prefix: ">", label: tr("common.palette.hint_commands", "commands") },
            { prefix: "@", label: tr("common.palette.hint_themes", "themes") },
            { prefix: "#", label: tr("common.palette.hint_headings", "headings") },
          ];
    const hintsHtml = hints
      .map((h) => `<span><code>${escapeHtml(h.prefix)}</code> ${escapeHtml(h.label)}</span>`)
      .join("");

    paletteState = {
      provider,
      selectedIndex: 0,
      filtered: [],
    };

    modal.classList.add("cael-modal-backdrop");
    modal.setAttribute("role", "dialog");
    modal.setAttribute("aria-modal", "true");
    modal.setAttribute("aria-label", paletteLabel);
    modal.innerHTML = `
      <div class="cael-modal-card palette-card">
        <div class="palette-input-wrap">
          <input id="palette-input" type="text" placeholder="${escapeHtml(placeholder)}" value="${escapeHtml(initialPrefix)}" autocomplete="off" spellcheck="false" role="combobox" aria-label="${escapeHtml(paletteLabel)}" aria-expanded="true" aria-controls="palette-list" aria-autocomplete="list">
          <div class="palette-hint" aria-hidden="true">${hintsHtml}</div>
        </div>
        <div class="palette-list" id="palette-list" role="listbox" aria-label="${escapeHtml(paletteResultsLabel)}"></div>
        <div class="sr-only" id="palette-status" role="status" aria-live="polite" aria-atomic="true"></div>
      </div>
    `;
    modal.classList.remove("hidden");

    modal.onclick = (e) => {
      if (e.target === modal) closeCommandPalette(true);
    };

    const input = modal.querySelector("#palette-input");
    input?.addEventListener("input", () => {
      if (paletteState) paletteState.selectedIndex = 0;
      renderPaletteResults();
    });
    input?.addEventListener("keydown", (e) => {
      if (!paletteState) return;
      if (e.key === "ArrowDown") {
        e.preventDefault();
        updatePaletteSelection(paletteState.selectedIndex + 1);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        updatePaletteSelection(paletteState.selectedIndex - 1);
      } else if (e.key === "Home") {
        e.preventDefault();
        updatePaletteSelection(0);
      } else if (e.key === "End") {
        e.preventDefault();
        updatePaletteSelection(paletteState.filtered.length - 1);
      } else if (e.key === "PageDown") {
        e.preventDefault();
        updatePaletteSelection(paletteState.selectedIndex + 8);
      } else if (e.key === "PageUp") {
        e.preventDefault();
        updatePaletteSelection(paletteState.selectedIndex - 8);
      } else if (e.key === "Enter") {
        e.preventDefault();
        const chosen = paletteState.filtered[paletteState.selectedIndex];
        if (!chosen) return;
        const restore = chosen.restoreFocus !== false;
        closeCommandPalette(restore);
        if (typeof chosen.run === "function") {
          chosen.run({ ctrlKey: e.ctrlKey, metaKey: e.metaKey, shiftKey: e.shiftKey });
        }
      }
    });

    renderPaletteResults();
    activateModal(modal, "#palette-input");
  }

  // --- Roving-tabindex Tab Bar ---
  function renderTabBar(containerEl, tabs, opts = {}) {
    const bar = typeof containerEl === "string" ? document.querySelector(containerEl) : containerEl;
    if (!bar) return;

    if (typeof cleanupTabDrag === "function") {
      cleanupTabDrag();
    }

    const prevActiveEl =
      document.activeElement instanceof HTMLElement && bar.contains(document.activeElement)
        ? document.activeElement
        : null;
    const prevFocusWasAdd = prevActiveEl?.id === "btn-new-tab";
    const prevFocusTabId = prevActiveEl?.getAttribute("data-tab-id");

    const list = Array.isArray(tabs) ? tabs : [];
    if (list.length < 2 && !opts.alwaysShow) {
      bar.classList.add("hidden");
      bar.innerHTML = "";
      return;
    }

    bar.classList.remove("hidden");
    const controlsId = opts.controlsId ? String(opts.controlsId) : "";
    const hasActive = list.some((t) => t.active);

    const itemsHtml = list
      .map((t, idx) => {
        const tabId = String(t.id);
        const isActive = Boolean(t.active) || (!hasActive && idx === 0);
        const title = String(t.title || tr("common.tabs.untitled", "Untitled"));
        const tooltip = String(t.file_path || title);
        const unsavedSr = escapeHtml(tr("common.tabs.unsaved_sr", " (unsaved changes)"));
        const dirtyDot = t.dirty
          ? `<span class="tab-dirty-dot" aria-hidden="true">●</span><span class="sr-only">${unsavedSr}</span>`
          : "";
        const closeLabel = escapeHtml(
          t.dirty
            ? tr("common.tabs.close_unsaved_aria", "Close {title} (unsaved changes)", { title })
            : tr("common.tabs.close_aria", "Close {title}", { title }),
        );
        const closeTitle = escapeHtml(tr("common.tabs.close_title", "Close Tab (Ctrl+W)"));
        const controlsAttr = controlsId ? ` aria-controls="${escapeHtml(controlsId)}"` : "";
        return `<div class="tab-wrapper ${isActive ? "active cael-active" : ""}" data-wrap-tab-id="${escapeHtml(tabId)}">
          <button class="tab-item ${isActive ? "active cael-active" : ""}" data-tab-id="${escapeHtml(tabId)}" type="button" role="tab" aria-selected="${isActive ? "true" : "false"}"${controlsAttr} aria-keyshortcuts="Delete Control+W" tabindex="${isActive ? "0" : "-1"}" title="${escapeHtml(tooltip)}">
            ${dirtyDot}<span class="tab-title">${escapeHtml(title)}</span>
          </button>
          ${list.length >= 2 ? `<button class="tab-close" type="button" tabindex="-1" data-close-id="${escapeHtml(tabId)}" title="${closeTitle}" aria-label="${closeLabel}">×</button>` : ""}
        </div>`;
      })
      .join("");

    const newTabTitle = escapeHtml(tr("common.tabs.new_tab_title", "New Tab (Ctrl+T)"));
    const newTabAria = escapeHtml(tr("common.tabs.new_tab_aria", "New tab"));
    const addBtnHtml =
      opts.showNewTab !== false && typeof opts.onNewTab === "function"
        ? `<button class="tab-add-btn" id="btn-new-tab" type="button" title="${newTabTitle}" aria-label="${newTabAria}">+</button>`
        : "";
    bar.innerHTML = itemsHtml + addBtnHtml;

    const tabWrappers = Array.from(bar.querySelectorAll(".tab-wrapper"));
    const tabEls = Array.from(bar.querySelectorAll(".tab-item"));

    const focusTab = (targetIdx) => {
      if (tabEls.length === 0) return;
      const clamped = ((targetIdx % tabEls.length) + tabEls.length) % tabEls.length;
      tabEls.forEach((b, bIdx) => {
        b.setAttribute("tabindex", bIdx === clamped ? "0" : "-1");
      });
      tabEls[clamped]?.focus();
    };

    tabEls.forEach((el, idx) => {
      const wrapEl = tabWrappers[idx] || el;
      const rawId = el.getAttribute("data-tab-id");
      const tabObj = list[idx];
      const tabId = tabObj ? tabObj.id : rawId;

      el.addEventListener("click", () => {
        if (Date.now() < suppressTabClickUntil) return;
        if (!el.classList.contains("active") && typeof opts.onSwitch === "function") {
          opts.onSwitch(tabId);
        }
      });

      wrapEl.addEventListener("auxclick", (e) => {
        if (e.button === 1 && list.length >= 2 && typeof opts.onClose === "function") {
          e.preventDefault();
          opts.onClose(tabId);
        }
      });

      if (list.length >= 2 && typeof opts.onReorder === "function") {
        wrapEl.addEventListener("pointerdown", (e) => {
          if (e.button !== 0) return;
          if (e.target instanceof Element && e.target.closest(".tab-close")) return;
          if (typeof cleanupTabDrag === "function") cleanupTabDrag();

          const fromId = tabId;
          const fromIdx = idx;
          const startX = e.clientX;
          const startY = e.clientY;
          let started = false;
          let targetId = null;

          const cleanup = () => {
            window.removeEventListener("pointermove", onMove);
            window.removeEventListener("pointerup", onUp);
            window.removeEventListener("pointercancel", onCancel);
            window.removeEventListener("keydown", onKey, true);
            cleanupTabDrag = null;
            wrapEl.classList.remove("tab-dragging");
            tabWrappers.forEach((t) => {
              t.classList.remove("tab-drop-before", "tab-drop-after");
            });
            document.body.classList.remove("tabs-reordering");
          };

          const onMove = (ev) => {
            if (!started) {
              if (Math.hypot(ev.clientX - startX, ev.clientY - startY) < 5) return;
              started = true;
              wrapEl.classList.add("tab-dragging");
              document.body.classList.add("tabs-reordering");
            }
            const rects = tabWrappers.map((t) => t.getBoundingClientRect());
            let candIdx = rects.findIndex((r) => ev.clientX >= r.left && ev.clientX <= r.right);
            if (candIdx === -1 && rects.length > 0) {
              if (ev.clientX < rects[0].left) {
                candIdx = 0;
              } else if (ev.clientX > rects[rects.length - 1].right) {
                candIdx = rects.length - 1;
              } else {
                let bestDist = Infinity;
                rects.forEach((r, rIdx) => {
                  const mid = (r.left + r.right) / 2;
                  const dist = Math.abs(ev.clientX - mid);
                  if (dist < bestDist) {
                    bestDist = dist;
                    candIdx = rIdx;
                  }
                });
              }
            }
            tabWrappers.forEach((t) => {
              t.classList.remove("tab-drop-before", "tab-drop-after");
            });
            if (candIdx >= 0 && candIdx !== fromIdx) {
              const candEl = tabWrappers[candIdx];
              const candObj = list[candIdx];
              targetId = candObj ? candObj.id : candEl.getAttribute("data-wrap-tab-id");
              candEl.classList.add(candIdx < fromIdx ? "tab-drop-before" : "tab-drop-after");
            } else {
              targetId = null;
            }
          };

          const onUp = (ev) => {
            if (ev.button !== 0) return;
            const didStart = started;
            const dropTarget = targetId;
            cleanup();
            if (didStart) {
              suppressTabClickUntil = Date.now() + 250;
              if (dropTarget !== null && dropTarget !== fromId) {
                opts.onReorder(fromId, dropTarget);
              }
            }
          };

          const onCancel = () => {
            if (started) suppressTabClickUntil = Date.now() + 250;
            cleanup();
          };

          const onKey = (ev) => {
            if (ev.key === "Escape") {
              ev.preventDefault();
              ev.stopPropagation();
              if (started) suppressTabClickUntil = Date.now() + 250;
              cleanup();
            }
          };

          cleanupTabDrag = cleanup;
          window.addEventListener("pointermove", onMove);
          window.addEventListener("pointerup", onUp);
          window.addEventListener("pointercancel", onCancel);
          window.addEventListener("keydown", onKey, true);
        });
      }

      el.addEventListener("keydown", (e) => {
        if (e.target !== el) return;
        if (e.altKey && e.shiftKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
          if (list.length >= 2 && typeof opts.onReorder === "function") {
            const targetIdx = idx + (e.key === "ArrowLeft" ? -1 : 1);
            if (targetIdx >= 0 && targetIdx < list.length) {
              e.preventDefault();
              opts.onReorder(tabId, list[targetIdx].id);
              announce(e.key === "ArrowLeft" ? "Moved tab left." : "Moved tab right.");
            }
          }
        } else if (e.key === "ArrowRight") {
          e.preventDefault();
          focusTab(idx + 1);
        } else if (e.key === "ArrowLeft") {
          e.preventDefault();
          focusTab(idx - 1);
        } else if (e.key === "Home") {
          e.preventDefault();
          focusTab(0);
        } else if (e.key === "End") {
          e.preventDefault();
          focusTab(tabEls.length - 1);
        } else if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          if (!el.classList.contains("active") && typeof opts.onSwitch === "function") {
            opts.onSwitch(tabId);
          }
        } else if (e.key === "Delete" && list.length >= 2 && typeof opts.onClose === "function") {
          e.preventDefault();
          opts.onClose(tabId);
        }
      });
    });

    bar.querySelectorAll(".tab-close").forEach((btn) => {
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        if (typeof opts.onClose !== "function") return;
        const rawCloseId = btn.getAttribute("data-close-id");
        const matched = list.find((t) => String(t.id) === rawCloseId);
        opts.onClose(matched ? matched.id : rawCloseId);
      });
    });

    bar.querySelector("#btn-new-tab")?.addEventListener("click", () => {
      if (typeof opts.onNewTab === "function") opts.onNewTab();
    });

    if (prevFocusWasAdd) {
      bar.querySelector("#btn-new-tab")?.focus({ preventScroll: true });
    } else if (prevFocusTabId) {
      const target =
        bar.querySelector(`.tab-item[data-tab-id="${CSS.escape(prevFocusTabId)}"]`) ||
        bar.querySelector('.tab-item[tabindex="0"]');
      target?.focus({ preventScroll: true });
    }
  }

  // --- Toast Notifications ---
  function showToast(message, opts = {}) {
    if (!message) return;
    const el = ensureElement(
      "cael-toast",
      () => {
        const div = document.createElement("div");
        div.className = "cael-toast";
        div.setAttribute("aria-hidden", "true");
        return div;
      },
      "body",
    );
    el.textContent = String(message);
    el.classList.add("visible");
    if (toastTimer) clearTimeout(toastTimer);
    const duration = Math.max(800, safeInt(opts.durationMs, 3200));
    toastTimer = setTimeout(() => {
      toastTimer = 0;
      el.classList.remove("visible");
    }, duration);
    if (opts.announce !== false) {
      announce(String(message));
    }
  }

  // --- Global Shortcuts ---
  function wireGlobalShortcuts(handlers = {}) {
    const onKeyDown = (e) => {
      if (e.key === "Escape") {
        const appDialog = document.getElementById("app-dialog-modal");
        if (appDialog && !appDialog.classList.contains("hidden")) {
          e.preventDefault();
          closeAppDialog(activeAppDialogCancelId);
          return;
        }
        const palette = document.getElementById("palette-modal");
        if (palette && !palette.classList.contains("hidden")) {
          e.preventDefault();
          closeCommandPalette(true);
          return;
        }
        const prefs = document.getElementById("prefs-modal");
        if (prefs && !prefs.classList.contains("hidden")) {
          e.preventDefault();
          closePrefsModal(true);
          return;
        }
        const about = document.getElementById("about-modal");
        if (about && !about.classList.contains("hidden")) {
          e.preventDefault();
          closeAboutModal(true);
          return;
        }
        if (typeof handlers.onEscape === "function" && handlers.onEscape(e) === true) {
          e.preventDefault();
          return;
        }
      }

      if (activeModalEl) return;

      const targetEl = e.target instanceof HTMLElement ? e.target : null;
      const inEditable = Boolean(
        targetEl &&
          targetEl.closest(
            'input, textarea, select, [contenteditable="true"], [contenteditable=""]',
          ),
      );
      const ctrl = e.ctrlKey && !e.altKey;
      const key = e.key.toLowerCase();

      if (e.key === "F6" && !e.ctrlKey && !e.altKey && !e.metaKey) {
        if (typeof handlers.onCyclePane === "function") {
          e.preventDefault();
          handlers.onCyclePane(e.shiftKey ? -1 : 1, e);
          return;
        }
      }
      if (e.key === "F11" && !e.ctrlKey && !e.altKey && !e.metaKey) {
        if (typeof handlers.onFullscreen === "function") {
          e.preventDefault();
          handlers.onFullscreen(e);
          return;
        }
      }
      if ((e.key === "F10" && e.shiftKey && !e.ctrlKey && !e.altKey) || e.key === "ContextMenu") {
        if (typeof handlers.onContextMenu === "function") {
          e.preventDefault();
          handlers.onContextMenu(e);
          return;
        }
      }
      if (ctrl && !e.shiftKey && e.key === ",") {
        if (typeof handlers.onPreferences === "function") {
          e.preventDefault();
          handlers.onPreferences(e);
          return;
        }
      }
      if (ctrl && !e.shiftKey && key === "k") {
        if (typeof handlers.onCommandPalette === "function") {
          e.preventDefault();
          handlers.onCommandPalette(e);
          return;
        }
      }
      if (ctrl && !e.shiftKey && key === "f") {
        if (typeof handlers.onFind === "function") {
          e.preventDefault();
          handlers.onFind(e);
          return;
        }
      }
      if (ctrl && e.shiftKey && key === "t") {
        if (typeof handlers.onCycleTheme === "function") {
          e.preventDefault();
          handlers.onCycleTheme(e);
          return;
        }
      }
      if (ctrl && e.shiftKey && key === "p") {
        if (typeof handlers.onAlwaysOnTop === "function") {
          e.preventDefault();
          handlers.onAlwaysOnTop(e);
          return;
        }
      }
      if (ctrl && !e.shiftKey && key === "n") {
        if (typeof handlers.onNew === "function") {
          e.preventDefault();
          handlers.onNew(e);
          return;
        }
      }
      if (ctrl && !e.shiftKey && key === "o") {
        if (typeof handlers.onOpen === "function") {
          e.preventDefault();
          handlers.onOpen(e);
          return;
        }
      }
      if (ctrl && !e.shiftKey && key === "s") {
        if (typeof handlers.onSave === "function") {
          e.preventDefault();
          handlers.onSave(e);
          return;
        }
      }
      if (ctrl && e.shiftKey && key === "s") {
        if (typeof handlers.onSaveAs === "function") {
          e.preventDefault();
          handlers.onSaveAs(e);
          return;
        }
      }
      if (ctrl && !e.shiftKey && key === "t") {
        if (typeof handlers.onNewTab === "function") {
          e.preventDefault();
          handlers.onNewTab(e);
          return;
        }
      }
      if (ctrl && !e.shiftKey && key === "w") {
        if (typeof handlers.onCloseTab === "function" && handlers.onCloseTab(e) !== false) {
          e.preventDefault();
          return;
        }
      }
      if (ctrl && e.key === "Tab") {
        const fn = e.shiftKey ? handlers.onPrevTab : handlers.onNextTab;
        if (typeof fn === "function" && fn(e) !== false) {
          e.preventDefault();
          return;
        }
      }
      if (ctrl && (e.key === "=" || e.key === "+")) {
        if (typeof handlers.onZoomIn === "function") {
          e.preventDefault();
          handlers.onZoomIn(e);
          return;
        }
      }
      if (ctrl && e.key === "-") {
        if (typeof handlers.onZoomOut === "function") {
          e.preventDefault();
          handlers.onZoomOut(e);
          return;
        }
      }
      if (ctrl && e.key === "0") {
        if (typeof handlers.onZoomReset === "function") {
          e.preventDefault();
          handlers.onZoomReset(e);
          return;
        }
      }
      if (e.key === "F5" || (ctrl && !e.shiftKey && key === "r")) {
        if (typeof handlers.onReload === "function") {
          e.preventDefault();
          handlers.onReload(e);
          return;
        }
      }
      if (e.ctrlKey && e.altKey && !e.shiftKey && key === "z") {
        if (typeof handlers.onZenMode === "function") {
          e.preventDefault();
          handlers.onZenMode(e);
          return;
        }
      }
      if (
        e.key === "BrowserBack" ||
        (!inEditable && e.altKey && !e.ctrlKey && e.key === "ArrowLeft")
      ) {
        if (typeof handlers.onBack === "function") {
          e.preventDefault();
          handlers.onBack(e);
          return;
        }
      }
      if (
        e.key === "BrowserForward" ||
        (!inEditable && e.altKey && !e.ctrlKey && e.key === "ArrowRight")
      ) {
        if (typeof handlers.onForward === "function") {
          e.preventDefault();
          handlers.onForward(e);
          return;
        }
      }
      if (typeof handlers.extra === "function") {
        handlers.extra(e, { inEditable, ctrl, key });
      }
    };

    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
    };
  }

  // --- Shared Icons (canonical 16x16 currentColor SVGs from CaelMark) ---
  const ICONS = {
    back: '<svg class="cael-icon-directional" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M7.78 12.53a.75.75 0 0 1-1.06 0L2.47 8.28a.75.75 0 0 1 0-1.06l4.25-4.25a.751.751 0 0 1 1.042.018.751.751 0 0 1 .018 1.042L4.81 7h7.44a.75.75 0 0 1 0 1.5H4.81l2.97 2.97a.75.75 0 0 1 0 1.06Z"/></svg>',
    fwd: '<svg class="cael-icon-directional" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M8.22 2.97a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.751.751 0 0 1-1.042-.018.751.751 0 0 1-.018-1.042l2.97-2.97H3.75a.75.75 0 0 1 0-1.5h7.44L8.22 4.03a.75.75 0 0 1 0-1.06Z"/></svg>',
    reload:
      '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M1.705 8.005a.75.75 0 0 1 .834.656 5.5 5.5 0 0 0 9.592 2.97l-1.204-1.204a.25.25 0 0 1 .177-.427h3.646a.25.25 0 0 1 .25.25v3.646a.25.25 0 0 1-.427.177l-1.38-1.38A7.002 7.002 0 0 1 1.05 8.84a.75.75 0 0 1 .656-.834ZM8 2.5a5.487 5.487 0 0 0-4.131 1.869l1.204 1.204A.25.25 0 0 1 4.896 6H1.25A.25.25 0 0 1 1 5.75V2.104a.25.25 0 0 1 .427-.177l1.38 1.38A7.002 7.002 0 0 1 14.95 7.16a.75.75 0 0 1-1.49.178A5.5 5.5 0 0 0 8 2.5Z"/></svg>',
    toc: '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M2 4a1 1 0 1 0 0-2 1 1 0 0 0 0 2Zm3.75-1.5a.75.75 0 0 0 0 1.5h8.5a.75.75 0 0 0 0-1.5h-8.5Zm0 5a.75.75 0 0 0 0 1.5h8.5a.75.75 0 0 0 0-1.5h-8.5Zm0 5a.75.75 0 0 0 0 1.5h8.5a.75.75 0 0 0 0-1.5h-8.5ZM3 8a1 1 0 1 1-2 0 1 1 0 0 1 2 0Zm-1 6a1 1 0 1 0 0-2 1 1 0 0 0 0 2Z"/></svg>',
    code: '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="m11.28 3.22 4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.749.749 0 0 1-1.275-.326.749.749 0 0 1 .215-.734L13.94 8l-3.72-3.72a.749.749 0 0 1 .326-1.275.749.749 0 0 1 .734.215Zm-6.56 0a.751.751 0 0 1 1.042.018.751.751 0 0 1 .018 1.042L2.06 8l3.72 3.72a.749.749 0 0 1-.326 1.275.749.749 0 0 1-.734-.215L.47 8.53a.75.75 0 0 1 0-1.06Z"/></svg>',
    sun: '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M8 12a4 4 0 1 1 0-8 4 4 0 0 1 0 8Zm0-1.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5Zm5.657-8.157a.75.75 0 0 1 0 1.061l-1.061 1.06a.749.749 0 0 1-1.275-.326.749.749 0 0 1 .215-.734l1.06-1.06a.75.75 0 0 1 1.061 0Zm-9.193 9.193a.75.75 0 0 1 0 1.06l-1.06 1.061a.75.75 0 1 1-1.061-1.06l1.06-1.061a.75.75 0 0 1 1.061 0ZM8 0a.75.75 0 0 1 .75.75v1.5a.75.75 0 0 1-1.5 0V.75A.75.75 0 0 1 8 0ZM3 8a.75.75 0 0 1-.75.75H.75a.75.75 0 0 1 0-1.5h1.5A.75.75 0 0 1 3 8Zm13 0a.75.75 0 0 1-.75.75h-1.5a.75.75 0 0 1 0-1.5h1.5A.75.75 0 0 1 16 8Zm-8 5a.75.75 0 0 1 .75.75v1.5a.75.75 0 0 1-1.5 0v-1.5A.75.75 0 0 1 8 13Z"/></svg>',
    pin: '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M4.456.734a1.75 1.75 0 0 1 2.826.504l.613 1.327a3.081 3.081 0 0 0 2.084 1.707l2.454.584c1.332.317 1.8 1.972.832 2.94L11.06 10l3.72 3.72a.75.75 0 1 1-1.06 1.06L10 11.06l-2.204 2.205c-.968.968-2.623.5-2.94-.832l-.584-2.454a3.081 3.081 0 0 0-1.707-2.084l-1.327-.613a1.75 1.75 0 0 1-.504-2.826L4.456.734ZM5.92 1.866a.25.25 0 0 0-.404-.072L1.794 5.516a.25.25 0 0 0 .072.404l1.327.613A4.582 4.582 0 0 1 5.73 9.63l.584 2.454a.25.25 0 0 0 .42.119L9.47 9.47l.53-.53 2.203-2.204a.25.25 0 0 0-.119-.42l-2.454-.584a4.582 4.582 0 0 1-3.098-2.539L5.92 1.866Z"/></svg>',
    search:
      '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M10.68 11.74a6 6 0 0 1-7.922-8.982 6 6 0 0 1 8.982 7.922l3.04 3.04a.749.749 0 0 1-.326 1.275.749.749 0 0 1-.734-.215ZM11.5 7a4.499 4.499 0 1 0-8.997 0A4.499 4.499 0 0 0 11.5 7Z"/></svg>',
    folder:
      '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M1.75 1A1.75 1.75 0 0 0 0 2.75v10.5C0 14.216.784 15 1.75 15h12.5A1.75 1.75 0 0 0 16 13.25v-8.5A1.75 1.75 0 0 0 14.25 3H7.5a.25.25 0 0 1-.2-.1l-.9-1.2C6.07 1.26 5.55 1 5 1H1.75ZM1.5 2.75a.25.25 0 0 1 .25-.25H5a.25.25 0 0 1 .2.1l.9 1.2c.33.44.85.7 1.4.7h6.75a.25.25 0 0 1 .25.25v8.5a.25.25 0 0 1-.25.25H1.75a.25.25 0 0 1-.25-.25V2.75Z"/></svg>',
    up: '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M3.47 7.78a.75.75 0 0 1 0-1.06l4.25-4.25a.75.75 0 0 1 1.06 0l4.25 4.25a.751.751 0 0 1-.018 1.042.751.751 0 0 1-1.042.018L9 4.81v7.44a.75.75 0 0 1-1.5 0V4.81L4.53 7.78a.75.75 0 0 1-1.06 0Z"/></svg>',
    chevronRight:
      '<svg class="cael-icon-directional" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.751.751 0 0 1-1.042-.018.751.751 0 0 1-.018-1.042L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z"/></svg>',
    chevronDown:
      '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M12.78 5.22a.749.749 0 0 1 0 1.06l-4.25 4.25a.749.749 0 0 1-1.06 0L3.22 6.28a.749.749 0 1 1 1.06-1.06L8 8.939l3.72-3.719a.749.749 0 0 1 1.06 0Z"/></svg>',
    expandAll:
      '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="m8.177.677 2.896 2.896a.25.25 0 0 1-.177.427H8.75v1.25a.75.75 0 0 1-1.5 0V4H5.104a.25.25 0 0 1-.177-.427L7.823.677a.25.25 0 0 1 .354 0ZM7.25 10.75a.75.75 0 0 1 1.5 0V12h2.146a.25.25 0 0 1 .177.427l-2.896 2.896a.25.25 0 0 1-.354 0l-2.896-2.896A.25.25 0 0 1 5.104 12H7.25v-1.25Zm-5-2a.75.75 0 0 0 0-1.5h-.5a.75.75 0 0 0 0 1.5h.5ZM6 8a.75.75 0 0 1-.75.75h-.5a.75.75 0 0 1 0-1.5h.5A.75.75 0 0 1 6 8Zm2.25.75a.75.75 0 0 0 0-1.5h-.5a.75.75 0 0 0 0 1.5h.5ZM12 8a.75.75 0 0 1-.75.75h-.5a.75.75 0 0 1 0-1.5h.5A.75.75 0 0 1 12 8Zm2.25.75a.75.75 0 0 0 0-1.5h-.5a.75.75 0 0 0 0 1.5h.5Z"/></svg>',
    collapseAll:
      '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M9 1a.75.75 0 0 0-1.5 0v2.19L5.53 1.22a.75.75 0 0 0-1.06 1.06l3.25 3.25a.75.75 0 0 0 1.06 0l3.25-3.25a.75.75 0 0 0-1.06-1.06L9 3.19V1Zm-1.5 14a.75.75 0 0 0 1.5 0v-2.19l1.97 1.97a.75.75 0 1 0 1.06-1.06l-3.25-3.25a.75.75 0 0 0-1.06 0l-3.25 3.25a.75.75 0 0 0 1.06 1.06l1.97-1.97V15Z"/></svg>',
    filter:
      '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M.75 3h14.5a.75.75 0 0 1 0 1.5H.75a.75.75 0 0 1 0-1.5ZM3 7.75A.75.75 0 0 1 3.75 7h8.5a.75.75 0 0 1 0 1.5h-8.5A.75.75 0 0 1 3 7.75Zm3 4a.75.75 0 0 1 .75-.75h2.5a.75.75 0 0 1 0 1.5h-2.5a.75.75 0 0 1-.75-.75Z"/></svg>',
    export:
      '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M2.75 14A1.75 1.75 0 0 1 1 12.25v-2.5a.75.75 0 0 1 1.5 0v2.5c0 .138.112.25.25.25h10.5a.25.25 0 0 0 .25-.25v-2.5a.75.75 0 0 1 1.5 0v2.5A1.75 1.75 0 0 1 13.25 14ZM7.25 7.689V2a.75.75 0 0 1 1.5 0v5.689l1.97-1.969a.749.749 0 1 1 1.06 1.06l-3.25 3.25a.749.749 0 0 1-1.06 0L4.22 6.78a.749.749 0 1 1 1.06-1.06l1.97 1.969Z"/></svg>',
    copy: '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M0 6.75C0 5.784.784 5 1.75 5h1.5a.75.75 0 0 1 0 1.5h-1.5a.25.25 0 0 0-.25.25v7.5c0 .138.112.25.25.25h7.5a.25.25 0 0 0 .25-.25v-1.5a.75.75 0 0 1 1.5 0v1.5A1.75 1.75 0 0 1 9.25 16h-7.5A1.75 1.75 0 0 1 0 14.25Z"/><path d="M5 1.75C5 .784 5.784 0 6.75 0h7.5C15.216 0 16 .784 16 1.75v7.5A1.75 1.75 0 0 1 14.25 11h-7.5A1.75 1.75 0 0 1 5 9.25Zm1.75-.25a.25.25 0 0 0-.25.25v7.5c0 .138.112.25.25.25h7.5a.25.25 0 0 0 .25-.25v-7.5a.25.25 0 0 0-.25-.25Z"/></svg>',
    globe:
      '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true" focusable="false"><path d="M8 0a8 8 0 1 1 0 16A8 8 0 0 1 8 0ZM5.78 8.75a9.64 9.64 0 0 0 1.363 4.177c.255.426.542.832.857 1.215.245-.296.551-.705.857-1.215A9.64 9.64 0 0 0 10.22 8.75Zm4.44-1.5a9.64 9.64 0 0 0-1.363-4.177c-.307-.51-.612-.919-.857-1.215a9.927 9.927 0 0 0-.857 1.215A9.64 9.64 0 0 0 5.78 7.25Zm-5.944 1.5H1.543a6.507 6.507 0 0 0 4.666 5.5c-.123-.181-.24-.365-.352-.552-.715-1.192-1.437-2.874-1.581-4.948Zm-2.733-1.5h2.733c.144-2.074.866-3.756 1.58-4.948.12-.197.237-.381.353-.552a6.507 6.507 0 0 0-4.666 5.5Zm10.181 1.5c-.144 2.074-.866 3.756-1.58 4.948-.12.197-.237.381-.353.552a6.507 6.507 0 0 0 4.666-5.5Zm2.733-1.5a6.507 6.507 0 0 0-4.666-5.5c.123.181.24.365.353.552.714 1.192 1.436 2.874 1.58 4.948Z"/></svg>',
  };

  // --- Shared Menu Popover & Standard Toolbar / Status Bar Chrome ---
  let activeMenuPopover = null;
  let popoverOutsideListener = null;
  let popoverMenuCycle = [];
  let popoverOnOpenMenu = null;

  function getActivePopover() {
    return activeMenuPopover
      ? { kind: activeMenuPopover.kind, anchorId: activeMenuPopover.anchorId }
      : null;
  }

  function syncMenuBtnExpanded(anchorId, expanded) {
    if (!anchorId) return;
    const btn = document.getElementById(anchorId);
    if (!btn) return;
    btn.classList.toggle("active", expanded);
    btn.setAttribute("aria-expanded", expanded ? "true" : "false");
  }

  function closeMenuPopover(restoreFocus = false) {
    const prev = activeMenuPopover;
    activeMenuPopover = null;
    if (popoverOutsideListener) {
      document.removeEventListener("mousedown", popoverOutsideListener, true);
      popoverOutsideListener = null;
    }
    const root = document.getElementById("popover-root");
    if (root) {
      root.innerHTML = "";
    }
    if (prev) {
      syncMenuBtnExpanded(prev.anchorId, false);
      if (restoreFocus) {
        const target = prev.anchorId ? document.getElementById(prev.anchorId) : prev.returnFocus;
        if (target && target.isConnected && typeof target.focus === "function") {
          target.focus({ preventScroll: true });
        }
      }
    }
  }

  function openMenuPopover(opts = {}) {
    const kind = String(opts.kind || "");
    const anchorId = String(opts.anchorId || "");
    const items = Array.isArray(opts.items) ? opts.items : [];
    const ariaLabel = String(opts.ariaLabel || tr("common.menu.fallback_aria", "Menu"));
    const focusFirst = opts.focusFirst !== false;
    const anchor = anchorId ? document.getElementById(anchorId) : null;
    if (!anchor) return;

    const root = ensureElement("popover-root", () => {
      const div = document.createElement("div");
      return div;
    });
    if (activeMenuPopover) {
      closeMenuPopover(false);
    }

    const returnFocus =
      document.activeElement instanceof HTMLElement ? document.activeElement : anchor;
    const pop = document.createElement("div");
    pop.className = "cael-popover popover cael-menu-popover";
    pop.setAttribute("role", "menu");
    pop.setAttribute("aria-label", ariaLabel);

    items.forEach((entry) => {
      if (!entry) return;
      if (entry.type === "divider") {
        const div = document.createElement("div");
        div.className = "menu-divider";
        div.setAttribute("role", "separator");
        pop.appendChild(div);
        return;
      }
      if (entry.type === "section") {
        const row = document.createElement("div");
        row.className = "menu-section-row";
        const title = document.createElement("span");
        title.className = "menu-section-title";
        title.textContent = String(entry.label || "");
        row.appendChild(title);
        if (entry.hint) {
          const hint = document.createElement("span");
          hint.className = "menu-shortcut";
          hint.setAttribute("aria-hidden", "true");
          hint.textContent = String(entry.hint);
          row.appendChild(hint);
        }
        pop.appendChild(row);
        return;
      }
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "menu-item";
      if (entry.id) btn.id = String(entry.id);
      const role =
        entry.role === "menuitemcheckbox" || entry.role === "menuitemradio"
          ? entry.role
          : "menuitem";
      btn.setAttribute("role", role);
      if (role !== "menuitem") {
        btn.setAttribute("aria-checked", entry.checked ? "true" : "false");
      }
      if (entry.shortcutAria) btn.setAttribute("aria-keyshortcuts", String(entry.shortcutAria));
      if (entry.title) btn.title = String(entry.title);
      if (entry.disabled) btn.disabled = true;

      const labelSpan = document.createElement("span");
      labelSpan.textContent = String(entry.label || "");
      btn.appendChild(labelSpan);

      const trailing = entry.shortcut || (role !== "menuitem" && entry.checked ? "✓" : "");
      if (trailing) {
        const scSpan = document.createElement("span");
        scSpan.className = "menu-shortcut";
        scSpan.setAttribute("aria-hidden", "true");
        scSpan.textContent = String(trailing);
        btn.appendChild(scSpan);
      }

      btn.addEventListener("click", () => {
        if (btn.disabled) return;
        const keepOpen = entry.keepOpen === true;
        if (!keepOpen) closeMenuPopover(entry.restoreFocus !== false);
        if (typeof entry.onClick === "function") entry.onClick();
      });
      pop.appendChild(btn);
    });

    root.innerHTML = "";
    root.appendChild(pop);

    const rect = anchor.getBoundingClientRect();
    const isRtl = document.documentElement.dir === "rtl";
    const popWidth = pop.offsetWidth || 220;
    const maxLeft = Math.max(8, window.innerWidth - popWidth - 8);
    const desiredLeft = isRtl ? rect.right - popWidth : rect.left;
    pop.style.left = `${Math.max(8, Math.min(Math.round(desiredLeft), maxLeft))}px`;
    pop.style.top = `${Math.round(rect.bottom + 4)}px`;

    syncMenuBtnExpanded(anchorId, true);
    activeMenuPopover = { kind, anchorId, returnFocus };

    const getMenuButtons = () =>
      Array.from(pop.querySelectorAll('button[role^="menuitem"]:not([disabled])'));

    pop.addEventListener("keydown", (e) => {
      const buttons = getMenuButtons();
      const idx = buttons.indexOf(document.activeElement);
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        closeMenuPopover(true);
        return;
      }
      if (e.key === "ArrowDown" && buttons.length > 0) {
        e.preventDefault();
        buttons[(idx + 1) % buttons.length]?.focus();
        return;
      }
      if (e.key === "ArrowUp" && buttons.length > 0) {
        e.preventDefault();
        buttons[(idx - 1 + buttons.length) % buttons.length]?.focus();
        return;
      }
      if (e.key === "Home" && buttons.length > 0) {
        e.preventDefault();
        buttons[0]?.focus();
        return;
      }
      if (e.key === "End" && buttons.length > 0) {
        e.preventDefault();
        buttons[buttons.length - 1]?.focus();
        return;
      }
      if (
        (e.key === "ArrowLeft" || e.key === "ArrowRight") &&
        popoverMenuCycle.length > 1 &&
        typeof popoverOnOpenMenu === "function"
      ) {
        const curIdx = popoverMenuCycle.findIndex((m) => m.kind === kind);
        if (curIdx >= 0) {
          e.preventDefault();
          const rtlDir = document.documentElement.dir === "rtl";
          const delta = (e.key === "ArrowRight" ? 1 : -1) * (rtlDir ? -1 : 1);
          const next =
            popoverMenuCycle[(curIdx + delta + popoverMenuCycle.length) % popoverMenuCycle.length];
          popoverOnOpenMenu(next.kind, next.anchorId, true);
        }
      }
    });

    popoverOutsideListener = (e) => {
      const target = e.target;
      if (!(target instanceof Node)) return;
      if (pop.contains(target)) return;
      if (anchor.contains(target)) return;
      closeMenuPopover(false);
    };
    document.addEventListener("mousedown", popoverOutsideListener, true);

    if (focusFirst) {
      const buttons = getMenuButtons();
      if (buttons.length > 0) buttons[0].focus({ preventScroll: true });
    }
  }

  function spinIconButton(btn) {
    if (!btn || prefersReducedMotion()) return;
    btn.classList.remove("spinning");
    void btn.offsetWidth;
    btn.classList.add("spinning");
    const clear = () => btn.classList.remove("spinning");
    btn.addEventListener("animationend", clear, { once: true });
    setTimeout(clear, 500);
  }

  function createToolbarButton(spec) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "tb-btn";
    if (spec.extraClass) {
      String(spec.extraClass)
        .split(/\s+/)
        .filter(Boolean)
        .forEach((cls) => {
          btn.classList.add(cls);
        });
    }
    if (spec.id) btn.id = String(spec.id);
    if (spec.title) btn.title = String(spec.title);
    if (spec.ariaLabel) btn.setAttribute("aria-label", String(spec.ariaLabel));
    if (spec.ariaHasPopup) btn.setAttribute("aria-haspopup", String(spec.ariaHasPopup));
    if (spec.ariaExpanded !== undefined) {
      btn.setAttribute("aria-expanded", spec.ariaExpanded ? "true" : "false");
    }
    if (spec.ariaPressed !== undefined) {
      btn.setAttribute("aria-pressed", spec.ariaPressed ? "true" : "false");
    }
    if (spec.active) btn.classList.add("active");
    if (spec.disabled) btn.disabled = true;
    if (spec.icon && Object.hasOwn(ICONS, spec.icon)) {
      btn.innerHTML = ICONS[spec.icon];
    }
    if (spec.label) {
      const span = document.createElement("span");
      span.textContent = String(spec.label);
      btn.appendChild(span);
    }
    if (typeof spec.onClick === "function") {
      btn.addEventListener("click", spec.onClick);
    }
    return btn;
  }

  const STANDARD_TOOLBAR_SLOTS = [
    { key: "reload", defaultIcon: "reload", defaultLabel: "Reload" },
    { key: "sidebar", defaultIcon: "toc", defaultLabel: "Toggle Sidebar" },
    { key: "find", defaultIcon: "search", defaultLabel: "Find" },
  ];

  function renderStandardToolbar(toolbarEl, opts = {}) {
    if (!toolbarEl) return;
    const focusedId =
      document.activeElement instanceof HTMLElement && toolbarEl.contains(document.activeElement)
        ? document.activeElement.id
        : null;

    const menus = Array.isArray(opts.menus) ? opts.menus : [];
    const hasExternalMenuState = Object.hasOwn(opts, "activeMenuKind");
    const currentMenuKind = hasExternalMenuState
      ? opts.activeMenuKind || null
      : activeMenuPopover?.kind || null;
    const quickActions = Array.isArray(opts.quickActions) ? opts.quickActions : [];
    const usesStructured =
      Boolean(opts.standardActions && typeof opts.standardActions === "object") ||
      Array.isArray(opts.secondaryActions);
    const rightControls = Array.isArray(opts.rightControls) ? opts.rightControls : [];
    const onOpenMenu = typeof opts.onOpenMenu === "function" ? opts.onOpenMenu : null;
    const onToggleMenu = typeof opts.onToggleMenu === "function" ? opts.onToggleMenu : null;
    const onCloseMenu = typeof opts.onCloseMenu === "function" ? opts.onCloseMenu : null;

    popoverMenuCycle = menus.map((m) => ({
      kind: String(m.kind || `menu_${m.id}`),
      anchorId: String(m.anchorId || `btn-menu-${m.id}`),
    }));
    popoverOnOpenMenu = onOpenMenu;

    const leftGroup = document.createElement("div");
    leftGroup.className = "tb-group";

    menus.forEach((m) => {
      const kind = String(m.kind || `menu_${m.id}`);
      const anchorId = String(m.anchorId || `btn-menu-${m.id}`);
      const isOpen = currentMenuKind === kind;
      const btn = createToolbarButton({
        id: anchorId,
        extraClass: "tb-menu-btn",
        label: m.label,
        title: m.title,
        ariaHasPopup: "menu",
        ariaExpanded: isOpen,
        active: isOpen,
        onClick: (e) => {
          e.stopPropagation();
          if (onToggleMenu) {
            onToggleMenu(kind, anchorId);
          } else if (activeMenuPopover?.kind === kind) {
            closeMenuPopover(false);
          } else if (onOpenMenu) {
            onOpenMenu(kind, anchorId, true);
          }
        },
      });
      btn.addEventListener("mouseenter", () => {
        if (currentMenuKind && currentMenuKind !== kind && onOpenMenu) {
          onOpenMenu(kind, anchorId, false);
        }
      });
      leftGroup.appendChild(btn);
    });

    if (typeof opts.onCommands === "function") {
      leftGroup.appendChild(
        createToolbarButton({
          id: "btn-menu-commands",
          extraClass: "tb-menu-btn",
          label: tr("common.toolbar.commands", "Commands"),
          title: tr("common.toolbar.commands_title", "Command Palette (Ctrl+K)"),
          ariaHasPopup: "dialog",
          onClick: () => {
            closeMenuPopover(false);
            if (onCloseMenu) onCloseMenu();
            opts.onCommands();
          },
        }),
      );
    }

    if (typeof opts.onAbout === "function") {
      leftGroup.appendChild(
        createToolbarButton({
          id: "btn-menu-about",
          extraClass: "tb-menu-btn",
          label: tr("common.toolbar.about", "About"),
          ariaHasPopup: "dialog",
          onClick: () => {
            closeMenuPopover(false);
            if (onCloseMenu) onCloseMenu();
            opts.onAbout();
          },
        }),
      );
    }

    if (usesStructured) {
      const stdMap =
        opts.standardActions && typeof opts.standardActions === "object"
          ? opts.standardActions
          : {};
      const standardButtons = [];
      STANDARD_TOOLBAR_SLOTS.forEach((slot) => {
        const spec = stdMap[slot.key];
        if (!spec || typeof spec !== "object") return;
        const btn = createToolbarButton({
          ...spec,
          icon: spec.icon || slot.defaultIcon,
          label: undefined,
          ariaLabel: spec.ariaLabel || spec.title || slot.defaultLabel,
        });
        btn.dataset.caelSlot = slot.key;
        standardButtons.push(btn);
      });
      if (standardButtons.length > 0) {
        const sep = document.createElement("span");
        sep.className = "tb-sep";
        sep.setAttribute("aria-hidden", "true");
        leftGroup.appendChild(sep);
        standardButtons.forEach((btn) => {
          leftGroup.appendChild(btn);
        });
      }

      const secondarySpecs = Array.isArray(opts.secondaryActions) ? opts.secondaryActions : [];
      const secondaryButtons = [];
      secondarySpecs.forEach((spec) => {
        if (!spec || typeof spec !== "object") return;
        const btn = createToolbarButton({
          ...spec,
          label: spec.allowLabel === true ? spec.label : undefined,
        });
        btn.dataset.caelSlot = "secondary";
        secondaryButtons.push(btn);
      });
      if (secondaryButtons.length > 0) {
        const sep = document.createElement("span");
        sep.className = "tb-sep";
        sep.setAttribute("aria-hidden", "true");
        leftGroup.appendChild(sep);
        secondaryButtons.forEach((btn) => {
          leftGroup.appendChild(btn);
        });
      }
    } else if (quickActions.length > 0) {
      const sep = document.createElement("span");
      sep.className = "tb-sep";
      sep.setAttribute("aria-hidden", "true");
      leftGroup.appendChild(sep);
      quickActions.forEach((act) => {
        if (!act) return;
        leftGroup.appendChild(createToolbarButton(act));
      });
    }

    const rightGroup = document.createElement("div");
    rightGroup.className = "tb-group";

    rightControls.forEach((ctrl) => {
      if (!ctrl) return;
      if (ctrl instanceof Node) {
        rightGroup.appendChild(ctrl);
      } else {
        rightGroup.appendChild(createToolbarButton(ctrl));
      }
    });

    if (opts.zoom && typeof opts.zoom === "object") {
      const pct = Math.max(50, Math.min(250, safeInt(opts.zoom.percent, 100)));
      const zoomGroup = document.createElement("div");
      zoomGroup.className = "zoom-group";
      zoomGroup.setAttribute("role", "group");
      zoomGroup.setAttribute("aria-label", tr("common.toolbar.zoom_aria", "Zoom"));
      zoomGroup.appendChild(
        createToolbarButton({
          id: "btn-zoom-out",
          label: "−",
          title: tr("common.toolbar.zoom_out_title", "Zoom Out (Ctrl+-)"),
          ariaLabel: tr("common.toolbar.zoom_out_aria", "Zoom out"),
          onClick: opts.zoom.onOut,
        }),
      );
      zoomGroup.appendChild(
        createToolbarButton({
          id: "btn-zoom-reset",
          extraClass: "cael-ltr-isolate",
          label: `${pct}%`,
          title: tr("common.toolbar.zoom_reset_title", "Reset Zoom (Ctrl+0)"),
          ariaLabel: tr("common.toolbar.zoom_reset_aria", "Reset zoom, {percent}%", {
            percent: pct,
          }),
          onClick: opts.zoom.onReset,
        }),
      );
      zoomGroup.appendChild(
        createToolbarButton({
          id: "btn-zoom-in",
          label: "+",
          title: tr("common.toolbar.zoom_in_title", "Zoom In (Ctrl+=)"),
          ariaLabel: tr("common.toolbar.zoom_in_aria", "Zoom in"),
          onClick: opts.zoom.onIn,
        }),
      );
      rightGroup.appendChild(zoomGroup);
    }

    if (opts.theme && typeof opts.theme === "object") {
      const mode = String(opts.theme.mode || "system");
      const label =
        mode === "light"
          ? tr("common.toolbar.theme_light", "Light")
          : mode === "dark"
            ? tr("common.toolbar.theme_dark", "Dark")
            : tr("common.toolbar.theme_system", "System");
      rightGroup.appendChild(
        createToolbarButton({
          id: "btn-theme",
          icon: "sun",
          label,
          title: tr("common.toolbar.theme_cycle_title", "Cycle Theme (Ctrl+Shift+T)"),
          ariaLabel: tr("common.toolbar.theme_cycle_aria", "Theme: {mode}. Cycle theme mode", {
            mode: label,
          }),
          onClick: opts.theme.onCycle,
        }),
      );
    }

    if (opts.pin && typeof opts.pin === "object") {
      const pinned = Boolean(opts.pin.active);
      rightGroup.appendChild(
        createToolbarButton({
          id: "btn-pin",
          icon: "pin",
          active: pinned,
          title: tr("common.toolbar.always_on_top_title", "Always on Top (Ctrl+Shift+P)"),
          ariaLabel: tr("common.toolbar.always_on_top_aria", "Always on top"),
          ariaPressed: pinned,
          onClick: opts.pin.onToggle,
        }),
      );
    }

    toolbarEl.innerHTML = "";
    toolbarEl.appendChild(leftGroup);
    toolbarEl.appendChild(rightGroup);

    if (focusedId && !activeMenuPopover && !currentMenuKind) {
      const target = document.getElementById(focusedId);
      if (target && !target.disabled && typeof target.focus === "function") {
        target.focus({ preventScroll: true });
      }
    }
  }

  function renderStandardStatusBar(barEl, opts = {}) {
    if (!barEl) return;
    const showMetrics = Boolean(opts.showMetrics);
    const leftItems = Array.isArray(opts.leftItems) ? opts.leftItems.filter(Boolean) : [];
    const rightItems = Array.isArray(opts.rightItems) ? opts.rightItems.filter(Boolean) : [];

    if (!showMetrics && leftItems.length === 0 && rightItems.length === 0) {
      barEl.classList.add("hidden");
      barEl.innerHTML = "";
      return;
    }

    barEl.classList.remove("hidden");
    const leftZone = document.createElement("div");
    leftZone.className = "sb-left-zone";

    if (showMetrics) {
      const m = document.createElement("span");
      m.id = "sb-metrics";
      m.className = "sb-item sb-metrics sb-mono";
      if (opts.metricsText) {
        m.textContent = String(opts.metricsText);
      } else if (opts.defaultReady === true) {
        m.textContent = tr("common.status.ready", "Ready");
      }
      leftZone.appendChild(m);
    }

    const appendItems = (zone, list) => {
      list.forEach((item, idx) => {
        if (item instanceof Node) {
          zone.appendChild(item);
          return;
        }
        if (item.sep || (idx > 0 && item.sepBefore)) {
          const sep = document.createElement("span");
          sep.className = "sb-sep";
          sep.setAttribute("aria-hidden", "true");
          zone.appendChild(sep);
          if (item.sep) return;
        }
        const span = document.createElement("span");
        span.className = "sb-item";
        if (item.mono) span.classList.add("sb-mono");
        if (item.extraClass) {
          String(item.extraClass)
            .split(/\s+/)
            .filter(Boolean)
            .forEach((cls) => {
              span.classList.add(cls);
            });
        }
        if (item.id) span.id = String(item.id);
        if (item.title) span.title = String(item.title);
        span.textContent = String(item.text || "");
        zone.appendChild(span);
      });
    };

    appendItems(leftZone, leftItems);

    const rightZone = document.createElement("div");
    rightZone.className = "sb-right-zone";
    appendItems(rightZone, rightItems);

    barEl.innerHTML = "";
    barEl.appendChild(leftZone);
    barEl.appendChild(rightZone);
  }

  // --- Virtualized Data Grid ---
  const VIRTUAL_GRID_MAX_SPACER_PX = 8_000_000;

  function createVirtualGrid(container, opts = {}) {
    if (!container) {
      throw new Error("createVirtualGrid requires a container element");
    }
    const rowHeight = Math.max(16, Math.round(Number(opts.rowHeight) || 28));
    const overscan = Math.max(0, Math.min(40, Math.round(Number(opts.overscan ?? 6))));
    const columns = Array.isArray(opts.columns) ? opts.columns.slice() : [];
    const renderRow = typeof opts.renderRow === "function" ? opts.renderRow : null;
    const onSelect = typeof opts.onSelect === "function" ? opts.onSelect : null;
    const onActivate = typeof opts.onActivate === "function" ? opts.onActivate : null;
    const onSort = typeof opts.onSort === "function" ? opts.onSort : null;
    const emptyText = typeof opts.emptyText === "string" ? opts.emptyText : "";

    let rowCount = Math.max(0, Math.floor(Number(opts.rowCount) || 0));
    let selectedRow =
      typeof opts.selectedRow === "number" && Number.isFinite(opts.selectedRow)
        ? Math.floor(opts.selectedRow)
        : -1;
    let sortCol = typeof opts.sortCol === "string" ? opts.sortCol : null;
    let sortAsc = opts.sortAsc !== false;
    let lastRange = { start: 0, end: -1 };
    let rafId = 0;
    let destroyed = false;

    const root = document.createElement("div");
    root.className = "cael-vgrid";
    root.setAttribute("role", "grid");
    root.setAttribute("aria-rowcount", String(rowCount + (columns.length > 0 ? 1 : 0)));
    root.setAttribute("aria-colcount", String(Math.max(1, columns.length)));
    if (opts.ariaLabel) {
      root.setAttribute("aria-label", String(opts.ariaLabel));
    }

    const colButtons = new Map();
    if (columns.length > 0) {
      const header = document.createElement("div");
      header.className = "cael-vgrid-header";
      header.setAttribute("role", "row");
      header.setAttribute("aria-rowindex", "1");

      columns.forEach((col, colIdx) => {
        const key = String(col.key ?? colIdx);
        const sortable = Boolean(col.sortable);
        const cell = document.createElement(sortable ? "button" : "div");
        cell.className = "cael-vgrid-colhead";
        if (sortable) {
          cell.type = "button";
          cell.classList.add("is-sortable");
        }
        if (col.align === "end") cell.classList.add("align-end");
        else if (col.align === "center") cell.classList.add("align-center");
        if (col.className) cell.classList.add(String(col.className));
        if (col.width) {
          cell.style.flex = `0 0 ${String(col.width)}`;
        } else {
          cell.style.flex = "1 1 0";
        }
        cell.setAttribute("role", "columnheader");
        cell.setAttribute("aria-colindex", String(colIdx + 1));

        const labelSpan = document.createElement("span");
        labelSpan.textContent = String(col.label ?? key);
        cell.appendChild(labelSpan);

        const sortInd = document.createElement("span");
        sortInd.className = "cael-vgrid-sort-ind";
        sortInd.setAttribute("aria-hidden", "true");
        cell.appendChild(sortInd);

        if (sortable) {
          cell.addEventListener("click", () => {
            if (destroyed) return;
            if (sortCol === key) {
              sortAsc = !sortAsc;
            } else {
              sortCol = key;
              sortAsc = true;
            }
            syncSortHeaders();
            if (onSort) onSort(sortCol, sortAsc);
          });
        }
        colButtons.set(key, { cell, sortInd, sortable });
        header.appendChild(cell);
      });
      root.appendChild(header);
    }

    function syncSortHeaders() {
      colButtons.forEach(({ cell, sortInd, sortable }, key) => {
        if (!sortable) return;
        if (sortCol === key) {
          cell.setAttribute("aria-sort", sortAsc ? "ascending" : "descending");
          sortInd.textContent = sortAsc ? "▲" : "▼";
        } else {
          cell.setAttribute("aria-sort", "none");
          sortInd.textContent = "";
        }
      });
    }
    syncSortHeaders();

    const scrollEl = document.createElement("div");
    scrollEl.className = "cael-vgrid-scroll";
    scrollEl.tabIndex = 0;

    const layerEl = document.createElement("div");
    layerEl.className = "cael-vgrid-layer";
    layerEl.setAttribute("role", "rowgroup");

    const spacerEl = document.createElement("div");
    spacerEl.className = "cael-vgrid-spacer";
    spacerEl.setAttribute("aria-hidden", "true");

    const emptyEl = document.createElement("div");
    emptyEl.className = "cael-vgrid-empty hidden";
    emptyEl.textContent = emptyText;

    scrollEl.appendChild(layerEl);
    scrollEl.appendChild(spacerEl);
    scrollEl.appendChild(emptyEl);
    root.appendChild(scrollEl);

    container.textContent = "";
    container.appendChild(root);

    const pool = [];

    function createPoolSlot() {
      const rowEl = document.createElement("div");
      rowEl.className = "cael-vgrid-row hidden";
      rowEl.setAttribute("role", "row");
      rowEl.style.height = `${rowHeight}px`;
      const cells = [];
      columns.forEach((col, colIdx) => {
        const cell = document.createElement("div");
        cell.className = "cael-vgrid-cell";
        if (col.align === "end") cell.classList.add("align-end");
        else if (col.align === "center") cell.classList.add("align-center");
        if (col.className) cell.classList.add(String(col.className));
        if (col.width) {
          cell.style.flex = `0 0 ${String(col.width)}`;
        } else {
          cell.style.flex = "1 1 0";
        }
        cell.setAttribute("role", "gridcell");
        cell.setAttribute("aria-colindex", String(colIdx + 1));
        rowEl.appendChild(cell);
        cells.push(cell);
      });
      const slot = { rowEl, cells, rowIndex: -1 };
      rowEl.addEventListener("click", () => {
        if (destroyed || slot.rowIndex < 0) return;
        selectRow(slot.rowIndex, true);
      });
      rowEl.addEventListener("dblclick", () => {
        if (destroyed || slot.rowIndex < 0) return;
        if (onActivate) onActivate(slot.rowIndex);
      });
      layerEl.appendChild(rowEl);
      return slot;
    }

    function ensurePoolSize(needed) {
      while (pool.length < needed) {
        pool.push(createPoolSlot());
      }
      for (let i = needed; i < pool.length; i += 1) {
        pool[i].rowEl.classList.add("hidden");
        pool[i].rowIndex = -1;
      }
    }

    function computeMetrics() {
      const viewportHeight = Math.max(rowHeight, scrollEl.clientHeight || rowHeight * 10);
      const rawHeight = rowCount * rowHeight;
      const spacerHeight = Math.min(rawHeight, VIRTUAL_GRID_MAX_SPACER_PX);
      const maxScroll = Math.max(0, spacerHeight - viewportHeight);
      const maxRowTop = Math.max(0, rawHeight - viewportHeight);
      const clampedScroll = Math.max(0, Math.min(maxScroll, scrollEl.scrollTop || 0));
      const virtualScrollTop =
        rawHeight > VIRTUAL_GRID_MAX_SPACER_PX
          ? maxScroll > 0
            ? (clampedScroll / maxScroll) * maxRowTop
            : 0
          : clampedScroll;
      return { viewportHeight, rawHeight, spacerHeight, maxScroll, maxRowTop, virtualScrollTop };
    }

    function renderNow() {
      rafId = 0;
      if (destroyed) return;
      root.setAttribute("aria-rowcount", String(rowCount + (columns.length > 0 ? 1 : 0)));
      if (rowCount === 0) {
        spacerEl.style.height = "0px";
        emptyEl.classList.toggle("hidden", !emptyText);
        ensurePoolSize(0);
        lastRange = { start: 0, end: -1 };
        return;
      }
      emptyEl.classList.add("hidden");
      const m = computeMetrics();
      spacerEl.style.height = `${m.spacerHeight}px`;

      const start = Math.max(0, Math.floor(m.virtualScrollTop / rowHeight) - overscan);
      const end = Math.min(
        rowCount - 1,
        Math.ceil((m.virtualScrollTop + m.viewportHeight) / rowHeight) + overscan - 1,
      );
      const visibleSlots = Math.max(0, end - start + 1);
      ensurePoolSize(visibleSlots);
      lastRange = { start, end };

      const headerOffset = columns.length > 0 ? 2 : 1;
      for (let i = 0; i < visibleSlots; i += 1) {
        const rowIndex = start + i;
        const slot = pool[i];
        slot.rowIndex = rowIndex;
        const y = rowIndex * rowHeight - m.virtualScrollTop;
        slot.rowEl.style.transform = `translateY(${y}px)`;
        slot.rowEl.setAttribute("data-row-index", String(rowIndex));
        slot.rowEl.setAttribute("aria-rowindex", String(rowIndex + headerOffset));
        const isSel = rowIndex === selectedRow;
        slot.rowEl.classList.toggle("is-selected", isSel);
        slot.rowEl.setAttribute("aria-selected", isSel ? "true" : "false");
        slot.rowEl.classList.remove("hidden");
        if (renderRow) {
          renderRow(slot.rowEl, rowIndex, slot.cells);
        }
      }
    }

    function scheduleRender() {
      if (destroyed || rafId) return;
      rafId = window.requestAnimationFrame(renderNow);
    }

    function scrollToRow(rowIndex) {
      if (destroyed || rowCount === 0) return;
      const target = Math.max(0, Math.min(rowCount - 1, Math.floor(Number(rowIndex) || 0)));
      const m = computeMetrics();
      const rowTop = target * rowHeight;
      const rowBottom = rowTop + rowHeight;
      let nextVirtual = m.virtualScrollTop;
      if (rowTop < m.virtualScrollTop) {
        nextVirtual = rowTop;
      } else if (rowBottom > m.virtualScrollTop + m.viewportHeight) {
        nextVirtual = rowBottom - m.viewportHeight;
      } else {
        return;
      }
      if (m.rawHeight > VIRTUAL_GRID_MAX_SPACER_PX && m.maxRowTop > 0) {
        scrollEl.scrollTop = Math.round((nextVirtual / m.maxRowTop) * m.maxScroll);
      } else {
        scrollEl.scrollTop = Math.round(nextVirtual);
      }
      renderNow();
    }

    function selectRow(rowIndex, notify = false) {
      if (destroyed) return;
      if (rowCount === 0 || rowIndex < 0) {
        selectedRow = -1;
      } else {
        selectedRow = Math.min(rowCount - 1, Math.floor(rowIndex));
      }
      renderNow();
      if (notify && selectedRow >= 0 && onSelect) {
        onSelect(selectedRow);
      }
    }

    function onScroll() {
      scheduleRender();
    }

    function onKeyDown(e) {
      if (destroyed || rowCount === 0) return;
      const pageRows = Math.max(1, Math.floor((scrollEl.clientHeight || rowHeight) / rowHeight));
      let next = selectedRow;
      if (e.key === "ArrowDown") {
        e.preventDefault();
        next = selectedRow < 0 ? 0 : Math.min(rowCount - 1, selectedRow + 1);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        next = selectedRow < 0 ? 0 : Math.max(0, selectedRow - 1);
      } else if (e.key === "PageDown") {
        e.preventDefault();
        next = selectedRow < 0 ? 0 : Math.min(rowCount - 1, selectedRow + pageRows);
      } else if (e.key === "PageUp") {
        e.preventDefault();
        next = selectedRow < 0 ? 0 : Math.max(0, selectedRow - pageRows);
      } else if (e.key === "Home") {
        e.preventDefault();
        next = 0;
      } else if (e.key === "End") {
        e.preventDefault();
        next = rowCount - 1;
      } else if (e.key === "Enter" && selectedRow >= 0) {
        e.preventDefault();
        if (onActivate) onActivate(selectedRow);
        return;
      } else {
        return;
      }
      scrollToRow(next);
      selectRow(next, true);
    }

    scrollEl.addEventListener("scroll", onScroll, { passive: true });
    scrollEl.addEventListener("keydown", onKeyDown);

    let resizeObs = null;
    if (typeof window.ResizeObserver === "function") {
      resizeObs = new window.ResizeObserver(() => scheduleRender());
      resizeObs.observe(scrollEl);
    }

    renderNow();

    return {
      setRowCount: (count) => {
        if (destroyed) return;
        rowCount = Math.max(0, Math.floor(Number(count) || 0));
        if (selectedRow >= rowCount) selectedRow = rowCount - 1;
        renderNow();
      },
      selectRow,
      scrollToRow,
      setSort: (col, asc = true) => {
        if (destroyed) return;
        sortCol = typeof col === "string" ? col : null;
        sortAsc = asc !== false;
        syncSortHeaders();
      },
      refresh: () => renderNow(),
      getVisibleRange: () => ({ start: lastRange.start, end: lastRange.end }),
      getPoolSize: () => pool.length,
      destroy: () => {
        if (destroyed) return;
        destroyed = true;
        if (rafId) {
          window.cancelAnimationFrame(rafId);
          rafId = 0;
        }
        if (resizeObs) {
          resizeObs.disconnect();
          resizeObs = null;
        }
        scrollEl.removeEventListener("scroll", onScroll);
        scrollEl.removeEventListener("keydown", onKeyDown);
        container.textContent = "";
      },
    };
  }

  window.CaelUI = {
    ICONS,
    escapeHtml,
    prefersReducedMotion,
    announce,
    restoreFocusTarget,
    syncModalBackgroundInert,
    activateModal,
    deactivateModal,
    openAppDialog,
    closeAppDialog,
    openPrefsModal,
    closePrefsModal,
    buildLanguagePrefsCategory,
    FONT_STACKS,
    sanitizeFontFamily,
    resolveFontStack,
    applyFontPreferences,
    syncUserFontFaces,
    buildFontPrefsSection,
    renderThemeWarnings,
    buildThemeActionsSection,
    ACCENT_PRESETS,
    normalizeAccentValue,
    resolveAccentHex,
    renderAccentOverrideCss,
    setAccentPreviewCss,
    clearAccentPreviewCss,
    buildAccentPrefsSection,
    openAboutModal,
    setUpdateResult,
    closeAboutModal,
    openCommandPalette,
    closeCommandPalette,
    openMenuPopover,
    closeMenuPopover,
    getActivePopover,
    renderStandardToolbar,
    renderStandardStatusBar,
    createVirtualGrid,
    spinIconButton,
    renderTabBar,
    themeDisplayName,
    orderThemes,
    orderPrefsCategories,
    orderLocales,
    showToast,
    wireGlobalShortcuts,
  };
})();
