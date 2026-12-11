const $ = (s) => document.querySelector(s);

// Auth token: ?token= in URL (first visit) or stored after that.
const AK_TOKEN = new URLSearchParams(location.search).get("token") || localStorage.getItem("ak_token") || "";
if (AK_TOKEN) localStorage.setItem("ak_token", AK_TOKEN);
const AK_SESSION = localStorage.getItem("ak_admin_session") || "";
const authHeaders = () => ({
  ...(AK_TOKEN ? { "x-ak-token": AK_TOKEN } : {}),
  ...(AK_SESSION ? { "x-ak-session": AK_SESSION } : {}),
});
const withToken = (url) => {
  const params = [];
  if (AK_TOKEN) params.push(`token=${encodeURIComponent(AK_TOKEN)}`);
  if (AK_SESSION) params.push(`session=${encodeURIComponent(AK_SESSION)}`);
  return params.length ? `${url}${url.includes("?") ? "&" : "?"}${params.join("&")}` : url;
};

function escapeHtml(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}
function fmtDuration(ms) {
  if (!ms) return "";
  const s = Math.round(ms / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

// Per-user "my projects" — library songs the visitor saved locally.
const MY_KEY = "ak-my-projects";
function myProjects() {
  try { return JSON.parse(localStorage.getItem(MY_KEY)) || []; } catch { return []; }
}
function isAdded(id) { return myProjects().some((p) => p.id === id); }
function addToProjects(p) {
  const list = myProjects().filter((x) => x.id !== p.id);
  list.unshift({
    id: p.id, title: p.title, artist: p.artist, duration_ms: p.duration_ms,
    cover_url: p.cover_url, karaoke_theme: p.karaoke_theme,
    has_stems: p.has_stems, has_lyrics: p.has_lyrics,
  });
  localStorage.setItem(MY_KEY, JSON.stringify(list.slice(0, 200)));
}

let projects = [];

async function load() {
  const r = await fetch("/api/projects?library=1", { headers: authHeaders() });
  if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.statusText);
  projects = (await r.json()).projects || [];
  render("");
}

function songBadges(p) {
  return [
    p.has_stems ? `<span class="badge on">stems</span>` : "",
    p.has_lyrics ? `<span class="badge on">lyrics</span>` : "",
  ].join("");
}

function coverHtml(p, cls = "lib-cover") {
  return p.cover_url
    ? `<img class="${cls}" src="${withToken(p.cover_url)}" alt="" loading="lazy" />`
    : `<div class="${cls} lib-cover-fb"><span>♪</span></div>`;
}

// iTunes fallback art for cards without a bundled cover.
function attachItunesArt(card, p) {
  const q = [p.artist, p.title].filter(Boolean).join(" ");
  if (!q) return;
  const img = document.createElement("img");
  img.className = "lib-cover";
  img.alt = "";
  img.loading = "lazy";
  img.hidden = true;
  img.onload = () => {
    img.hidden = false;
    card.querySelector(".lib-cover-fb")?.remove();
  };
  card.insertBefore(img, card.querySelector(".lib-info"));
  fetch(`https://itunes.apple.com/search?term=${encodeURIComponent(q)}&entity=song&limit=1`)
    .then((r) => r.json())
    .then((d) => {
      const url = d.results?.[0]?.artworkUrl100;
      if (url) img.src = url.replace("100x100bb", "600x600bb");
      else img.remove();
    })
    .catch(() => img.remove());
}

function render(query) {
  const q = query.trim().toLowerCase();
  const grid = $("#lib-grid");
  const filtered = q
    ? projects.filter((p) =>
        `${p.title || ""} ${p.artist || ""}`.toLowerCase().includes(q))
    : projects;
  $("#lib-count").textContent = `${filtered.length} / ${projects.length}`;
  $("#lib-empty").hidden = filtered.length > 0;
  grid.innerHTML = "";
  for (const p of filtered) {
    const card = document.createElement("div");
    card.className = "lib-card";
    card.tabIndex = 0;
    card.innerHTML = `
      ${coverHtml(p)}
      <button class="lib-add${isAdded(p.id) ? " added" : ""}" title="${isAdded(p.id) ? "In your projects" : "Add to projects"}">${isAdded(p.id) ? "✓" : "+"}</button>
      <div class="lib-info">
        <div class="lib-title">${escapeHtml(p.title || p.id)}</div>
        <div class="meta">${escapeHtml(p.artist || "")} ${fmtDuration(p.duration_ms)}</div>
        <div class="lib-badges">${songBadges(p)}</div>
      </div>`;
    card.addEventListener("click", () => openPreview(p));
    card.addEventListener("keydown", (e) => { if (e.key === "Enter") openPreview(p); });
    card.querySelector(".lib-add").addEventListener("click", (e) => {
      e.stopPropagation();
      addToProjects(p);
      toast(isAdded(p.id) ? "Added to projects" : "Already in projects");
      render($("#lib-search").value);
    });
    if (!p.cover_url) attachItunesArt(card, p);
    grid.appendChild(card);
  }
}

// ---- preview modal ----

let previewProject = null;

function openPreview(p) {
  previewProject = p;
  const modal = $("#lib-preview");
  const accent = p.karaoke_theme?.accent || "#ff2b2b";
  modal.style.setProperty("--accent", accent);
  modal.style.setProperty("--accent-soft", `color-mix(in srgb, ${accent} 14%, transparent)`);
  modal.style.setProperty("--glow", `color-mix(in srgb, ${accent} 45%, transparent)`);
  $("#lp-title").textContent = p.title || p.id;
  $("#lp-artist").textContent = p.artist || "";
  $("#lp-meta").textContent = [fmtDuration(p.duration_ms), p.has_stems ? "stems" : "", p.has_lyrics ? "lyrics" : ""].filter(Boolean).join(" · ");
  $("#lp-badges").innerHTML = songBadges(p);
  const cover = $("#lp-cover");
  cover.hidden = !p.cover_url;
  cover.onerror = () => { cover.hidden = true; };
  if (p.cover_url) cover.src = withToken(p.cover_url);
  $("#lp-open").href = `/project?id=${p.id}${AK_TOKEN ? `&token=${encodeURIComponent(AK_TOKEN)}` : ""}`;
  syncAddBtn();
  modal.hidden = false;
}
function closePreview() {
  $("#lib-preview").hidden = true;
  previewProject = null;
}
function syncAddBtn() {
  const btn = $("#lp-add");
  if (!previewProject) return;
  const added = isAdded(previewProject.id);
  btn.textContent = added ? "✓ In projects" : "+ Add to projects";
  btn.classList.toggle("added", added);
}
$("#lp-add").addEventListener("click", () => {
  if (!previewProject) return;
  addToProjects(previewProject);
  toast(isAdded(previewProject.id) ? "Added to projects" : "Already in projects");
  syncAddBtn();
  render($("#lib-search").value);
});
$("#lp-close").addEventListener("click", closePreview);
$("#lib-preview .lp-backdrop").addEventListener("click", closePreview);
document.addEventListener("keydown", (e) => { if (e.key === "Escape") closePreview(); });

function toast(msg) {
  let el = document.querySelector(".toast");
  if (!el) {
    el = document.createElement("div");
    el.className = "toast";
    document.body.appendChild(el);
  }
  el.textContent = msg;
  el.classList.add("show");
  clearTimeout(el._t);
  el._t = setTimeout(() => el.classList.remove("show"), 2500);
}

$("#lib-search").addEventListener("input", (e) => render(e.target.value));

load()
  .catch((e) => { $("#lib-empty").hidden = false; $("#lib-empty").textContent = e.message; })
  .finally(() => window.__akHideSplash?.());
