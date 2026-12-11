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

let projects = [];

async function load() {
  const r = await fetch("/api/projects?library=1", { headers: authHeaders() });
  if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.statusText);
  projects = (await r.json()).projects || [];
  render("");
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
    const card = document.createElement("a");
    card.className = "lib-card";
    card.href = `/project?id=${p.id}${AK_TOKEN ? `&token=${encodeURIComponent(AK_TOKEN)}` : ""}`;
    const cover = p.cover_url
      ? `<img class="lib-cover" src="${withToken(p.cover_url)}" alt="" loading="lazy" />`
      : `<div class="lib-cover lib-cover-fb"><span>♪</span></div>`;
    const badges = [
      p.has_stems ? `<span class="badge on">stems</span>` : "",
      p.has_lyrics ? `<span class="badge on">lyrics</span>` : "",
    ].join("");
    card.innerHTML = `
      ${cover}
      <div class="lib-info">
        <div class="lib-title">${escapeHtml(p.title || p.id)}</div>
        <div class="meta">${escapeHtml(p.artist || "")} ${fmtDuration(p.duration_ms)}</div>
        <div class="lib-badges">${badges}</div>
      </div>`;
    if (!p.cover_url) {
      const q = [p.artist, p.title].filter(Boolean).join(" ");
      if (q) {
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
    }
    grid.appendChild(card);
  }
}

$("#lib-search").addEventListener("input", (e) => render(e.target.value));

load()
  .catch((e) => { $("#lib-empty").hidden = false; $("#lib-empty").textContent = e.message; })
  .finally(() => window.__akHideSplash?.());
