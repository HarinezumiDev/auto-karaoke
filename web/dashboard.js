const $ = (s) => document.querySelector(s);
const SESSION_KEY = "ak_admin_session";
const SESSION = localStorage.getItem(SESSION_KEY) || "";
if (!SESSION) location.href = "/auth";

const api = {
  async req(method, path, body, isForm = false) {
    const r = await fetch(`/api${path}`, {
      method,
      body: isForm ? body : body ? JSON.stringify(body) : undefined,
      headers: {
        "x-ak-session": SESSION,
        ...(body && !isForm ? { "Content-Type": "application/json" } : {}),
      },
    });
    if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.statusText);
    return r.status === 204 ? null : r.json();
  },
  get: (p) => api.req("GET", p),
  post: (p, b) => api.req("POST", p, b),
  postForm: (p, b) => api.req("POST", p, b, true),
  patch: (p, b) => api.req("PATCH", p, b),
  del: (p) => api.req("DELETE", p),
};

function toast(msg, isErr = false) {
  const el = $("#dash-msg");
  el.textContent = msg;
  el.className = isErr ? "err" : "ok";
  el.style.display = "block";
  clearTimeout(el._t);
  el._t = setTimeout(() => (el.style.display = "none"), 4000);
}

function escapeHtml(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}
function fmtDuration(ms) {
  if (!ms) return "";
  const s = Math.round(ms / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}
const withSession = (url) => `${url}${url.includes("?") ? "&" : "?"}session=${encodeURIComponent(SESSION)}`;
const destParam = () => `dest=${$("#dash-dest")?.value || "projects"}`;

// ---------- tabs ----------
document.querySelectorAll(".tab").forEach((t) =>
  t.addEventListener("click", () => {
    document.querySelectorAll(".tab").forEach((x) => x.classList.toggle("active", x === t));
    document.querySelectorAll(".tabpane").forEach((p) => (p.hidden = p.id !== `tab-${t.dataset.tab}`));
    if (t.dataset.tab === "stats") loadStats();
    if (t.dataset.tab === "jobs") loadJobs();
    if (t.dataset.tab === "library") loadLibrary();
  })
);

// ---------- library tab ----------
let libProjects = [];

async function loadLibrary() {
  const { projects } = await api.get("/projects?all=1");
  libProjects = projects.filter((p) => p.library);
  const sel = $("#dash-lib-proj");
  sel.innerHTML = "";
  for (const p of libProjects) {
    const o = document.createElement("option");
    o.value = p.id;
    o.textContent = `${p.title || p.id.slice(0, 8)} — ${p.artist || ""}`;
    sel.appendChild(o);
  }
  renderLibrary("");
}

function renderLibrary(query) {
  const q = query.trim().toLowerCase();
  const grid = $("#dash-grid");
  const filtered = q
    ? libProjects.filter((p) => `${p.title || ""} ${p.artist || ""}`.toLowerCase().includes(q))
    : libProjects;
  $("#dash-count").textContent = `${filtered.length} / ${libProjects.length}`;
  $("#dash-empty").hidden = filtered.length > 0;
  grid.innerHTML = "";
  for (const p of filtered) {
    const card = document.createElement("div");
    card.className = "lib-card";
    const cover = p.cover_url
      ? `<img class="lib-cover" src="${withSession(p.cover_url)}" alt="" loading="lazy" />`
      : `<div class="lib-cover lib-cover-fb"><span>♪</span></div>`;
    card.innerHTML = `
      ${cover}
      <div class="card-acts">
        <a class="card-act" href="/project?id=${p.id}${SESSION ? `&session=${encodeURIComponent(SESSION)}` : ""}" title="open"><svg viewBox="0 0 24 24"><path d="M12 4l-1.4 1.4 5.1 5.2H4v2h11.7l-5.1 5.2L12 19l8-8z"/></svg></a>
        <button class="card-act" data-del="${p.id}" title="delete"><svg viewBox="0 0 24 24"><path d="M19 6.4 17.6 5 12 10.6 6.4 5 5 6.4 10.6 12 5 17.6 6.4 19 12 13.4 17.6 19 19 17.6 13.4 12z"/></svg></button>
      </div>
      <div class="lib-info">
        <div class="lib-title">${escapeHtml(p.title || p.id)}</div>
        <div class="meta">${escapeHtml(p.artist || "")} ${fmtDuration(p.duration_ms)}</div>
        <div class="lib-badges">
          ${p.has_stems ? "" : `<span class="badge">no stems</span>`}
          ${p.has_lyrics ? "" : `<span class="badge">no lyrics</span>`}
        </div>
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
  grid.querySelectorAll("[data-del]").forEach((b) =>
    b.addEventListener("click", async () => {
      if (!confirm("Delete this library project?")) return;
      try { await api.del(`/projects/${b.dataset.del}`); toast("deleted"); loadLibrary(); }
      catch (e) { toast(e.message, true); }
    })
  );
}

$("#dash-search").addEventListener("input", (e) => renderLibrary(e.target.value));
$("#dash-refresh").addEventListener("click", loadLibrary);

function setProg(bar, label, pct, frac, stage) {
  const fill = bar.querySelector(".progress > div") || bar.querySelector("div");
  if (fill) fill.style.width = `${Math.round((frac || 0) * 100)}%`;
  if (stage) label.textContent = stage;
  if (pct) pct.textContent = `${Math.round((frac || 0) * 100)}%`;
}

// opts.name prefixes the stage with the file/project name; opts.offset reserves
// the leading fraction of the bar for the upload phase (job progress maps into
// the rest).
function watchJob(jobId, bar, label, pct, opts = {}) {
  const { name = "", offset = 0 } = opts;
  const show = (progress, stage) => {
    const frac = offset + (progress || 0) * (1 - offset);
    const text = [name, stage].filter(Boolean).join(" · ");
    setProg(bar, label, pct, frac, text || "working…");
  };
  const onDone = () => { show(1, "done"); toast("job done"); loadLibrary(); };
  const onError = (err) => {
    label.textContent = err || "error";
    label.style.color = "var(--warn)";
    toast(err || "job failed", true);
    loadLibrary();
  };
  let finished = false;
  let poll = null;
  const finish = (fn) => {
    if (finished) return;
    finished = true;
    clearInterval(poll);
    fn();
  };
  bar.hidden = false;
  label.style.color = "";
  // Poll fallback: SSE can be silently buffered/dropped by reverse proxies.
  const sync = () => api.get(`/jobs/${jobId}`).then(({ job }) => {
    if (job.status === "done") finish(onDone);
    else if (job.status === "error") finish(() => onError(job.error));
    else if (job.progress > 0 || job.stage) show(job.progress, job.stage);
  }).catch(() => {});
  sync();
  poll = setInterval(sync, 2500);
  const connect = () => {
    const es = new EventSource(`/api/jobs/events?job_id=${jobId}&session=${encodeURIComponent(SESSION)}`);
    es.addEventListener("job", (ev0) => {
      const ev = JSON.parse(ev0.data);
      if (ev.update.type === "progress") {
        show(ev.update.progress, ev.update.stage);
      } else if (ev.update.type === "done") {
        es.close(); finish(onDone);
      } else if (ev.update.type === "error") {
        es.close(); finish(() => onError(ev.update.error));
      }
    });
    es.onerror = () => { es.close(); if (!finished) setTimeout(connect, 3000); };
  };
  connect();
}

// Upload via XHR — fetch can't report upload progress.
function uploadWithProgress(file) {
  const bar = $("#dash-ingest-prog"), label = $("#dash-ip-label"), pct = $("#dash-ip-pct");
  return new Promise((resolve, reject) => {
    bar.hidden = false;
    label.style.color = "";
    const xhr = new XMLHttpRequest();
    xhr.open("POST", `/api/projects/upload?${destParam()}`);
    xhr.setRequestHeader("x-ak-session", SESSION);
    xhr.upload.onprogress = (e) => {
      if (e.lengthComputable && e.total > 0) {
        setProg(bar, label, pct, (e.loaded / e.total) * 0.85, `uploading ${file.name}`);
      } else {
        setProg(bar, label, pct, 0.4, `uploading ${file.name}`);
      }
    };
    xhr.onload = () => {
      try {
        const d = JSON.parse(xhr.responseText);
        if (xhr.status >= 200 && xhr.status < 300) resolve(d);
        else reject(new Error(d.error || xhr.statusText));
      } catch { reject(new Error(xhr.statusText)); }
    };
    xhr.onerror = () => reject(new Error("network error"));
    const fd = new FormData();
    fd.append("file", file);
    xhr.send(fd);
  });
}

$("#dash-file").addEventListener("change", async (e) => {
  const f = e.target.files[0];
  e.target.value = "";
  if (!f) return;
  try {
    const d = await uploadWithProgress(f);
    watchJob(d.job_id, $("#dash-ingest-prog"), $("#dash-ip-label"), $("#dash-ip-pct"), { name: f.name, offset: 0.85 });
    loadLibrary();
  } catch (err) { toast(err.message, true); }
});

$("#dash-dropzone").addEventListener("click", () => $("#dash-file").click());
let pendingYt = null; // {url, meta}

$("#dash-yt-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const url = $("#dash-yt-url").value.trim();
  if (!url) return;
  const btn = $("#dash-yt-btn");
  btn.disabled = true;
  $("#dash-ingest-prog").hidden = false;
  $("#dash-ip-label").textContent = "fetching video info";
  $("#dash-yt-preview").hidden = true;
  try {
    const r = await api.post("/resolve-url", { url });
    $("#dash-ingest-prog").hidden = true;
    pendingYt = { url, meta: r.meta };
    $("#dash-yp-title").textContent = r.title || r.uploader || "Untitled";
    $("#dash-yp-artist").textContent = r.artist || "";
    $("#dash-yp-dur").textContent = fmtDuration(r.duration_ms || 0);
    const thumb = $("#dash-yp-thumb");
    thumb.hidden = true;
    thumb.onerror = () => { thumb.hidden = true; };
    if (r.thumbnail) thumb.src = r.thumbnail;
    $("#dash-yt-preview").hidden = false;
    btn.disabled = false;
  } catch (err) {
    $("#dash-ingest-prog").hidden = true;
    toast(err.message, true);
    btn.disabled = false;
  }
});

$("#dash-yp-cancel").addEventListener("click", () => {
  pendingYt = null;
  $("#dash-yt-preview").hidden = true;
});

$("#dash-yp-confirm").addEventListener("click", async () => {
  if (!pendingYt) return;
  const { url, meta } = pendingYt;
  pendingYt = null;
  $("#dash-yt-preview").hidden = true;
  try {
    const d = await api.post(`/projects/from-url?${destParam()}`, { url, meta });
    watchJob(d.job_id, $("#dash-ingest-prog"), $("#dash-ip-label"), $("#dash-ip-pct"), { name: d.project?.title || "youtube" });
    $("#dash-yt-url").value = "";
    loadLibrary();
  } catch (err) { toast(err.message, true); }
});

$("#dash-lib-sep").addEventListener("click", async () => {
  const pid = $("#dash-lib-proj").value;
  if (!pid) return;
  try {
    const d = await api.post(`/projects/${pid}/separate`, { quality: $("#dash-lib-quality").value });
    watchJob(d.job_id, $("#dash-lib-prog"), $("#dash-lp-label"), $("#dash-lp-pct"));
    $("#dash-lp-bar").style.width = "0%";
  } catch (e) { toast(e.message, true); }
});
$("#dash-lib-transcribe").addEventListener("click", async () => {
  const pid = $("#dash-lib-proj").value;
  if (!pid) return;
  try {
    const d = await api.post(`/projects/${pid}/transcribe`, { model: "small", device: "auto", compute: "auto", diarize: false, source: "working" });
    watchJob(d.job_id, $("#dash-lib-prog"), $("#dash-lp-label"), $("#dash-lp-pct"));
    $("#dash-lp-bar").style.width = "0%";
  } catch (e) { toast(e.message, true); }
});

// ---------- stats tab ----------
function statCard(k, v, s = "") {
  return `<div class="stat-card"><div class="k">${escapeHtml(k)}</div><div class="v">${escapeHtml(v)}</div>${s ? `<div class="s">${escapeHtml(s)}</div>` : ""}</div>`;
}

async function loadStats() {
  const s = await api.get("/stats");
  const uptime = s.uptime_secs >= 3600
    ? `${Math.floor(s.uptime_secs / 3600)}h ${Math.floor((s.uptime_secs % 3600) / 60)}m`
    : s.uptime_secs >= 60 ? `${Math.floor(s.uptime_secs / 60)}m ${s.uptime_secs % 60}s` : `${s.uptime_secs}s`;
  const jobsByKind = Object.entries(s.jobs.by_kind)
    .map(([k, v]) => `${k}: ${v.done}/${v.total}${v.error ? ` (${v.error} err)` : ""}`)
    .join("\n");
  const tools = Object.entries(s.tools).map(([k, v]) => `${k}: ${v ? "ok" : "MISSING"}`).join("\n");
  $("#dash-stats").innerHTML = [
    statCard("Uptime", uptime),
    statCard("Version", s.version),
    statCard("Projects", `${s.projects.user} own · ${s.projects.library} library`),
    statCard("Jobs", `${s.jobs.total} total`, `max concurrent: ${s.jobs.max_concurrent}`),
    statCard("Data dir", `${(s.disk.data_bytes / 1048576).toFixed(0)} MiB`, `library: ${(s.disk.library_bytes / 1048576).toFixed(0)} MiB`),
    statCard("Sessions", s.auth.active_sessions, `ttl ${Math.round(s.auth.session_ttl_secs / 3600)}h`),
    statCard("Auth token", s.auth.token_configured ? "configured" : "open access"),
  ].join("");
  const kv = [];
  kv.push(`<dt>features</dt><dd>${Object.entries(s.features).map(([k, v]) => `${k.replace("allow_", "")}: ${v ? "on" : "OFF"}`).join(" · ")}</dd>`);
  kv.push(`<dt>upload limits</dt><dd>file ${s.uploads.max_upload_mb} MiB · archive ${s.uploads.max_archive_mb} MiB · ${s.uploads.max_archive_files} entries · extract ${s.uploads.max_extract_mb} MiB</dd>`);
  kv.push(`<dt>jobs by kind</dt><dd style="white-space:pre-line">${escapeHtml(jobsByKind) || "none"}</dd>`);
  kv.push(`<dt>tools</dt><dd style="white-space:pre-line">${escapeHtml(tools)}</dd>`);
  kv.push(`<dt>data dir</dt><dd>${escapeHtml(s.disk.data_dir)}</dd>`);
  $("#dash-config").innerHTML = kv.join("");
}

// ---------- jobs tab ----------
async function loadJobs() {
  const { jobs } = await api.get("/jobs");
  const ul = $("#dash-jobs");
  $("#dash-jobs-empty").hidden = jobs.length > 0;
  ul.innerHTML = "";
  const sorted = [...jobs].sort((a, b) => (b.created_at || 0) - (a.created_at || 0)).slice(0, 50);
  for (const j of sorted) {
    const li = document.createElement("li");
    li.className = "li-job";
    li.innerHTML = `
      <span class="status-dot ${j.status === "running" ? "running" : j.status === "done" ? "done" : j.status === "error" ? "error" : ""}"></span>
      <div class="li-main">
        <span class="li-title">${escapeHtml(j.kind)}${j.project_id ? ` · ${escapeHtml(j.project_id.slice(0, 8))}` : ""}</span>
        <span class="meta">${escapeHtml(j.stage || "")}${j.error ? ` — ${escapeHtml(j.error)}` : ""}</span>
      </div>
      <span class="meta">${Math.round((j.progress || 0) * 100)}%</span>`;
    ul.appendChild(li);
  }
}
setInterval(() => { if (!$("#tab-jobs").hidden) loadJobs(); }, 4000);

// boot: verify session, load library tab
api.get("/stats")
  .catch(() => { localStorage.removeItem(SESSION_KEY); location.href = "/auth"; })
  .finally(() => {
    loadLibrary().catch((e) => toast(e.message, true));
    window.__akHideSplash?.();
  });
