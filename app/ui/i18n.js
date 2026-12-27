(() => {
  "use strict";

  const DEFAULT_LOCALE = "en-US";
  const LOCALE_RE = /^[A-Za-z0-9]+(?:-[A-Za-z0-9]+)*$/;
  const ISO_CURRENCY_RE = /^[A-Za-z]{3}$/;
  const PLURAL_CATEGORIES = ["zero", "one", "two", "few", "many", "other"];
  const BYTE_UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];
  const FORBIDDEN_KEYS = new Set(["__proto__", "constructor", "prototype"]);

  let currentPayload = null;
  let activeLocale = DEFAULT_LOCALE;
  let activeDir = "ltr";
  let catalogStrings = Object.create(null);
  const pluralRulesCache = new Map();
  const changeListeners = [];

  function sanitizeLocale(raw) {
    if (typeof raw !== "string") return DEFAULT_LOCALE;
    const trimmed = raw.trim();
    if (!trimmed || trimmed.length > 35 || !LOCALE_RE.test(trimmed)) {
      return DEFAULT_LOCALE;
    }
    return trimmed;
  }

  function clampDir(raw) {
    return typeof raw === "string" && raw.trim().toLowerCase() === "rtl" ? "rtl" : "ltr";
  }

  function getPluralRules(locale) {
    if (pluralRulesCache.has(locale)) {
      return pluralRulesCache.get(locale);
    }
    let rules = null;
    if (typeof Intl !== "undefined" && typeof Intl.PluralRules === "function") {
      try {
        rules = new Intl.PluralRules(locale);
      } catch (_err) {
        try {
          rules = new Intl.PluralRules(DEFAULT_LOCALE);
        } catch (_err2) {
          rules = null;
        }
      }
    }
    pluralRulesCache.set(locale, rules);
    return rules;
  }

  /**
   * Single-pass O(N) `{var}` interpolation matching `cael-i18n::format::interpolate`.
   * `{{` and `}}` emit literal braces. Replaced values are never re-scanned.
   */
  function interpolate(template, vars) {
    if (typeof template !== "string" || !template) return "";
    if (!template.includes("{") && !template.includes("}")) return template;

    let out = "";
    const len = template.length;
    let i = 0;
    let nextOpen = -2;
    let nextClose = -2;
    const hasVars = Boolean(vars && typeof vars === "object");

    const findOpen = (start) => {
      if (nextOpen === -2 || (nextOpen !== -1 && nextOpen < start)) {
        nextOpen = template.indexOf("{", start);
      }
      return nextOpen;
    };
    const findClose = (start) => {
      if (nextClose === -2 || (nextClose !== -1 && nextClose < start)) {
        nextClose = template.indexOf("}", start);
      }
      return nextClose;
    };

    while (i < len) {
      const ch = template[i];
      if (ch === "{") {
        if (i + 1 < len && template[i + 1] === "{") {
          out += "{";
          i += 2;
          continue;
        }
        const openIdx = findOpen(i + 1);
        const closeIdx = findClose(i + 1);
        if (openIdx !== -1 && (closeIdx === -1 || openIdx < closeIdx)) {
          out += template.slice(i, openIdx);
          i = openIdx;
          continue;
        }
        if (closeIdx !== -1) {
          const name = template.slice(i + 1, closeIdx);
          if (hasVars && !FORBIDDEN_KEYS.has(name) && Object.hasOwn(vars, name)) {
            const val = vars[name];
            out += val === null || val === undefined ? "" : String(val);
          } else {
            out += template.slice(i, closeIdx + 1);
          }
          i = closeIdx + 1;
          continue;
        }
        out += template.slice(i);
        break;
      }
      if (ch === "}") {
        if (i + 1 < len && template[i + 1] === "}") {
          out += "}";
          i += 2;
          continue;
        }
        out += "}";
        i += 1;
        continue;
      }
      const openIdx = findOpen(i);
      const closeIdx = findClose(i);
      let nextStop = len;
      if (openIdx !== -1 && openIdx < nextStop) nextStop = openIdx;
      if (closeIdx !== -1 && closeIdx < nextStop) nextStop = closeIdx;
      out += template.slice(i, nextStop);
      i = nextStop;
    }
    return out;
  }

  function selectPluralForm(entry, count) {
    if (!Number.isFinite(count)) {
      return Object.hasOwn(entry, "other") && typeof entry.other === "string" ? entry.other : "";
    }
    const rules = getPluralRules(activeLocale);
    const category = rules ? rules.select(count) : count === 1 ? "one" : "other";
    if (Object.hasOwn(entry, category) && typeof entry[category] === "string") {
      return entry[category];
    }
    if (Object.hasOwn(entry, "other") && typeof entry.other === "string") {
      return entry.other;
    }
    return "";
  }

  /**
   * Resolves a localized string or CLDR plural entry and interpolates `{var}` placeholders.
   * For plural keys, `vars.count` MUST be a raw finite number (never a pre-formatted string
   * returned by `formatNumber()`). Non-finite counts fall back to the `other` form.
   */
  function t(key, vars) {
    if (typeof key !== "string" || !key || FORBIDDEN_KEYS.has(key)) return "";
    if (!Object.hasOwn(catalogStrings, key)) return key;
    const entry = catalogStrings[key];
    if (typeof entry === "string") {
      return interpolate(entry, vars);
    }
    if (entry && typeof entry === "object") {
      let rawCount = Number.NaN;
      if (vars && typeof vars === "object" && Object.hasOwn(vars, "count")) {
        const val = vars.count;
        if (typeof val === "number") {
          rawCount = val;
        } else if (typeof val === "string" && val.trim() !== "") {
          rawCount = Number(val);
        }
      }
      const form = selectPluralForm(entry, rawCount);
      if (!form) return key;
      const formattedVars =
        Number.isFinite(rawCount) && vars && typeof vars === "object"
          ? { ...vars, count: formatNumber(rawCount) }
          : vars;
      return interpolate(form, formattedVars);
    }
    return key;
  }

  /**
   * Formats a finite number using `Intl.NumberFormat(activeLocale, opts)`.
   * Do NOT pass the formatted string returned here as `vars.count` to `t()` for
   * plural selection — `t()` requires a raw finite number.
   */
  function formatNumber(n, opts) {
    const num = Number(n);
    if (!Number.isFinite(num)) return "";
    if (typeof Intl !== "undefined" && typeof Intl.NumberFormat === "function") {
      try {
        return new Intl.NumberFormat(activeLocale, opts || undefined).format(num);
      } catch (_err) {
        try {
          return new Intl.NumberFormat(DEFAULT_LOCALE, opts || undefined).format(num);
        } catch (_err2) {
          return String(num);
        }
      }
    }
    return String(num);
  }

  function formatPercent(n, opts) {
    const num = Number(n);
    if (!Number.isFinite(num)) return "";
    const merged = opts && typeof opts === "object" ? { ...opts, style: "percent" } : { style: "percent" };
    return formatNumber(num, merged);
  }

  function formatDate(d, opts) {
    let dateObj = null;
    if (d instanceof Date) {
      dateObj = d;
    } else if (typeof d === "number" || typeof d === "string") {
      dateObj = new Date(d);
    }
    if (!dateObj || Number.isNaN(dateObj.getTime())) return "";
    if (typeof Intl !== "undefined" && typeof Intl.DateTimeFormat === "function") {
      try {
        return new Intl.DateTimeFormat(activeLocale, opts || undefined).format(dateObj);
      } catch (_err) {
        try {
          return new Intl.DateTimeFormat(DEFAULT_LOCALE, opts || undefined).format(dateObj);
        } catch (_err2) {
          return dateObj.toISOString();
        }
      }
    }
    return dateObj.toISOString();
  }

  function formatBytes(n) {
    const raw = Number(n);
    if (!Number.isFinite(raw)) return "";
    let val = Math.max(0, raw);
    let idx = 0;
    while (val >= 1024 && idx < BYTE_UNITS.length - 1) {
      val /= 1024;
      idx += 1;
    }
    const maxFrac = idx === 0 || val >= 100 ? 0 : 1;
    return `${formatNumber(val, { maximumFractionDigits: maxFrac })} ${BYTE_UNITS[idx]}`;
  }

  /**
   * Formats a monetary amount using an explicit ISO 4217 3-letter currency code.
   * Never infers currency from the active UI locale; returns plain `formatNumber`
   * output when `currencyCode` is missing or invalid.
   */
  function formatCurrency(amount, currencyCode, opts) {
    const num = Number(amount);
    if (!Number.isFinite(num)) return "";
    const safeOpts = opts && typeof opts === "object" ? { ...opts } : {};
    if (typeof currencyCode !== "string" || !ISO_CURRENCY_RE.test(currencyCode.trim())) {
      delete safeOpts.style;
      delete safeOpts.currency;
      return formatNumber(num, Object.keys(safeOpts).length > 0 ? safeOpts : undefined);
    }
    const code = currencyCode.trim().toUpperCase();
    return formatNumber(num, { ...safeOpts, style: "currency", currency: code });
  }

  function applyDomNode(el) {
    if (!el || typeof el.getAttribute !== "function") return;
    const textKey = el.getAttribute("data-i18n");
    if (textKey) {
      el.textContent = t(textKey);
    }
    const ariaKey = el.getAttribute("data-i18n-aria-label");
    if (ariaKey) {
      el.setAttribute("aria-label", t(ariaKey));
    }
    const titleKey = el.getAttribute("data-i18n-title");
    if (titleKey) {
      el.setAttribute("title", t(titleKey));
    }
    const placeholderKey = el.getAttribute("data-i18n-placeholder");
    if (placeholderKey) {
      el.setAttribute("placeholder", t(placeholderKey));
    }
  }

  function applyDom(root) {
    const target = root || (typeof document !== "undefined" ? document : null);
    if (!target) return;
    if (target.nodeType === 1) {
      applyDomNode(target);
    }
    if (typeof target.querySelectorAll !== "function") return;
    target
      .querySelectorAll(
        "[data-i18n], [data-i18n-aria-label], [data-i18n-title], [data-i18n-placeholder]",
      )
      .forEach((el) => {
        applyDomNode(el);
      });
  }

  function sanitizeStringsMap(raw) {
    const clean = Object.create(null);
    if (!raw || typeof raw !== "object") return clean;
    for (const key of Object.keys(raw)) {
      if (FORBIDDEN_KEYS.has(key)) continue;
      const val = raw[key];
      if (typeof val === "string") {
        clean[key] = val;
      } else if (val && typeof val === "object" && !Array.isArray(val)) {
        const pluralObj = Object.create(null);
        let hasValid = false;
        for (const cat of PLURAL_CATEGORIES) {
          if (Object.hasOwn(val, cat) && typeof val[cat] === "string") {
            pluralObj[cat] = val[cat];
            hasValid = true;
          }
        }
        if (hasValid) {
          clean[key] = pluralObj;
        }
      }
    }
    return clean;
  }

  function init(payload) {
    const p = payload && typeof payload === "object" ? payload : {};
    activeLocale = sanitizeLocale(p.active_locale);
    activeDir = clampDir(p.dir);
    catalogStrings = sanitizeStringsMap(p.strings);
    currentPayload = {
      config_language: typeof p.config_language === "string" ? p.config_language : "system",
      active_locale: activeLocale,
      system_locale: sanitizeLocale(p.system_locale),
      dir: activeDir,
      available_locales: Array.isArray(p.available_locales) ? p.available_locales.slice() : [],
      locales_dir_display:
        typeof p.locales_dir_display === "string" ? p.locales_dir_display : "",
      shared_locales_dir_display:
        typeof p.shared_locales_dir_display === "string" ? p.shared_locales_dir_display : "",
      load_warnings: Array.isArray(p.load_warnings) ? p.load_warnings.slice() : [],
    };

    if (typeof document !== "undefined" && document.documentElement) {
      document.documentElement.lang = activeLocale;
      document.documentElement.dir = activeDir;
    }

    applyDom(typeof document !== "undefined" ? document : null);

    const snapshot = {
      locale: activeLocale,
      dir: activeDir,
      payload: currentPayload,
    };
    changeListeners.slice().forEach((cb) => {
      try {
        cb(snapshot);
      } catch (_err) {
        // Keep other listeners running if one throws.
      }
    });
    return snapshot;
  }

  function getLocale() {
    return activeLocale;
  }

  function getDir() {
    return activeDir;
  }

  function getPayload() {
    return currentPayload;
  }

  function onChange(cb) {
    if (typeof cb !== "function") return () => {};
    changeListeners.push(cb);
    return () => {
      const idx = changeListeners.indexOf(cb);
      if (idx >= 0) changeListeners.splice(idx, 1);
    };
  }

  window.CaelI18n = {
    init,
    t,
    formatNumber,
    formatPercent,
    formatDate,
    formatBytes,
    formatCurrency,
    applyDom,
    getLocale,
    getDir,
    getPayload,
    onChange,
  };
})();
