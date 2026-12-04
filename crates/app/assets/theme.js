// Tema chiaro/scuro: preferenza salvata in localStorage, altrimenti quella di sistema.
(function () {
  const KEY = "fax-theme";
  const root = document.documentElement;
  function saved() {
    try { return localStorage.getItem(KEY); } catch (_) { return null; }
  }
  function apply(dark) {
    root.classList.toggle("dark", dark);
    root.style.colorScheme = dark ? "dark" : "light";
  }
  const media = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;
  apply(saved() ? saved() === "dark" : !!(media && media.matches));
  if (media && media.addEventListener) {
    media.addEventListener("change", (e) => { if (!saved()) apply(e.matches); });
  }
  window.faxTheme = {
    isDark: () => root.classList.contains("dark"),
    toggle: () => {
      const dark = !root.classList.contains("dark");
      apply(dark);
      try { localStorage.setItem(KEY, dark ? "dark" : "light"); } catch (_) {}
      return dark;
    },
    // "light", "dark" oppure "system" (segue la preferenza del sistema).
    mode: () => saved() || "system",
    set: (mode) => {
      try {
        if (mode === "system") localStorage.removeItem(KEY);
        else localStorage.setItem(KEY, mode);
      } catch (_) {}
      apply(mode === "system" ? !!(media && media.matches) : mode === "dark");
      return root.classList.contains("dark");
    },
  };
})();
