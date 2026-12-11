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

  // Site identity from [site] in config.toml — replaces the default
  // "auto-karaoke" branding in titles, splash and headers.
  fetch("/api/health").then((r) => (r.ok ? r.json() : null)).then((h) => {
    const site = h?.site || {};
    const name = (site.name || "").trim();
    const tagline = (site.tagline || "").trim();
    if (name) window.akSiteName = name;
    if (!name && !tagline) return;
    if (name) {
      document.title = document.title.replace(/auto-karaoke/gi, name);
      document.querySelectorAll(".sp-title").forEach((el) => {
        if (/auto-?karaoke/i.test(el.textContent)) el.textContent = name.toUpperCase();
      });
      document.querySelectorAll("h1").forEach((el) => {
        if (el.textContent.trim().toLowerCase() === "auto-karaoke") el.textContent = name;
      });
    }
    if (tagline) {
      const h1 = document.querySelector("header h1");
      if (h1 && !document.querySelector(".site-tagline")) {
        const d = document.createElement("div");
        d.className = "site-tagline";
        d.textContent = tagline;
        h1.after(d);
      }
    }
  }).catch(() => {});
})();
