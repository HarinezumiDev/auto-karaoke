// Theme switcher — accent color is driven by CSS vars on <html data-theme>.
// Persisted in localStorage; later mechanics can set data-theme programmatically.
(function () {
  const THEMES = ["crimson", "azure", "verdant", "amber"];
  const saved = localStorage.getItem("ak-theme") || "crimson";
  document.documentElement.dataset.theme = THEMES.includes(saved) ? saved : "crimson";
  const apply = () => {
    const cur = document.documentElement.dataset.theme;
    document.querySelectorAll(".swatch").forEach((s) =>
      s.classList.toggle("active", s.dataset.theme === cur)
    );
  };
  apply();
  document.querySelectorAll(".swatch").forEach((s) =>
    s.addEventListener("click", () => {
      document.documentElement.dataset.theme = s.dataset.theme;
      // clear any per-song custom accent so the named theme shows through
      const rs = document.documentElement.style;
      rs.removeProperty("--accent");
      rs.removeProperty("--accent-soft");
      rs.removeProperty("--glow");
      localStorage.setItem("ak-theme", s.dataset.theme);
      apply();
    })
  );
  window.akSetTheme = (t) => {
    if (THEMES.includes(t)) {
      document.documentElement.dataset.theme = t;
      localStorage.setItem("ak-theme", t);
      apply();
    }
  };
})();
