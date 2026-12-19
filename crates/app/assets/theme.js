// Tema dell'app.
// - Modalità chiaro/scuro della tavolozza predefinita: preferenza salvata in localStorage,
//   altrimenti quella di sistema.
// - Tavolozze (Catppuccin, Dracula, …) e tavolozza personalizzata: impostano le variabili
//   CSS come stile inline su <html>, che vince su `:root` e `html.dark` dei fogli di stile.
(function () {
  const KEY = "fax-theme";
  const PAL_KEY = "fax-palette";
  const CUSTOM_KEY = "fax-palette-custom";
  const root = document.documentElement;
  const media = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;

  function get(k) {
    try { return localStorage.getItem(k); } catch (_) { return null; }
  }
  function put(k, v) {
    try { if (v == null) localStorage.removeItem(k); else localStorage.setItem(k, v); } catch (_) {}
  }

  // --- Colori -----------------------------------------------------------------
  function rgb(hex) {
    let h = String(hex).replace("#", "");
    if (h.length === 3) h = h.split("").map((c) => c + c).join("");
    const n = parseInt(h.slice(0, 6), 16) || 0;
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }
  function hex(c) {
    return "#" + c.map((v) => Math.round(Math.max(0, Math.min(255, v))).toString(16).padStart(2, "0")).join("");
  }
  // `a` mescolato con `b` nella proporzione `t` (0 = solo a, 1 = solo b).
  function mix(a, b, t) {
    const x = rgb(a), y = rgb(b);
    return hex(x.map((v, i) => v + (y[i] - v) * t));
  }
  function alpha(c, a) {
    const [r, g, b] = rgb(c);
    return `rgb(${r} ${g} ${b} / ${a})`;
  }
  function lum(c) {
    const [r, g, b] = rgb(c).map((v) => {
      v /= 255;
      return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
    });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  }
  function contrast(a, b) {
    const x = lum(a), y = lum(b);
    return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
  }

  // --- Tavolozze ----------------------------------------------------------------
  // Chiavi: shell (fondo app), surface (pannelli), s3 (hover, bolle), line, strong (bordi
  // marcati), text, textStrong, muted, subtle, primary, danger, success.
  const PRESETS = [
    { id: "latte", name: "Latte", group: "Catppuccin", dark: false, c: {
      shell: "#e6e9ef", surface: "#eff1f5", s3: "#dce0e8", line: "#ccd0da", strong: "#bcc0cc",
      text: "#5c5f77", textStrong: "#4c4f69", muted: "#6c6f85", subtle: "#9ca0b0",
      primary: "#8839ef", danger: "#d20f39", success: "#179299" } },
    { id: "frappe", name: "Frappé", group: "Catppuccin", dark: true, c: {
      shell: "#292c3c", surface: "#303446", s3: "#414559", line: "#51576d", strong: "#626880",
      text: "#b5bfe2", textStrong: "#c6d0f5", muted: "#a5adce", subtle: "#737994",
      primary: "#ca9ee6", danger: "#e78284", success: "#81c8be" } },
    { id: "macchiato", name: "Macchiato", group: "Catppuccin", dark: true, c: {
      shell: "#1e2030", surface: "#24273a", s3: "#363a4f", line: "#494d64", strong: "#5b6078",
      text: "#b8c0e0", textStrong: "#cad3f5", muted: "#a5adcb", subtle: "#6e738d",
      primary: "#c6a0f6", danger: "#ed8796", success: "#8bd5ca" } },
    { id: "mocha", name: "Mocha", group: "Catppuccin", dark: true, c: {
      shell: "#181825", surface: "#1e1e2e", s3: "#313244", line: "#45475a", strong: "#585b70",
      text: "#bac2de", textStrong: "#cdd6f4", muted: "#a6adc8", subtle: "#6c7086",
      primary: "#cba6f7", danger: "#f38ba8", success: "#94e2d5" } },
    { id: "dracula", name: "Dracula", group: "Dracula", dark: true, c: {
      shell: "#21222c", surface: "#282a36", s3: "#343746", line: "#44475a", strong: "#565970",
      text: "#e6e6e0", textStrong: "#f8f8f2", muted: "#a4abcb", subtle: "#6272a4",
      primary: "#bd93f9", danger: "#ff5555", success: "#50fa7b" } },
    { id: "nord", name: "Nord", group: "Altri", dark: true, c: {
      shell: "#292e39", surface: "#2e3440", s3: "#3b4252", line: "#434c5e", strong: "#4c566a",
      text: "#d8dee9", textStrong: "#eceff4", muted: "#a3adbf", subtle: "#6c788f",
      primary: "#88c0d0", danger: "#bf616a", success: "#a3be8c" } },
    { id: "gruvbox", name: "Gruvbox", group: "Altri", dark: true, c: {
      shell: "#1d2021", surface: "#282828", s3: "#3c3836", line: "#504945", strong: "#665c54",
      text: "#d5c4a1", textStrong: "#ebdbb2", muted: "#a89984", subtle: "#7c6f64",
      primary: "#fe8019", danger: "#fb4934", success: "#8ec07c" } },
    { id: "tokyo", name: "Tokyo Night", group: "Altri", dark: true, c: {
      shell: "#16161e", surface: "#1a1b26", s3: "#292e42", line: "#3b4261", strong: "#414868",
      text: "#a9b1d6", textStrong: "#c0caf5", muted: "#9099c0", subtle: "#565f89",
      primary: "#7aa2f7", danger: "#f7768e", success: "#9ece6a" } },
    { id: "solarized", name: "Solarized", group: "Altri", dark: false, c: {
      shell: "#eee8d5", surface: "#fdf6e3", s3: "#f3ecd8", line: "#e0d9c3", strong: "#cfc8b0",
      text: "#586e75", textStrong: "#073642", muted: "#657b83", subtle: "#93a1a1",
      primary: "#268bd2", danger: "#dc322f", success: "#2aa198" } },
  ];

  // Tavolozza completa a partire da tre colori scelti dall'utente.
  function fromCustom(u) {
    const bg = u.bg || "#1e1e2e", text = u.text || "#cdd6f4", primary = u.primary || "#cba6f7";
    const dark = lum(bg) < lum(text);
    return { id: "custom", name: "Personalizzato", group: "", dark, c: {
      shell: dark ? mix(bg, "#000000", 0.22) : mix(bg, text, 0.06),
      surface: bg,
      s3: mix(bg, text, 0.09),
      line: mix(bg, text, 0.16),
      strong: mix(bg, text, 0.26),
      text,
      textStrong: mix(text, dark ? "#ffffff" : "#000000", 0.35),
      muted: mix(text, bg, 0.3),
      subtle: mix(text, bg, 0.52),
      primary,
      danger: dark ? "#f87171" : "#dc2626",
      success: dark ? "#2dd4bf" : "#0d9488",
    } };
  }

  // Variabili CSS (di main.css e call.css) derivate da una tavolozza.
  function vars(p) {
    const c = p.c, d = p.dark;
    const deep = d ? c.shell : c.textStrong;
    const onPrimary = contrast(c.primary, "#ffffff") >= contrast(c.primary, deep) ? "#ffffff" : deep;
    const soft = (col, a) => (d ? alpha(col, a) : mix(c.surface, col, a));
    return {
      "--shell": c.shell,
      "--surface": c.surface,
      "--surface-2": mix(c.shell, c.surface, 0.5),
      "--surface-3": c.s3,
      "--line": c.line,
      "--line-strong": c.strong,
      "--text": c.text,
      "--text-strong": c.textStrong,
      "--muted": c.muted,
      "--subtle": c.subtle,
      // Barra laterale: con una tavolozza è il fondo dell'app, come prima del 2026-12-19
      // (la lastra viola è solo della tavolozza predefinita).
      "--side-bg": c.shell,
      "--side-fg": c.text,
      "--side-strong": c.textStrong,
      "--side-muted": c.muted,
      "--side-subtle": c.subtle,
      "--side-line": c.line,
      "--side-raised": c.surface,
      "--side-hover": d ? c.surface : c.line,
      "--side-active": c.surface,
      "--focus": c.primary,
      "--primary": c.primary,
      "--primary-hover": mix(c.primary, d ? "#ffffff" : "#000000", 0.14),
      "--primary-soft": soft(c.primary, d ? 0.18 : 0.12),
      "--primary-soft-text": mix(c.primary, d ? "#ffffff" : "#000000", d ? 0.3 : 0.15),
      "--primary-text": mix(c.primary, d ? "#ffffff" : "#000000", d ? 0.15 : 0.1),
      "--on-primary": onPrimary,
      "--ring": alpha(c.primary, d ? 0.35 : 0.25),
      "--danger": c.danger,
      "--danger-hover": mix(c.danger, "#000000", 0.15),
      "--danger-soft": soft(c.danger, 0.15),
      "--danger-soft-text": mix(c.danger, d ? "#ffffff" : "#000000", 0.35),
      "--success": c.success,
      "--success-soft": soft(c.success, 0.15),
      "--success-soft-text": mix(c.success, d ? "#ffffff" : "#000000", 0.35),
      "--call-bg": d ? mix(c.shell, "#000000", 0.3) : c.shell,
      "--call-tile": d ? c.surface : c.line,
      "--call-fg": c.textStrong,
      "--call-muted": c.muted,
      "--call-ctl-fg": c.textStrong,
      "--call-ctl-label": c.text,
    };
  }

  let applied = [];
  function clearVars() {
    for (const k of applied) root.style.removeProperty(k);
    applied = [];
    root.classList.remove("primary-light");
  }
  function setDark(dark) {
    root.classList.toggle("dark", dark);
    // I token del tema scuro stanno sotto `[data-theme="dark"]` (main.css, call.css).
    root.dataset.theme = dark ? "dark" : "light";
    root.style.colorScheme = dark ? "dark" : "light";
  }
  function applyPalette(p) {
    clearVars();
    const v = vars(p);
    for (const k in v) root.style.setProperty(k, v[k]);
    applied = Object.keys(v);
    // Testo scuro sul primario (es. Catppuccin): le bolle proprie usano colori scuri.
    root.classList.toggle("primary-light", v["--on-primary"] !== "#ffffff");
    setDark(p.dark);
  }

  function customColors() {
    try { return JSON.parse(get(CUSTOM_KEY) || "null"); } catch (_) { return null; }
  }
  function current() {
    const id = get(PAL_KEY);
    if (id === "custom") return customColors() ? "custom" : "default";
    return PRESETS.some((p) => p.id === id) ? id : "default";
  }
  function systemDark() { return !!(media && media.matches); }

  // Applica quanto salvato.
  function refresh() {
    const id = current();
    root.dataset.palette = id;
    if (id === "custom") return applyPalette(fromCustom(customColors()));
    const p = PRESETS.find((x) => x.id === id);
    if (p) return applyPalette(p);
    clearVars();
    const mode = get(KEY);
    setDark(mode ? mode === "dark" : systemDark());
  }

  refresh();
  if (media && media.addEventListener) {
    media.addEventListener("change", () => { if (current() === "default" && !get(KEY)) refresh(); });
  }

  // Colori per le miniature nelle Impostazioni.
  function summary(p) {
    const c = p.c;
    return { id: p.id, name: p.name, group: p.group, dark: p.dark,
      shell: c.shell, surface: c.surface, line: c.line, text: c.textStrong, primary: c.primary };
  }

  window.faxTheme = {
    isDark: () => root.classList.contains("dark"),
    // Inverte chiaro/scuro: con una tavolozza attiva torna a quella predefinita.
    toggle: () => {
      const dark = !root.classList.contains("dark");
      put(PAL_KEY, null);
      put(KEY, dark ? "dark" : "light");
      refresh();
      return dark;
    },
    // "light", "dark" oppure "system" (segue la preferenza del sistema).
    mode: () => get(KEY) || "system",
    // Imposta la modalità della tavolozza predefinita (e la riattiva).
    set: (mode) => {
      put(KEY, mode === "system" ? null : mode);
      put(PAL_KEY, null);
      refresh();
      return root.classList.contains("dark");
    },
    palettes: () => PRESETS.map(summary),
    // "default", "custom" o l'id di una tavolozza.
    palette: () => current(),
    setPalette: (id) => {
      put(PAL_KEY, id === "default" ? null : id);
      if (id === "custom" && !customColors()) put(CUSTOM_KEY, JSON.stringify(window.faxTheme.custom()));
      refresh();
      return root.classList.contains("dark");
    },
    // Colori della tavolozza personalizzata ({bg, text, primary}); se mai salvata, quelli
    // attualmente in uso.
    custom: () => {
      const s = customColors();
      if (s) return s;
      const css = getComputedStyle(root);
      const read = (k, f) => {
        const v = css.getPropertyValue(k).trim();
        return /^#[0-9a-f]{6}$/i.test(v) ? v : f;
      };
      const dark = root.classList.contains("dark");
      return {
        bg: read("--surface", dark ? "#2a2130" : "#fdfbf7"),
        text: read("--text", dark ? "#ddd5de" : "#3e3245"),
        primary: read("--primary", dark ? "#9a3fc4" : "#5f0082"),
      };
    },
    setCustom: (colors) => {
      put(CUSTOM_KEY, JSON.stringify(colors));
      put(PAL_KEY, "custom");
      refresh();
      return root.classList.contains("dark");
    },
  };
})();
