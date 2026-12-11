const $ = (s) => document.querySelector(s);
const id = new URLSearchParams(location.search).get("id");
if (!id) location.href = "/";

// Auth token: ?token= in URL (first visit) or stored after that.
const AK_TOKEN = new URLSearchParams(location.search).get("token") || localStorage.getItem("ak_token") || "";
if (AK_TOKEN) localStorage.setItem("ak_token", AK_TOKEN);
const AK_SESSION = new URLSearchParams(location.search).get("session") || localStorage.getItem("ak_admin_session") || "";
if (AK_SESSION) localStorage.setItem("ak_admin_session", AK_SESSION);
const authHeaders = () => ({
  ...(AK_TOKEN ? { "x-ak-token": AK_TOKEN } : {}),
  ...(AK_SESSION ? { "x-ak-session": AK_SESSION } : {}),
});

const api = {
  async req(method, path, body, isForm = false) {
    const r = await fetch(`/api${path}`, {
      method,
      body: isForm ? body : body ? JSON.stringify(body) : undefined,
      headers: { ...authHeaders(), ...(body && !isForm ? { "Content-Type": "application/json" } : {}) },
    });
    if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.statusText);
    return r.status === 204 ? null : r.json();
  },
  get: (p) => api.req("GET", p),
  post: (p, b) => api.req("POST", p, b),
  patch: (p, b) => api.req("PATCH", p, b),
  del: (p) => api.req("DELETE", p),
};

function toast(msg, err = false) {
  let el = document.querySelector(".toast");
  if (!el) { el = document.createElement("div"); el.className = "toast"; document.body.appendChild(el); }
  el.textContent = msg; el.classList.toggle("error", err); el.classList.add("show");
  clearTimeout(el._t); el._t = setTimeout(() => el.classList.remove("show"), 4000);
}
const fmt = (ms) => ms ? `${Math.floor(ms / 60000)}:${String(Math.round(ms / 1000) % 60).padStart(2, "0")}` : "";
const fmtT = (sec) => (isFinite(sec) && sec > 0) ? fmt(sec * 1000) : "0:00";
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

const ICONS = {
  play: '<svg viewBox="0 0 24 24"><path d="M8 5v14l11-7z"/></svg>',
  x: '<svg viewBox="0 0 24 24"><path d="M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"/></svg>',
  dl: '<svg viewBox="0 0 24 24"><path d="M19 9h-4V3H9v6H5l7 7 7-7zM5 18v2h14v-2H5z"/></svg>',
};

let project = null;
const player = $("#player");
// Server feature flags (from /api/health). null = unknown → show everything.
let FEATURES = null;
// Whether the auth token is configured server-side (null = unknown).
let AUTH_CFG = null;
// Verified admin: /api/stats is admin-only, so a 200 means real credentials.
// LocalStorage may hold a stale session — never trust it for UI decisions.
let IS_ADMIN = false;

// Hide controls whose backing feature is disabled. Admin sessions bypass
// flags server-side, so they keep the full UI.
function applyFeatureVisibility() {
  if (!FEATURES || IS_ADMIN) return;
  const hide = (sel) => $(sel)?.classList.add("ro-hide");
  if (!FEATURES.allow_separation) {
    for (const s of ["#sep-btn", "#quality", "#sep-progress", "#quality-info"]) hide(s);
  }
  if (!FEATURES.allow_transcription) {
    for (const s of ["#asr-btn", "#asr-model", "#asr-device", "#asr-diarize", "#asr-progress"]) hide(s);
  }
  if (!FEATURES.allow_auto_lyrics) {
    for (const s of ["#lyr-search", "#lyr-use", "#lyr-results"]) hide(s);
  }
}

// ================= setup =================

async function load() {
  const [projRes, health, statsRes] = await Promise.all([
    api.get(`/projects/${id}`),
    api.get("/health").catch(() => null),
    api.get("/stats").then(() => true).catch(() => false),
  ]);
  FEATURES = health?.features || null;
  AUTH_CFG = health ? !!health.auth_token_configured : null;
  IS_ADMIN = statsRes;
  if (!IS_ADMIN && AK_SESSION) {
    // Stale/expired session — drop it so other pages treat us as public too.
    localStorage.removeItem("ak_admin_session");
  }
  const { project: p } = projRes;
  project = p;
  $("#title").textContent = p.title || p.id.slice(0, 8);
  if (p.library) {
    $("#back-link").href = "/library";
    // Takes/mixes panels are per-user artifacts — meaningless on a shared
    // library track. Theme/record prefs stay available (localStorage-backed).
    for (const s of ["#local-takes-panel", "#server-takes-panel", "#mixes-panel"]) {
      $(s)?.classList.add("ro-hide");
    }
    if (!IS_ADMIN) {
      applyReadOnly();
    }
  }
  document.title = `${p.title || "project"} — ${window.akSiteName || "auto-karaoke"}`;
  $("#export-btn").hidden = !(IS_ADMIN || AUTH_CFG === false);
  $("#meta-artist").value = p.artist || "";
  $("#meta-title").value = p.title || "";
  $("#lyr-artist").value = p.artist || "";
  $("#lyr-title").value = p.title || "";
  renderBadges();
  renderSources();
  await loadLyrics();
  await renderSubs();
  renderPerfSetup();
  applyPerfAccent();
  maybeAutoTheme();
  ensureSpeakerTheme();
  renderLocalTakes();
  renderTakes();
  renderMixes();
  applyFeatureVisibility();
  resumeJobWatch();
}

function renderBadges() {
  const b = $("#badges");
  const items = [];
  if (project.working_audio) items.push(["audio", 1]);
  if (project.instrumental) items.push(["stems", 1]);
  if (project.vocals) items.push(["vocals stem", 1]);
  if (project.lyrics_file || userPrefs().lyrics) items.push(["lyrics", 1]);
  if (project.subtitles_file) items.push(["subtitles", 1]);
  if (project.library) items.push([IS_ADMIN ? "library" : "library · read-only", 0]);
  b.innerHTML = items.map(([t, on]) => `<span class="badge${on ? " on" : ""}">${t}</span>`).join("");
}

// Append the auth token for URLs loaded by <audio>/<img> (can't set headers).
function withToken(url) {
  const params = [];
  if (AK_TOKEN) params.push(`token=${encodeURIComponent(AK_TOKEN)}`);
  if (AK_SESSION) params.push(`session=${encodeURIComponent(AK_SESSION)}`);
  return params.length ? `${url}${url.includes("?") ? "&" : "?"}${params.join("&")}` : url;
}

function fileUrl(rel) { return withToken(`/api/projects/${id}/files/${rel}`); }

// Read-only shared projects (library, non-admin): cosmetic prefs — accent,
// speaker colors, record-on-start — are kept per-user in localStorage and
// never written to the shared project meta.
function themeRO() { return !!(project && project.library && !IS_ADMIN); }
function userPrefs() {
  try { return JSON.parse(localStorage.getItem(`ak-pref-${id}`)) || {}; } catch { return {}; }
}
function saveUserPrefs(patch) {
  localStorage.setItem(`ak-pref-${id}`, JSON.stringify({ ...userPrefs(), ...patch }));
}
function effKt() {
  const kt = { ...(project.karaoke_theme || {}) };
  if (themeRO()) {
    const p = userPrefs();
    if (p.accent) kt.accent = p.accent;
    if (p.speakers) kt.speakers = { ...(kt.speakers || {}), ...p.speakers };
  }
  return kt;
}
function wantRecOnStart() { return themeRO() ? !!userPrefs().recStart : !!project.record_on_start; }

// Library projects are read-only: hide controls that write shared project
// data. Cosmetic prefs (theme, anim, speakers, record-on-start) stay — they
// persist per-user via localStorage (see themeRO/userPrefs).
function applyReadOnly() {
  document.body.classList.add("ro");
  for (const sel of [
    "#meta-save", "#sep-btn", "#asr-btn", "#subs-as-lyrics",
  ]) {
    const el = $(sel);
    if (el) el.closest("label")?.classList.add("ro-hide") || el.classList.add("ro-hide");
  }
  $("#meta-artist").disabled = $("#meta-title").disabled = true;
}

function setPlayerSource(v) {
  const rel = v === "working" ? project.working_audio : project[v];
  if (rel) player.src = fileUrl(rel);
}

function renderSources() {
  const sel = $("#source-select");
  const has = { working: !!project.working_audio, instrumental: !!project.instrumental, vocals: !!project.vocals };
  [...sel.options].forEach((o) => { o.disabled = !has[o.value]; });
  if (!has[sel.value]) sel.value = has.working ? "working" : has.instrumental ? "instrumental" : "vocals";
  const src = has[sel.value] ? sel.value : null;
  if (src) player.src = fileUrl(project[src === "working" ? "working_audio" : src]);
  $("#sep-btn").disabled = !project.working_audio;
  $("#sep-btn").textContent = project.instrumental ? "Re-separate" : "Separate stems";
  $("#start-karaoke").disabled = !project.working_audio;
  $("#start-hint").hidden = !!project.working_audio;
  sel._ddSync?.();
  syncVersionSelect();
}

// Karaoke version choice: instrumental needs separated stems.
function syncVersionSelect() {
  const sel = $("#karaoke-version");
  const instOpt = [...sel.options].find((o) => o.value === "instrumental");
  instOpt.disabled = !project.instrumental;
  $("#version-hint").textContent = project.instrumental ? "" : "needs stems — run separation";
  const saved = localStorage.getItem("ak-karaoke-version");
  sel.value = saved === "working" || (saved === "instrumental" && project.instrumental)
    ? saved
    : project.instrumental ? "instrumental" : "working";
  sel._ddSync?.();
}

$("#source-select").addEventListener("change", () => setPlayerSource($("#source-select").value));
$("#export-btn").addEventListener("click", async () => {
  const btn = $("#export-btn"), bar = $("#export-progress");
  btn.disabled = true;
  try {
    const { job_id } = await api.post(`/projects/${id}/export`, {});
    watchJob(job_id, bar, () => {
      btn.disabled = false;
      location.href = withToken(`/api/projects/${id}/export?job_id=${job_id}`);
    }, () => { btn.disabled = false; });
  } catch (e) {
    toast(e.message, true);
    btn.disabled = false;
  }
});
$("#meta-save").addEventListener("click", async () => {
  try {
    await api.patch(`/projects/${id}`, { title: $("#meta-title").value, artist: $("#meta-artist").value });
    toast("Saved"); load();
  } catch (e) { toast(e.message, true); }
});

// ---- pipeline jobs ----

const watchedJobs = new Set();

function watchJob(jobId, bar, onDone, onError) {
  if (watchedJobs.has(jobId)) return;
  watchedJobs.add(jobId);
  bar.hidden = false;
  const fill = bar.querySelector("div");
  // Visible stage + percent right next to the bar (header #job-status is easy to miss).
  let label = bar.parentElement.querySelector(".job-label");
  if (!label) {
    label = document.createElement("span");
    label.className = "meta job-label";
    bar.after(label);
  }
  let finished = false;
  const show = (progress, stage) => {
    if (typeof progress === "number") fill.style.width = `${Math.round(progress * 100)}%`;
    const pct = typeof progress === "number" ? ` — ${Math.round(progress * 100)}%` : "";
    label.textContent = stage ? `${stage}${pct}` : "";
    if (stage) $("#job-status").textContent = stage;
  };
  const finish = (ok, err) => {
    if (finished) return;
    finished = true;
    clearInterval(poll);
    es.close();
    bar.hidden = true;
    // Keep a persistent result label — a 4s toast is not a status.
    label.classList.remove("job-err");
    if (ok) {
      label.textContent = "done";
      $("#job-status").textContent = "";
      toast("Done"); onDone && onDone();
    } else {
      label.textContent = `failed: ${err || "unknown"}`;
      label.classList.add("job-err");
      $("#job-status").textContent = "";
      toast(`Job failed: ${err || "unknown"}`, true);
      onError && onError(err);
    }
  };
  const applyJob = (job) => {
    if (job.status === "done") return finish(true);
    if (job.status === "error") return finish(false, job.error);
    show(job.progress, job.status === "queued" ? "queued" : job.stage);
  };
  $("#job-status").textContent = "starting…";
  const es = new EventSource(`/api/jobs/events?job_id=${jobId}${AK_TOKEN ? `&token=${encodeURIComponent(AK_TOKEN)}` : ""}${AK_SESSION ? `&session=${encodeURIComponent(AK_SESSION)}` : ""}`);
  es.addEventListener("job", (ev0) => {
    const ev = JSON.parse(ev0.data);
    if (ev.update.type === "progress") {
      show(ev.update.progress, ev.update.stage);
    } else if (ev.update.type === "done") {
      finish(true);
    } else if (ev.update.type === "error") {
      finish(false, ev.update.error);
    }
  });
  es.onerror = () => { if (!finished) $("#job-status").textContent = "reconnecting…"; };
  // Poll fallback: SSE can miss early events or drop silently.
  const poll = setInterval(() => {
    api.get(`/jobs/${jobId}`).then((d) => applyJob(d.job)).catch(() => {});
  }, 2500);
  api.get(`/jobs/${jobId}`).then((d) => applyJob(d.job)).catch(() => {});
}

// Re-attach to a running pipeline job after reload, and surface the outcome
// of a job that finished while the page was closed.
async function resumeJobWatch() {
  try {
    const { jobs } = await api.get("/jobs");
    const mine = (jobs || []).filter((j) => j.project_id === id);
    const active = mine
      .filter((j) => j.status === "queued" || j.status === "running")
      .sort((a, b) => b.created_at - a.created_at)[0];
    if (active) {
      const barFor = { transcribe: $("#asr-progress"), export: $("#export-progress") }[active.kind] || $("#sep-progress");
      if (["separation", "transcribe", "export"].includes(active.kind)) {
        watchJob(active.id, barFor, () => {
          if (active.kind === "export") {
            location.href = withToken(`/api/projects/${id}/export?job_id=${active.id}`);
          } else load();
        });
      }
      return;
    }
    // No active job: show a recent failure persistently (toasts are transient).
    const failed = mine
      .filter((j) => j.status === "error" && Date.now() / 1000 - j.created_at < 3600)
      .sort((a, b) => b.created_at - a.created_at)[0];
    if (failed && ["separation", "transcribe", "export"].includes(failed.kind)) {
      const bar = { transcribe: $("#asr-progress"), export: $("#export-progress") }[failed.kind] || $("#sep-progress");
      let label = bar.parentElement.querySelector(".job-label");
      if (!label) {
        label = document.createElement("span");
        label.className = "meta job-label";
        bar.after(label);
      }
      label.textContent = `failed: ${failed.error || "unknown"}`;
      label.classList.add("job-err");
    }
  } catch {}
}

$("#sep-btn").addEventListener("click", async () => {
  try {
    const { job_id } = await api.post(`/projects/${id}/separate`, { quality: $("#quality").value });
    watchJob(job_id, $("#sep-progress"), () => load());
  } catch (e) { toast(e.message, true); }
});

$("#asr-btn").addEventListener("click", async () => {
  const body = {
    model: $("#asr-model").value,
    device: $("#asr-device").value,
    diarize: $("#asr-diarize").checked,
  };
  try {
    const { job_id } = await api.post(`/projects/${id}/transcribe`, body);
    watchJob(job_id, $("#asr-progress"), async () => { await load(); });
  } catch (e) { toast(e.message, true); }
});

// ---- subtitles ----

async function renderSubs() {
  const info = $("#subs-info");
  const exports = $("#subs-exports");
  if (!project.subtitles_file) { info.textContent = ""; exports.hidden = true; return; }
  try {
    const data = await api.get(`/projects/${id}/files/subtitles.json`);
    const segs = data.segments || [];
    const spk = data.speakers?.length ? `, ${data.speakers.length} speakers` : "";
    info.textContent = `${segs.length} segments${spk} (model: ${data.model || "?"})`;
    exports.hidden = false;
    exports.querySelectorAll("a.badge").forEach((a) => { a.href = `/api/projects/${id}/subtitles?format=${a.dataset.fmt}`; });
  } catch { info.textContent = "subtitles file missing"; }
}
$("#subs-as-lyrics").addEventListener("click", async () => {
  try {
    const r = await api.post(`/projects/${id}/subtitles/as-lyrics`);
    toast(`ASR lyrics saved (${r.words} words)`);
    load();
  } catch (e) { toast(e.message, true); }
});

// ---- lyrics ----

let lyricWords = null, lyricLines = null, lyricSpeakers = [];

function buildLines(words) {
  const lines = [];
  let cur = null, lastEnd = -1, len = 0;
  const flush = () => { if (cur) { lines.push(cur); cur = null; len = 0; } };
  for (const w of words) {
    // Line-timed sources (LRC) already carry real line boundaries — keep them atomic.
    if (w.line_timed) {
      flush();
      lines.push({ start: w.start, words: [w] });
      lastEnd = w.end;
      continue;
    }
    // Real line boundaries come from the source (line_start flag / line_timed
    // words). The length cap is only a safety net — font size auto-fits anyway.
    const needBreak = w.line_start || w.start - lastEnd > 0.8 || (cur && len + w.text.length + 1 > 110);
    if (cur && needBreak) flush();
    if (!cur) cur = { start: w.start, words: [] };
    cur.words.push(w);
    len += w.text.length + 1;
    lastEnd = w.end;
  }
  flush();
  return lines;
}

async function loadLyrics() {
  lyricWords = null; lyricLines = null; lyricSpeakers = [];
  $("#lyr-clear").hidden = true;
  $("#lyr-status").textContent = "";
  renderSpeakerColors();
  // Read-only shared project: a locally picked lyrics set wins over the
  // bundled one — it lives in localStorage, never on the server.
  const localLyric = themeRO() ? userPrefs().lyrics : null;
  if (localLyric?.words?.length) {
    lyricWords = localLyric.words;
    lyricLines = buildLines(lyricWords);
    lyricSpeakers = [...new Set(lyricWords.map((w) => w.speaker).filter(Boolean))].sort();
    $("#lyr-clear").hidden = false;
    $("#lyr-status").textContent = `Lyrics: ${localLyric.provider || "local"} · ${lyricWords.length} words · saved locally${lyricSpeakers.length ? ` · ${lyricSpeakers.length} speakers` : ""}`;
    renderSpeakerColors();
    return;
  }
  if (!project.lyrics_file) {
    $("#lyr-status").textContent = "No lyrics — find some above.";
    return;
  }
  try {
    const data = await api.get(`/projects/${id}/files/lyrics.json`);
    lyricWords = data.words || [];
    lyricLines = buildLines(lyricWords);
    lyricSpeakers = [...new Set(lyricWords.map((w) => w.speaker).filter(Boolean))].sort();
    $("#lyr-clear").hidden = false;
    $("#lyr-status").textContent = `Lyrics: ${data.provider || "?"} · ${lyricWords.length} words${lyricSpeakers.length ? ` · ${lyricSpeakers.length} speakers` : ""}`;
    renderSpeakerColors();
  } catch {
    $("#lyr-status").textContent = "Lyrics file missing.";
  }
}

const SPEAKER_PALETTE = ["#ff2b2b", "#2f7bff", "#22c55e", "#ff9f1c", "#a855f7", "#00c2ff", "#ff5cb1", "#8aff0a"];

function speakerColorMap() {
  const kt = effKt();
  const saved = kt.speakers || {};
  const accent = kt.accent || "#ff2b2b";
  const map = {};
  lyricSpeakers.forEach((sp, i) => {
    map[sp] = saved[sp] || SPEAKER_PALETTE[i % SPEAKER_PALETTE.length] || accent;
  });
  return map;
}

function renderSpeakerColors() {
  const box = $("#speaker-colors");
  box.innerHTML = "";
  box.hidden = lyricSpeakers.length === 0;
  const colors = speakerColorMap();
  for (const sp of lyricSpeakers) {
    const wrap = document.createElement("label");
    wrap.className = "chk";
    wrap.innerHTML = `<span class="meta">${esc(sp)}</span><input type="color" value="${colors[sp]}" data-spk="${esc(sp)}">`;
    wrap.querySelector("input").addEventListener("input", (e) => {
      colors[sp] = e.target.value;
      saveKaraokeTheme({ speakers: colors });
    });
    box.appendChild(wrap);
  }
}

let lyrResults = [], lyrSel = -1;

function timingInfo(r) {
  const ws = r.words || [];
  const voices = new Set(ws.map((w) => w.speaker).filter(Boolean)).size;
  if (!ws.length) return { label: "no timing", rank: 0, words: 0, voices };
  if (ws.every((w) => w.line_timed)) return { label: "line timing", rank: 1, words: ws.length, voices };
  const avgDur = ws.reduce((a, w) => a + (w.end - w.start), 0) / ws.length;
  const avgLen = ws.reduce((a, w) => a + w.text.length, 0) / ws.length;
  const parts = [avgDur < 0.3 || avgLen <= 3 ? "syllable timing" : "word timing"];
  return { label: parts.join(" · "), rank: 2, words: ws.length, dur: ws[ws.length - 1].end - ws[0].start, voices };
}

function renderLyrResults() {
  const ul = $("#lyr-results");
  ul.innerHTML = "";
  lyrResults.forEach(({ r, info }, i) => {
    const li = document.createElement("li");
    li.className = "lyr-item" + (i === lyrSel ? " sel" : "");
    const stats = [`${info.words} words`];
    if (info.dur) stats.push(fmt(info.dur * 1000));
    li.innerHTML = `
      <div class="li-main">
        <div class="li-badges">
          <span class="badge on">${esc(r.provider)}</span>
          <span class="badge ${info.rank === 2 ? "on" : ""}">${esc(info.label)}</span>
          ${info.voices > 1 ? `<span class="badge on">${info.voices} voices</span>` : ""}
        </div>
        <div class="li-prev">${r.preview.slice(0, 2).map(esc).join("<br>") || "(no preview)"}</div>
        <div class="meta">${stats.join(" · ")}</div>
      </div>`;
    li.addEventListener("click", () => {
      lyrSel = i;
      renderLyrResults();
      $("#lyr-use").disabled = false;
    });
    ul.appendChild(li);
  });
}

$("#lyr-search").addEventListener("click", async () => {
  const artist = $("#lyr-artist").value.trim();
  const title = $("#lyr-title").value.trim();
  if (!title) { toast("Title required", true); return; }
  $("#lyr-status").textContent = "Searching…";
  $("#lyr-results").innerHTML = "";
  $("#lyr-use").disabled = true;
  lyrResults = []; lyrSel = -1;
  try {
    const { results } = await api.post("/lyrics/lookup", { artist, title });
    if (!results.length) { $("#lyr-status").textContent = "No timed lyrics found."; return; }
    // Best timings first: word/syllable-level > line-level; provider priority breaks ties.
    lyrResults = results
      .map((r) => ({ r, info: timingInfo(r) }))
      .sort((a, b) => b.info.rank - a.info.rank);
    $("#lyr-status").textContent = `${results.length} result(s) — click one, then Use selected`;
    renderLyrResults();
  } catch (e) { $("#lyr-status").textContent = ""; toast(e.message, true); }
});

$("#lyr-use").addEventListener("click", async () => {
  if (lyrSel < 0 || !lyrResults[lyrSel]) return;
  const { r } = lyrResults[lyrSel];
  if (themeRO()) {
    saveUserPrefs({ lyrics: { provider: r.provider, words: r.words } });
    toast("Lyrics saved locally");
    loadLyrics();
    return;
  }
  try {
    await api.post(`/projects/${id}/lyrics`, { provider: r.provider, words: r.words });
    toast("Lyrics saved"); load();
  } catch (e) { toast(e.message, true); }
});
$("#lyr-clear").addEventListener("click", async () => {
  if (themeRO()) {
    // Clear only the local pick — the bundled lyrics (if any) come back.
    saveUserPrefs({ lyrics: null });
    loadLyrics();
    return;
  }
  await api.del(`/projects/${id}/lyrics`); load();
});

// ---- performance settings ----

let lyricAnim = localStorage.getItem("ak-lyrics-anim") || "apple";

function renderPerfSetup() {
  const kt = effKt();
  $("#perf-accent").value = kt.accent || "#ff2b2b";
  $("#record-on-start").checked = wantRecOnStart();
  document.querySelectorAll("#perf-setup [data-acc]").forEach((s) => {
    s.classList.toggle("active", s.dataset.acc === $("#perf-accent").value);
  });
  document.querySelectorAll(".anim-btn").forEach((b) => {
    b.classList.toggle("sel", b.dataset.anim === lyricAnim);
  });
}

document.querySelectorAll(".anim-btn").forEach((b) => {
  b.addEventListener("click", () => {
    lyricAnim = b.dataset.anim;
    localStorage.setItem("ak-lyrics-anim", lyricAnim);
    perfView.dataset.anim = lyricAnim;
    document.querySelectorAll(".anim-btn").forEach((x) => x.classList.toggle("sel", x === b));
    b.classList.remove("play");
    void b.offsetWidth;
    b.classList.add("play");
    setTimeout(() => b.classList.remove("play"), 2000);
  });
});

async function saveKaraokeTheme(patchObj) {
  if (themeRO()) {
    // Read-only shared project — keep the theme per-user, don't touch meta.
    const p = userPrefs();
    if (patchObj.accent !== undefined) p.accent = patchObj.accent;
    if (patchObj.speakers !== undefined) p.speakers = patchObj.speakers;
    saveUserPrefs(p);
    renderPerfSetup();
    renderSpeakerColors();
    applyPerfAccent();
    return;
  }
  const kt = { ...(project.karaoke_theme || {}), ...patchObj };
  try {
    await api.patch(`/projects/${id}`, { karaoke_theme: kt });
    project.karaoke_theme = kt;
  } catch (e) { toast(e.message, true); }
}

$("#perf-accent").addEventListener("input", (e) => {
  const v = e.target.value;
  saveKaraokeTheme({ accent: v });
  applyPerfAccent();
});
document.querySelectorAll("#perf-setup [data-acc]").forEach((s) => {
  s.addEventListener("click", () => {
    $("#perf-accent").value = s.dataset.acc;
    saveKaraokeTheme({ accent: s.dataset.acc });
    applyPerfAccent();
  });
});
$("#record-on-start").addEventListener("change", async (e) => {
  if (themeRO()) {
    saveUserPrefs({ recStart: e.target.checked });
    return;
  }
  try { await api.patch(`/projects/${id}`, { record_on_start: e.target.checked }); project.record_on_start = e.target.checked; }
  catch (err) { toast(err.message, true); }
});

function applyPerfAccent() {
  const accent = effKt().accent || "#ff2b2b";
  // Apply globally so the whole UI (setup + perf) follows the song color.
  const root = document.documentElement;
  root.style.setProperty("--accent", accent);
  root.style.setProperty("--accent-soft", `color-mix(in srgb, ${accent} 14%, transparent)`);
  root.style.setProperty("--glow", `color-mix(in srgb, ${accent} 45%, transparent)`);
  document.querySelectorAll("#perf-setup [data-acc]").forEach((s) => s.classList.toggle("active", s.dataset.acc === accent));
}

// ---- local takes (IndexedDB) ----

const IDB_NAME = "ak-local", IDB_STORE = "takes";
function idb() {
  return new Promise((res, rej) => {
    const r = indexedDB.open(IDB_NAME, 1);
    r.onupgradeneeded = () => r.result.createObjectStore(IDB_STORE, { keyPath: "key" });
    r.onsuccess = () => res(r.result);
    r.onerror = () => rej(r.error);
  });
}
async function idbAll() {
  const db = await idb();
  return new Promise((res, rej) => {
    const r = db.transaction(IDB_STORE).objectStore(IDB_STORE).getAll();
    r.onsuccess = () => res(r.result || []);
    r.onerror = () => rej(r.error);
  });
}
async function idbPut(rec) {
  const db = await idb();
  return new Promise((res, rej) => {
    const r = db.transaction(IDB_STORE, "readwrite").objectStore(IDB_STORE).put(rec);
    r.onsuccess = () => res();
    r.onerror = () => rej(r.error);
  });
}
async function idbDel(key) {
  const db = await idb();
  return new Promise((res, rej) => {
    const r = db.transaction(IDB_STORE, "readwrite").objectStore(IDB_STORE).delete(key);
    r.onsuccess = () => res();
    r.onerror = () => rej(r.error);
  });
}
const takeKey = (takeId) => `${id}:${takeId}`;

async function renderLocalTakes() {
  const ul = $("#local-takes");
  ul.innerHTML = "";
  let takes = [];
  try { takes = (await idbAll()).filter((t) => t.key.startsWith(`${id}:`)); } catch {}
  takes.sort((a, b) => b.createdAt - a.createdAt);
  $("#local-takes-count").textContent = takes.length ? `(${takes.length})` : "";
  $("#local-takes-empty").style.display = takes.length ? "none" : "";
  for (const t of takes) {
    const li = document.createElement("li");
    const url = URL.createObjectURL(t.blob);
    const canUpload = !FEATURES || FEATURES.allow_uploads || IS_ADMIN;
    li.innerHTML = `
      <span class="title">take ${t.id.slice(0, 8)} <span class="meta">${fmt(t.durationMs)}</span></span>
      <audio controls preload="none" src="${url}" style="height:30px;width:220px"></audio>
      ${canUpload ? `<button class="primary" data-up>Upload</button>` : ""}
      <button data-dl title="download">${ICONS.dl}</button>
      <button data-del title="delete">${ICONS.x}</button>`;
    const upBtn = li.querySelector("[data-up]");
    if (upBtn) upBtn.onclick = async (e) => {
      e.target.disabled = true; e.target.textContent = "…";
      try {
        const fd = new FormData();
        fd.append("file", t.blob, "take.webm");
        await api.req("POST", `/projects/${id}/takes`, fd, true);
        toast("Uploaded — mix it below");
        renderLocalTakes(); renderTakes();
      } catch (err) { toast(err.message, true); e.target.disabled = false; e.target.textContent = "Upload"; }
    };
    li.querySelector("[data-dl]").onclick = () => {
      const a = document.createElement("a");
      a.href = url; a.download = `take-${t.id.slice(0, 8)}.webm`; a.click();
    };
    li.querySelector("[data-del]").onclick = async () => { await idbDel(t.key); renderLocalTakes(); };
    ul.appendChild(li);
  }
}

// ---- server takes & mixes ----

function renderTakes() {
  const ul = $("#takes");
  ul.innerHTML = "";
  $("#takes-empty").style.display = project.takes?.length ? "none" : "";
  (project.takes || []).forEach((t) => {
    const li = document.createElement("li");
    const canUpload = !FEATURES || FEATURES.allow_uploads || IS_ADMIN;
    li.innerHTML = `
      <span class="title">take ${t.id.slice(0, 8)} <span class="meta">${fmt(t.duration_ms)}</span></span>
      <button data-play title="play">${ICONS.play}</button>
      ${canUpload ? `<button class="primary" data-mix ${project.instrumental ? "" : "disabled"}>Mix</button>` : ""}
      <button data-del title="delete">${ICONS.x}</button>`;
    li.querySelector("[data-play]").onclick = () => { player.src = fileUrl(t.file); player.play(); };
    const mixBtn = li.querySelector("[data-mix]");
    if (mixBtn) mixBtn.onclick = async (e) => {
      const btn = e.target; btn.disabled = true;
      try { await api.post(`/projects/${id}/mix`, { take_id: t.id }); toast("Mixed"); load(); }
      catch (err) { toast(err.message, true); btn.disabled = false; }
    };
    li.querySelector("[data-del]").onclick = async () => { await api.del(`/projects/${id}/takes/${t.id}`); load(); };
    ul.appendChild(li);
  });
}

function renderMixes() {
  const panel = $("#mixes-panel");
  const ul = $("#mixes");
  ul.innerHTML = "";
  const mixes = project.mixes || [];
  panel.hidden = !mixes.length;
  mixes.forEach((m, idx) => {
    const li = document.createElement("li");
    li.innerHTML = `<span class="title">mix ${m.id.slice(0, 8)}</span><button data-play title="play">${ICONS.play}</button>`;
    li.querySelector("[data-play]").onclick = () => { player.src = fileUrl(m.file); player.play(); };
    ul.appendChild(li);
  });
}

// ================= audio fx =================

let actx = null, stream = null, dest = null, recorder = null, chunks = [];
let nodes = {};
let recOffsetSec = 0;   // player position when recording started (mix alignment)
let lastTake = null;    // {id, blob, offsetSec} of the most recent take this session

function makeIR(ctx, seconds = 1.8, decay = 3.5) {
  const rate = ctx.sampleRate, len = rate * seconds;
  const buf = ctx.createBuffer(2, len, rate);
  for (let c = 0; c < 2; c++) {
    const d = buf.getChannelData(c);
    for (let i = 0; i < len; i++) d[i] = (Math.random() * 2 - 1) * Math.pow(1 - i / len, decay);
  }
  return buf;
}

async function initAudio() {
  if (actx) return;
  actx = new (window.AudioContext || window.webkitAudioContext)();
  stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false } });
  const src = actx.createMediaStreamSource(stream);
  nodes.gain = actx.createGain();
  const mk = (type, freq, q = 1) => { const f = actx.createBiquadFilter(); f.type = type; f.frequency.value = freq; f.Q.value = q; return f; };
  nodes.low = mk("lowshelf", 250);
  nodes.mid = mk("peaking", 1000, 0.8);
  nodes.high = mk("highshelf", 6000);
  const conv = actx.createConvolver();
  conv.buffer = makeIR(actx);
  nodes.reverb = actx.createGain(); nodes.reverb.gain.value = 0.15;
  const wet = actx.createGain(); wet.gain.value = 0.3;
  const analyser = actx.createAnalyser(); analyser.fftSize = 256;
  nodes.analyser = analyser;
  dest = actx.createMediaStreamDestination();
  src.connect(nodes.gain);
  nodes.gain.connect(nodes.low); nodes.low.connect(nodes.mid); nodes.mid.connect(nodes.high);
  nodes.high.connect(analyser);
  analyser.connect(dest);
  nodes.high.connect(conv); conv.connect(nodes.reverb); nodes.reverb.connect(wet); wet.connect(dest);
  const mon = actx.createGain(); mon.gain.value = 0;
  analyser.connect(mon); mon.connect(actx.destination);
  nodes.monitor = mon;
  bindFx();
}

function setFx(key, val) {
  if (!nodes.gain) return;
  if (key === "gain") nodes.gain.gain.value = val;
  else if (key === "low") nodes.low.gain.value = val;
  else if (key === "mid") nodes.mid.gain.value = val;
  else if (key === "high") nodes.high.gain.value = val;
  else if (key === "reverb") nodes.reverb.gain.value = val * 0.6;
}
function bindFx() {
  document.querySelectorAll("[data-fx]").forEach((el) => {
    el.addEventListener("input", () => setFx(el.dataset.fx, +el.value));
  });
  document.querySelectorAll(".monitor-chk").forEach((el) => {
    el.addEventListener("change", () => { if (nodes.monitor) nodes.monitor.gain.value = el.checked ? 0.8 : 0; });
  });
}

function setRecUI(on) {
  $("#pf-rec").classList.toggle("rec-on", on);
  $("#pf-state").textContent = on ? "REC" : "";
  $("#pf-state").classList.toggle("rec", on);
}

async function startRec() {
  try {
    await initAudio();
    await actx.resume();
    recOffsetSec = player.currentTime || 0;
    chunks = [];
    const mime = MediaRecorder.isTypeSupported("audio/webm;codecs=opus") ? "audio/webm;codecs=opus" : "audio/webm";
    recorder = new MediaRecorder(dest.stream, { mimeType: mime, audioBitsPerSecond: 192000 });
    recorder.ondataavailable = (e) => e.data.size && chunks.push(e.data);
    recorder.onstop = async () => {
      const blob = new Blob(chunks, { type: mime });
      const takeId = crypto.randomUUID();
      const dur = player.duration ? player.currentTime : 0;
      lastTake = { id: takeId, blob, offsetSec: recOffsetSec };
      try {
        await idbPut({ key: takeKey(takeId), id: takeId, blob, createdAt: Date.now(), durationMs: Math.round(dur * 1000), offsetSec: recOffsetSec });
      } catch (e) { toast(`Local save failed: ${e.message}`, true); }
      // Takes belong to the project — upload right away when the server
      // allows it; otherwise the local copy stays for manual upload.
      const canUpload = !FEATURES || FEATURES.allow_uploads || IS_ADMIN;
      if (canUpload) {
        try {
          const fd = new FormData();
          fd.append("file", blob, "take.webm");
          await api.req("POST", `/projects/${id}/takes`, fd, true);
          await idbDel(takeKey(takeId));
          toast("Take saved to project");
          load();
        } catch { /* stays local — upload later from Local takes */ }
      }
      renderLocalTakes();
      setRecUI(false);
    };
    recorder.start(250);
    setRecUI(true);
  } catch (e) { toast(`Mic error: ${e.message}`, true); }
}
function stopRec() {
  if (recorder && recorder.state !== "inactive") recorder.stop();
}

// ================= performance view =================

const perfView = $("#perf-view");

function openPerf() {
  if (!project.working_audio) return;
  perfView.hidden = false;
  pfFinal.hidden = true;
  finalPending = false;
  $("#view-setup").style.display = "none";
  document.querySelector("header").style.display = "none";
  $("#pf-title").textContent = project.title || project.id.slice(0, 8);
  $("#pf-artist").textContent = project.artist || "";
  loadCover();
  const want = $("#karaoke-version").value === "instrumental" && project.instrumental ? "instrumental" : "working";
  $("#source-select").value = want;
  setPlayerSource(want);
  $("#source-select")._ddSync?.();
  localStorage.setItem("ak-karaoke-version", want);
  applyPerfAccent();
  buildPfStrip();
  perfView.dataset.anim = lyricAnim;
  player.play().catch(() => {});
  updatePfTime();
  if (wantRecOnStart()) startRec();
}
function closePerf() {
  perfView.hidden = true;
  pfFinal.hidden = true;
  clearPfStrip();
  $("#view-setup").style.display = "";
  document.querySelector("header").style.display = "";
  player.pause();
  if (recorder && recorder.state === "recording") stopRec();
}

$("#start-karaoke").addEventListener("click", openPerf);
$("#pf-exit").addEventListener("click", closePerf);
$("#pf-play").addEventListener("click", () => (player.paused ? player.play() : player.pause()));
$("#pf-back").addEventListener("click", () => { player.currentTime = Math.max(0, player.currentTime - 5); });
$("#pf-fwd").addEventListener("click", () => { player.currentTime = Math.min(player.duration || 0, player.currentTime + 5); });
$("#pf-rec").addEventListener("click", () => (recorder && recorder.state === "recording") ? stopRec() : startRec());

function loadCover() {
  const img = $("#pf-cover");
  img.hidden = true;
  const show = (src) => {
    img.onload = () => { img.hidden = false; };
    img.onerror = () => { img.hidden = true; };
    img.src = src;
  };
  // Bundled cover (cover.png/jpg/...) wins over iTunes lookup.
  if (project.cover_url) { show(withToken(project.cover_url)); return; }
  const q = [project.artist, project.title].filter(Boolean).join(" ");
  if (!q) return;
  fetch(`https://itunes.apple.com/search?term=${encodeURIComponent(q)}&entity=song&limit=1`)
    .then((r) => r.json())
    .then((d) => {
      const url = d.results?.[0]?.artworkUrl100;
      if (url) show(url.replace("100x100bb", "600x600bb"));
    })
    .catch(() => {});
}

function updatePfTime() {
  $("#pf-cur").textContent = fmtT(player.currentTime);
  $("#pf-dur").textContent = fmtT(player.duration);
  $("#pf-seek-fill").style.width = player.duration ? `${(player.currentTime / player.duration) * 100}%` : "0%";
  const ip = document.querySelector("#pf-play .ic-play"), pp = document.querySelector("#pf-play .ic-pause");
  if (ip && pp) { ip.hidden = !player.paused; pp.hidden = player.paused; }
}
player.addEventListener("timeupdate", updatePfTime);
player.addEventListener("play", updatePfTime);
player.addEventListener("pause", updatePfTime);
player.addEventListener("loadedmetadata", updatePfTime);
$("#pf-seek").addEventListener("click", (e) => {
  const r = e.currentTarget.getBoundingClientRect();
  const f = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
  if (player.duration) player.currentTime = f * player.duration;
});

document.addEventListener("keydown", (e) => {
  if (perfView.hidden) return;
  if (e.code === "Escape") { if (!$("#pf-final").hidden) { $("#pf-final").hidden = true; } else closePerf(); }
  else if (e.code === "Space") { e.preventDefault(); player.paused ? player.play() : player.pause(); }
  else if (e.code === "KeyR") { (recorder && recorder.state === "recording") ? stopRec() : startRec(); }
});

// ---- post-performance final panel ----

const pfFinal = $("#pf-final");

function showFinal() {
  $("#pf-final-title").textContent = project.title || project.id.slice(0, 8);
  $("#pf-final-artist").textContent = project.artist || "";
  const img = $("#pf-final-cover");
  img.hidden = true;
  const src = $("#pf-cover").getAttribute("src");
  if (src) { img.src = src; img.hidden = false; }
  const hasInst = !!project.instrumental;
  $("#pf-final-render").hidden = !(lastTake && hasInst);
  $("#pf-final-dl").hidden = true;
  $("#pf-final-audio").hidden = true;
  $("#pf-final-prog").hidden = true;
  $("#pf-final-prog-label").textContent = "";
  $("#pf-final-note").textContent = !lastTake
    ? "No take recorded this run."
    : hasInst
      ? "Take recorded — render it over the instrumental below."
      : "Take recorded — needs an instrumental stem (run separation) to render.";
  pfFinal.hidden = false;
}

let finalPending = false;
function queueFinal() {
  if (finalPending || perfView.hidden) return;
  finalPending = true;
  // Give recorder.onstop a moment to stash lastTake before showing the panel.
  setTimeout(() => {
    finalPending = false;
    if (!perfView.hidden) showFinal();
  }, 600);
}
player.addEventListener("ended", () => {
  if (perfView.hidden) return;
  if (recorder && recorder.state === "recording") stopRec();
  queueFinal();
});
player.addEventListener("pause", () => {
  // Seeking to the very end and pausing (or a browser that skips 'ended')
  // still counts as a finished performance.
  if (player.duration && player.currentTime >= player.duration - 0.75) queueFinal();
});
$("#pf-final-back").addEventListener("click", () => { pfFinal.hidden = true; closePerf(); });

// ---- client-side mix render: instrumental + recorded vocal, all in-browser ----

async function fetchBuf(url, onFrac) {
  const r = await fetch(url);
  if (!r.ok || !r.body) return r.arrayBuffer();
  const total = +r.headers.get("content-length") || 0;
  const reader = r.body.getReader();
  const parts = [];
  let got = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    parts.push(value);
    got += value.length;
    if (total) onFrac?.(got / total);
  }
  const ab = new ArrayBuffer(got);
  const u8 = new Uint8Array(ab);
  let o = 0;
  for (const p of parts) { u8.set(p, o); o += p.length; }
  return ab;
}

// PCM16 stereo WAV, encoded in chunks so progress is real.
function encodeWav(buf, onFrac) {
  return new Promise((resolve) => {
    const sr = buf.sampleRate, len = buf.length;
    const ch0 = buf.getChannelData(0);
    const ch1 = buf.numberOfChannels > 1 ? buf.getChannelData(1) : ch0;
    const dataSize = len * 4;
    const ab = new ArrayBuffer(44 + dataSize);
    const v = new DataView(ab);
    const wstr = (o, s) => { for (let i = 0; i < s.length; i++) v.setUint8(o + i, s.charCodeAt(i)); };
    wstr(0, "RIFF"); v.setUint32(4, 36 + dataSize, true); wstr(8, "WAVE");
    wstr(12, "fmt "); v.setUint32(16, 16, true); v.setUint16(20, 1, true);
    v.setUint16(22, 2, true); v.setUint32(24, sr, true);
    v.setUint32(28, sr * 4, true); v.setUint16(32, 4, true); v.setUint16(34, 16, true);
    wstr(36, "data"); v.setUint32(40, dataSize, true);
    let off = 44;
    const BLOCK = 1 << 21;
    const step = (start) => {
      const end = Math.min(len, start + BLOCK);
      for (let i = start; i < end; i++) {
        let l = ch0[i], r = ch1[i];
        if (l > 1) l = 1; else if (l < -1) l = -1;
        if (r > 1) r = 1; else if (r < -1) r = -1;
        v.setInt16(off, l < 0 ? l * 0x8000 : l * 0x7fff, true); off += 2;
        v.setInt16(off, r < 0 ? r * 0x8000 : r * 0x7fff, true); off += 2;
      }
      onFrac?.(end / len);
      if (end < len) setTimeout(() => step(end), 0);
      else resolve(new Blob([ab], { type: "audio/wav" }));
    };
    step(0);
  });
}

function uploadMix(blob, takeId, onFrac) {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("POST", `/api/projects/${id}/mixes`);
    for (const [k, val] of Object.entries(authHeaders())) xhr.setRequestHeader(k, val);
    xhr.upload.onprogress = (e) => { if (e.lengthComputable && e.total) onFrac?.(e.loaded / e.total); };
    xhr.onload = () => {
      try {
        const d = JSON.parse(xhr.responseText);
        if (xhr.status >= 200 && xhr.status < 300) resolve(d);
        else reject(new Error(d.error || xhr.statusText));
      } catch { reject(new Error(xhr.statusText)); }
    };
    xhr.onerror = () => reject(new Error("network error"));
    const fd = new FormData();
    fd.append("take_id", takeId);
    fd.append("file", blob, "mix.wav");
    xhr.send(fd);
  });
}

$("#pf-final-render").addEventListener("click", async () => {
  if (!lastTake || !project.instrumental) return;
  const btn = $("#pf-final-render");
  const bar = $("#pf-final-prog"), lbl = $("#pf-final-prog-label");
  btn.disabled = true;
  const prog = (f, s) => {
    bar.hidden = false;
    bar.querySelector("div").style.width = `${Math.round(Math.min(1, Math.max(0, f)) * 100)}%`;
    lbl.textContent = s || "";
  };
  try {
    prog(0.02, "loading instrumental…");
    const instBytes = await fetchBuf(fileUrl(project.instrumental), (f) => prog(0.02 + f * 0.13, `loading instrumental — ${Math.round(f * 100)}%`));
    const dec = new OfflineAudioContext(2, 1, 48000);
    prog(0.18, "decoding instrumental…");
    const inst = await dec.decodeAudioData(instBytes);
    prog(0.3, "loading vocal take…");
    const vocBytes = await lastTake.blob.arrayBuffer();
    prog(0.38, "decoding vocal…");
    const voc = await dec.decodeAudioData(vocBytes);
    prog(0.5, "mixing…");
    const sr = inst.sampleRate;
    const mctx = new OfflineAudioContext(2, Math.max(1, Math.ceil(inst.duration * sr)), sr);
    const ig = mctx.createGain(); ig.gain.value = 0.9;
    const isrc = mctx.createBufferSource(); isrc.buffer = inst;
    const hp = mctx.createBiquadFilter(); hp.type = "highpass"; hp.frequency.value = 80;
    const vg = mctx.createGain(); vg.gain.value = 1.0;
    const vsrc = mctx.createBufferSource(); vsrc.buffer = voc;
    const comp = mctx.createDynamicsCompressor();
    comp.threshold.value = -12; comp.knee.value = 20; comp.ratio.value = 8;
    comp.attack.value = 0.003; comp.release.value = 0.25;
    isrc.connect(ig); ig.connect(comp);
    vsrc.connect(hp); hp.connect(vg); vg.connect(comp);
    comp.connect(mctx.destination);
    isrc.start(0);
    vsrc.start(Math.max(0, lastTake.offsetSec || 0));
    prog(0.55, "rendering…");
    const mixed = await mctx.startRendering();
    prog(0.6, "encoding wav…");
    const wavBlob = await encodeWav(mixed, (f) => prog(0.6 + f * 0.3, `encoding — ${Math.round(f * 100)}%`));
    let saved = false;
    try {
      prog(0.92, "uploading mix…");
      await uploadMix(wavBlob, lastTake.id, (f) => prog(0.92 + f * 0.07, `uploading — ${Math.round(f * 100)}%`));
      saved = true;
    } catch (e) {
      lbl.textContent = `upload failed (${e.message}) — mix kept locally`;
    }
    prog(1, saved ? "saved to project" : "rendered");
    const url = URL.createObjectURL(wavBlob);
    const au = $("#pf-final-audio");
    au.hidden = false; au.src = url;
    const dl = $("#pf-final-dl");
    dl.hidden = false;
    dl.href = url;
    dl.download = `${(project.title || "mix").replace(/[^\w\- ]+/g, "_")}.wav`;
    toast(saved ? "Mix saved to project" : "Mix rendered — download below");
    if (saved) load();
  } catch (e) {
    bar.hidden = true;
    lbl.textContent = "";
    toast(`Render failed: ${e.message}`, true);
  }
  btn.disabled = false;
});

// ---- karaoke lyric sync: continuous scrolling strip ----

let pfRows = [];      // [{el, spans[]}]
let pfCurIdx = -2;    // line index currently centered
let pfStripBuilt = false;
let pfInstantScroll = false;
let pfIntroEnd = 0;   // first lyric start — end of the instrumental intro

const pfMeasure = document.createElement("canvas").getContext("2d");
// Fit each line's font size so it fills the available width (short lines → bigger).
function pfFitSize(text) {
  const fam = getComputedStyle(document.body).fontFamily || "sans-serif";
  pfMeasure.font = `800 40px ${fam}`;
  const w40 = Math.max(1, pfMeasure.measureText(text).width);
  const maxW = Math.min(1050, window.innerWidth * 0.84);
  return Math.max(17, Math.min(46, Math.floor((40 * maxW) / w40)));
}

function buildPfStrip() {
  const strip = $("#pf-strip");
  strip.innerHTML = "";
  strip.style.transition = "none";
  strip.style.transform = "";
  void strip.offsetWidth;
  strip.style.transition = "";
  pfInstantScroll = true;
  const colors = speakerColorMap();
  // Instrumental intro = 0 → first lyric line; shown as a segment on the
  // seek timeline (see updatePfIntro), not as a row in the lyric strip.
  pfIntroEnd = lyricLines?.[0]?.start ?? 0;
  updatePfIntro();
  pfRows = (lyricLines || []).map((line) => {
    const row = document.createElement("div");
    row.className = "pf-row";
    row.style.fontSize = `${pfFitSize(line.words.map((w) => w.text).join(" "))}px`;
    const spans = [];
    for (const w of line.words) {
      const s = document.createElement("span");
      s.className = "w";
      s.textContent = w.text;
      if (w.speaker && colors[w.speaker]) s.style.setProperty("--wc", colors[w.speaker]);
      row.appendChild(s);
      row.appendChild(document.createTextNode(" "));
      spans.push(s);
    }
    strip.appendChild(row);
    return { el: row, spans };
  });
  pfStripBuilt = pfRows.length > 0;
  pfCurIdx = -2;
  updatePfIntro();
}

// Size the intro segment on the seek bar: 0 → first lyric line.
function updatePfIntro() {
  const seg = $("#pf-intro-seg");
  const dur = player.duration;
  if (!pfStripBuilt || !(dur > 0) || pfIntroEnd <= 1.0) {
    seg.hidden = true;
    return;
  }
  seg.hidden = false;
  seg.style.width = `${Math.min(100, (pfIntroEnd / dur) * 100)}%`;
}
player.addEventListener("loadedmetadata", updatePfIntro);
player.addEventListener("durationchange", updatePfIntro);

function clearPfStrip() {
  $("#pf-strip").innerHTML = "";
  pfRows = [];
  pfStripBuilt = false;
  pfCurIdx = -2;
}

// Center `di` (or the first line as "next" when di = -1) in the viewport.
function pfScrollTo(di) {
  const strip = $("#pf-strip"), vp = $(".pf-viewport");
  if (!pfRows.length) return;
  const i = Math.min(Math.max(di, 0), pfRows.length - 1);
  const row = pfRows[i].el;
  const extra = di < 0 ? row.offsetHeight + 14 : 0;
  const target = vp.clientHeight / 2 - (row.offsetTop + row.offsetHeight / 2) + extra;
  if (pfInstantScroll) {
    strip.style.transition = "none";
    strip.style.transform = `translateY(${target}px)`;
    void strip.offsetWidth;
    strip.style.transition = "";
    pfInstantScroll = false;
  } else {
    strip.style.transform = `translateY(${target}px)`;
  }
}

// Static word states for rows next to the current one.
function pfRowState(ri, mode) {
  const r = pfRows[ri];
  if (!r) return;
  const wipe = lyricAnim === "karaoke" || lyricAnim === "braccato";
  for (let i = 0; i < r.spans.length; i++) {
    if (wipe) r.spans[i].style.setProperty("--p", mode === "sung" ? "100%" : "0%");
    const cls = mode === "sung" ? "w sung" : "w";
    if (r.spans[i].className !== cls) r.spans[i].className = cls;
  }
}

function pfStyleRows(di) {
  for (let i = 0; i < pfRows.length; i++) {
    const d = i - di;
    const ad = Math.abs(d);
    pfRows[i].el.className = ad === 0 ? "pf-row cur" : ad === 1 ? "pf-row side" : "pf-row";
    if (d === -1) pfRowState(i, "sung");
    else if (d === 1) pfRowState(i, "idle");
  }
}

// Per-frame word animation for the centered line only.
function updateCurWords(idx, t) {
  const r = pfRows[idx];
  if (!r) return;
  const line = lyricLines[idx];
  const wipe = lyricAnim === "karaoke" || lyricAnim === "braccato";
  for (let i = 0; i < line.words.length; i++) {
    const w = line.words[i];
    const p = Math.min(1, Math.max(0, (t - w.start) / Math.max(0.01, w.end - w.start)));
    const cls = p > 0 && p < 1 ? "w active" : p >= 1 ? "w sung" : "w";
    if (wipe) {
      const pc = `${Math.round(p * 100)}%`;
      if (r.spans[i].style.getPropertyValue("--p") !== pc) r.spans[i].style.setProperty("--p", pc);
    }
    if (r.spans[i].className !== cls) r.spans[i].className = cls;
  }
}

function pfFindLine(t) {
  let lo = 0, hi = lyricLines.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const nextStart = lyricLines[mid + 1]?.start ?? Infinity;
    if (t < lyricLines[mid].start) hi = mid - 1;
    else if (t >= nextStart) lo = mid + 1;
    else return mid;
  }
  return -1;
}

function syncPerf() {
  if (!lyricLines || !lyricLines.length || !pfStripBuilt) {
    perfView.style.opacity = 0.35;
    return;
  }
  const t = player.currentTime;
  const idx = pfFindLine(t);
  perfView.style.opacity = idx >= 0 ? 1 : 0.35;
  const di = idx >= 0 ? idx : -1; // -1 = before first line → it shows as "next"
  if (di !== pfCurIdx) {
    pfCurIdx = di;
    pfStyleRows(di);
    pfScrollTo(di);
  }
  if (idx >= 0) updateCurWords(idx, t);
}
player.addEventListener("timeupdate", syncPerf);
player.addEventListener("seeked", syncPerf);
(function perfLoop() {
  if (!player.paused && !perfView.hidden) syncPerf();
  requestAnimationFrame(perfLoop);
})();

// ---- custom persona-style selects ----

function enhanceSelect(sel) {
  const dd = document.createElement("div");
  dd.className = "ak-dd";
  sel.parentNode.insertBefore(dd, sel);
  dd.appendChild(sel);
  sel.classList.add("dd-native");
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "ak-dd-btn";
  btn.innerHTML = `<span class="dd-label"></span><svg class="dd-chev" width="9" height="6" viewBox="0 0 10 6" fill="none"><path d="M1 1l4 4 4-4" stroke="currentColor" stroke-width="1.6"/></svg>`;
  const list = document.createElement("div");
  list.className = "ak-dd-list";
  for (const o of sel.options) {
    const d = document.createElement("div");
    d.className = "ak-dd-opt";
    d.dataset.v = o.value;
    d.innerHTML = `<span class="dd-check"></span><span class="dd-text"></span>`;
    d.querySelector(".dd-text").textContent = o.textContent;
    d.addEventListener("click", () => {
      if (o.disabled) return;
      sel.value = o.value;
      sel.dispatchEvent(new Event("change", { bubbles: true }));
      sync();
      close();
    });
    list.appendChild(d);
  }
  dd.appendChild(btn);
  dd.appendChild(list);
  list._dd = dd;
  function sync() {
    const o = sel.options[sel.selectedIndex];
    btn.querySelector(".dd-label").textContent = o ? o.textContent : "";
    btn.disabled = sel.disabled;
    [...list.children].forEach((x, i) => {
      x.classList.toggle("sel", sel.options[i] === sel.selectedOptions[0]);
      x.classList.toggle("dis", !!sel.options[i].disabled);
    });
  }
  function open() {
    const r = btn.getBoundingClientRect();
    document.body.appendChild(list); // escape panel clip-path
    list.style.left = `${r.left}px`;
    list.style.top = `${r.bottom + 6}px`;
    list.style.minWidth = `${Math.max(r.width, 220)}px`;
    list.classList.add("open");
    dd.classList.add("open");
    requestAnimationFrame(() => {
      const lh = list.offsetHeight;
      if (r.bottom + 6 + lh > window.innerHeight - 8 && r.top - 6 - lh > 8) {
        list.style.top = "auto";
        list.style.bottom = `${window.innerHeight - r.top + 6}px`;
      }
    });
  }
  function close() {
    dd.classList.remove("open");
    list.classList.remove("open");
    list.style.cssText = "";
    if (list.parentNode === document.body) dd.appendChild(list);
  }
  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    document.querySelectorAll(".ak-dd.open").forEach((x) => { if (x !== dd) x.classList.remove("open"); });
    document.querySelectorAll(".ak-dd-list.open").forEach((x) => {
      if (x === list) return;
      x.classList.remove("open");
      x.style.cssText = "";
      if (x._dd) x._dd.appendChild(x);
    });
    if (dd.classList.contains("open")) close();
    else if (!sel.disabled) open();
  });
  document.addEventListener("click", (e) => { if (!dd.contains(e.target) && !list.contains(e.target)) close(); });
  document.addEventListener("keydown", (e) => { if (e.key === "Escape") close(); });
  window.addEventListener("scroll", (e) => { if (!list.contains(e.target)) close(); }, true);
  window.addEventListener("resize", close);
  sel.addEventListener("change", sync);
  sel._ddSync = sync;
  sync();
}

for (const s of ["#source-select", "#karaoke-version", "#quality", "#asr-model", "#asr-device"]) enhanceSelect($(s));

// ---- separation quality details ----

const QUALITY_INFO = {
  fast: "MDX23C_D1581.ckpt — lightest model. ≈2 GB VRAM on GPU; CPU works but is slow. Fine for karaoke.",
  balanced: "MDX23C-8KFFT-InstVoc_HQ.ckpt — sharper highs, cleaner vocals. ≈3 GB VRAM.",
  high: "BS-RoFormer ep317 — heavy transformer, best single-model separation. ≈6 GB VRAM.",
  maximum: "BS-RoFormer + MDX23C HQ averaged together — cleanest result, ≈10 GB VRAM, ~2× slower.",
};
function syncQualityInfo() {
  $("#quality-info").textContent = QUALITY_INFO[$("#quality").value] || "";
}
$("#quality").addEventListener("change", syncQualityInfo);
syncQualityInfo();

// ---- auto theme (matugen-style, from cover art) ----

function rgbToHsl(r, g, b) {
  const mx = Math.max(r, g, b), mn = Math.min(r, g, b);
  const l = (mx + mn) / 2;
  if (mx === mn) return { h: 0, s: 0, l };
  const d = mx - mn;
  const s = l > 0.5 ? d / (2 - mx - mn) : d / (mx + mn);
  let h;
  if (mx === r) h = (g - b) / d + (g < b ? 6 : 0);
  else if (mx === g) h = (b - r) / d + 2;
  else h = (r - g) / d + 4;
  return { h: h * 60, s, l };
}
function hslToHex(h, s, l) {
  h = (((h % 360) + 360) % 360) / 360;
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
  const p = 2 * l - q;
  const f = (t) => {
    t = (t + 1) % 1;
    if (t < 1 / 6) return p + (q - p) * 6 * t;
    if (t < 1 / 2) return q;
    if (t < 2 / 3) return p + (q - p) * (2 / 3 - t) * 6;
    return p;
  };
  const to = (x) => Math.round(x * 255).toString(16).padStart(2, "0");
  return `#${to(f(h + 1 / 3))}${to(f(h))}${to(f(h - 1 / 3))}`;
}
function hexToHsl(hex) {
  const n = parseInt(hex.slice(1), 16);
  return rgbToHsl(((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255);
}
function hashHue(str) {
  let h = 0;
  for (const c of String(str)) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return h % 360;
}

function loadImg(url, crossOrigin = false) {
  return new Promise((res, rej) => {
    const img = new Image();
    if (crossOrigin) img.crossOrigin = "anonymous";
    img.onload = () => res(img);
    img.onerror = rej;
    img.src = url;
  });
}

async function extractCoverColor() {
  // Candidate cover URLs: bundled cover first, then iTunes artwork.
  const urls = [];
  if (project.cover_url) urls.push(withToken(project.cover_url));
  const q = [project.artist, project.title].filter(Boolean).join(" ");
  if (q) {
    try {
      const d = await (await fetch(`https://itunes.apple.com/search?term=${encodeURIComponent(q)}&entity=song&limit=1`)).json();
      const url = d.results?.[0]?.artworkUrl100;
      if (url) urls.push(url.replace("100x100bb", "600x600bb"));
    } catch { /* ignore */ }
  }
  let img = null;
  for (let i = 0; i < urls.length && !img; i++) {
    try { img = await loadImg(urls[i], i > 0); } catch { /* try next */ }
  }
  if (!img) return null;
  try {
    const c = document.createElement("canvas");
    c.width = c.height = 64;
    const ctx = c.getContext("2d", { willReadFrequently: true });
    ctx.drawImage(img, 0, 0, 64, 64);
    const px = ctx.getImageData(0, 0, 64, 64).data;
    let r = 0, g = 0, b = 0, n = 0, vr = 0, vg = 0, vb = 0, vn = 0;
    for (let i = 0; i < px.length; i += 4) {
      const R = px[i] / 255, G = px[i + 1] / 255, B = px[i + 2] / 255;
      r += R; g += G; b += B; n++;
      const mx = Math.max(R, G, B), mn = Math.min(R, G, B);
      if (mx > 0.35 && (mx - mn) / mx > 0.35) { vr += R; vg += G; vb += B; vn++; }
    }
    const useV = vn > 80;
    const hsl = rgbToHsl(useV ? vr / vn : r / n, useV ? vg / vn : g / n, useV ? vb / vn : b / n);
    return hslToHex(hsl.h, Math.min(0.85, Math.max(0.6, hsl.s)), 0.55);
  } catch { return null; }
}

let autoThemed = false;
async function autoTheme() {
  const btn = $("#theme-auto");
  btn.disabled = true;
  const old = btn.textContent;
  btn.textContent = "…";
  try {
    let accent = await extractCoverColor();
    if (!accent) accent = hslToHex(hashHue(`${project.artist || ""} ${project.title || project.id}`), 0.72, 0.55);
    const patch = { accent };
    if (lyricSpeakers.length) {
      const speakers = {};
      const base = hexToHsl(accent).h;
      lyricSpeakers.forEach((sp, i) => { speakers[sp] = hslToHex(base + i * 137.5, 0.8, 0.58); });
      patch.speakers = speakers;
    }
    await saveKaraokeTheme(patch);
    renderPerfSetup();
    renderSpeakerColors();
    applyPerfAccent();
    autoThemed = true;
    toast("Theme generated");
  } catch (e) { toast(e.message, true); }
  btn.disabled = false;
  btn.textContent = old;
}
$("#theme-auto").addEventListener("click", autoTheme);
function maybeAutoTheme() {
  if (!autoThemed && !(effKt().accent)) autoTheme();
}

// Fill in missing per-speaker colors derived from the accent hue
// (golden-angle rotation). Manual colors are never overwritten.
async function ensureSpeakerTheme() {
  if (!lyricSpeakers.length) return;
  const kt = effKt();
  if (!kt.accent) return; // autoTheme covers this case
  const saved = kt.speakers || {};
  if (lyricSpeakers.every((sp) => saved[sp])) return;
  const speakers = { ...saved };
  const base = hexToHsl(kt.accent).h;
  lyricSpeakers.forEach((sp, i) => {
    if (!speakers[sp]) speakers[sp] = hslToHex(base + i * 137.5, 0.8, 0.58);
  });
  try {
    await saveKaraokeTheme({ speakers });
    renderSpeakerColors();
  } catch (e) { toast(e.message, true); }
}

load()
  .catch((e) => toast(e.message, true))
  .finally(() => window.__akHideSplash?.());
