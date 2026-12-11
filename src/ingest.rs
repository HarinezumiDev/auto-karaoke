use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{json, Value};

use crate::api::jobs;
use crate::audio;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::storage::{self, ProjectMeta};

/// Create an ingest job record and spawn the worker. Returns job id.
pub async fn enqueue_ingest(state: &AppState, project_id: &str, params: Value) -> String {
    let job_id = jobs::create_job(state, "ingest", Some(project_id.to_string()), params.clone()).await;
    let st = state.clone();
    let jid = job_id.clone();
    let pid = project_id.to_string();
    tokio::spawn(async move {
        run_ingest_job(st, jid, pid, params).await;
    });
    job_id
}

/// Run an ingest job: params.source = "file" | "url".
pub async fn run_ingest_job(state: AppState, job_id: String, project_id: String, params: Value) {
    let result = ingest_inner(&state, &job_id, &project_id, &params).await;
    match result {
        Ok(meta) => {
            jobs::finish_job(
                &state,
                &job_id,
                crate::jobs::JobStatus::Done,
                Some(json!({ "project": meta })),
                None,
            )
            .await;
        }
        Err(e) => {
            // The project dir exists solely for this ingest — a failed run
            // would leave a broken project (or a foreign project.json from an
            // archive) that lists but 404s on every request. Remove it.
            if let Some(dir) = state.resolve_project_dir(&project_id) {
                let _ = tokio::fs::remove_dir_all(&dir).await;
            }
            state.projects_cache_remove(&project_id).await;
            jobs::finish_job(
                &state,
                &job_id,
                crate::jobs::JobStatus::Error,
                None,
                Some(e.to_string()),
            )
            .await;
        }
    }
}

async fn ingest_inner(
    state: &AppState,
    job_id: &str,
    project_id: &str,
    params: &Value,
) -> ApiResult<ProjectMeta> {
    let dir = state
        .resolve_project_dir(project_id)
        .ok_or(ApiError::NotFound)?;
    // Tolerate a missing placeholder meta (zip uploads skip it so an
    // archive-provided project.json can land at the project root).
    let mut meta = storage::load_meta(&dir).unwrap_or_else(|_| ProjectMeta {
        id: project_id.to_string(),
        created_at: crate::jobs::now_unix(),
        ..Default::default()
    });

    let source = params
        .get("source")
        .and_then(|s| s.as_str())
        .unwrap_or("file");
    jobs::update_job(state, job_id, 0.01, "starting").await;

    let original: Option<PathBuf> = match source {
        "file" => {
            let rel = params
                .get("path")
                .and_then(|s| s.as_str())
                .ok_or_else(|| ApiError::BadRequest("missing path".into()))?;
            Some(dir.join(rel))
        }
        "url" => {
            let url = params
                .get("url")
                .and_then(|s| s.as_str())
                .ok_or_else(|| ApiError::BadRequest("missing url".into()))?;
            let prefetched = params.get("meta");
            Some(download_youtube(state, job_id, &dir, url, prefetched, &mut meta).await?)
        }
        "archive" => {
            let rel = params
                .get("path")
                .and_then(|s| s.as_str())
                .ok_or_else(|| ApiError::BadRequest("missing path".into()))?;
            ingest_archive(state, job_id, &dir, rel, &mut meta).await?
        }
        _ => return Err(ApiError::BadRequest(format!("unknown source {source}"))),
    };

    let Some(original) = original else {
        // Ready-made project: meta came from the archive's project.json.
        meta.id = project_id.to_string();
        jobs::update_job(state, job_id, 0.9, "saving project").await;
        ensure_theme(&dir, &mut meta).await;
        storage::save_meta(&dir, &meta)?;
        jobs::update_job(state, job_id, 1.0, "done").await;
        return Ok(meta);
    };

    // Probe + extract working audio.
    jobs::update_job(state, job_id, 0.7, "probing").await;
    let probe = audio::probe(&original).await?;
    audio::extract_cover(&original, &dir.join("cover.png")).await;
    if meta.title.is_empty() {
        let stem = original
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        meta.title = probe.title.clone().unwrap_or_else(|| {
            // yt-dlp output is named "source.<ext>" — don't show that as a title.
            if stem == "source" {
                format!("untitled-{}", &project_id[..8])
            } else if stem.is_empty() {
                project_id.to_string()
            } else {
                stem
            }
        });
    }
    if meta.artist.is_empty() {
        meta.artist = probe.artist.clone().unwrap_or_default();
    }
    meta.duration_ms = probe.duration_ms;
    meta.sample_rate = probe.sample_rate;
    meta.channels = probe.channels;
    meta.original_file = Some(original.file_name().unwrap().to_string_lossy().to_string());

    ensure_theme(&dir, &mut meta).await;

    jobs::update_job(state, job_id, 0.85, "extracting audio").await;
    let working = dir.join("working.wav");
    audio::extract_working(&original, &working).await?;
    meta.working_audio = Some("working.wav".into());

    storage::save_meta(&dir, &meta)?;
    jobs::update_job(state, job_id, 0.98, "finalizing").await;
    Ok(meta)
}

const COVER_NAMES: &[&str] = &[
    "cover.png", "cover.jpg", "cover.jpeg", "cover.webp", "cover.gif",
    "cover.avif", "cover.bmp", "cover.ico",
];

/// Derive the karaoke accent from the project's cover art, so even
/// read-only library projects arrive fully themed — no client-side writes.
async fn ensure_theme(dir: &Path, meta: &mut ProjectMeta) {
    for name in COVER_NAMES {
        let path = dir.join(name);
        if !path.is_file() {
            continue;
        }
        if let Some(accent) = audio::image_accent(&path).await {
            let mut kt = meta.karaoke_theme.take().unwrap_or_else(|| json!({}));
            let empty = kt
                .get("accent")
                .and_then(|v| v.as_str())
                .map(|s| s.is_empty())
                .unwrap_or(true);
            if empty {
                kt["accent"] = json!(accent);
            }
            meta.karaoke_theme = Some(kt);
        }
        break;
    }
}

/// Extract an uploaded zip into the project dir.
/// Returns `Some(audio_path)` for plain audio archives (probe still runs),
/// `None` when the archive is a ready-made project (project.json provided).
async fn ingest_archive(
    state: &AppState,
    job_id: &str,
    dir: &Path,
    rel: &str,
    meta: &mut ProjectMeta,
) -> ApiResult<Option<PathBuf>> {
    jobs::update_job(state, job_id, 0.08, "extracting archive").await;
    let zip_path = dir.join(rel);
    if !zip_path.is_file() {
        return Err(ApiError::BadRequest("archive file missing".into()));
    }
    // Extraction is blocking IO — keep it off the async executor and stream
    // real per-entry progress into the job.
    let st = state.clone();
    let zp = zip_path.clone();
    let d2 = dir.to_path_buf();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u64, u64)>();
    let extract = tokio::task::spawn_blocking(move || {
        crate::archive::extract_archive(&st, &zp, &d2, &mut |d, t| {
            let _ = tx.send((d, t));
        })
    });
    let mut last_report = std::time::Instant::now() - std::time::Duration::from_millis(120);
    while let Some((done, total)) = rx.recv().await {
        if total > 0 && last_report.elapsed() >= std::time::Duration::from_millis(120) {
            last_report = std::time::Instant::now();
            let pct = (done as f32 / total as f32 * 100.0).round() as u32;
            jobs::update_job(
                state,
                job_id,
                0.1 + 0.5 * done as f32 / total as f32,
                &format!("extracting archive — {pct}%"),
            )
            .await;
        }
    }
    extract
        .await
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("extract task failed: {e}")))??;
    jobs::update_job(state, job_id, 0.62, "checking project files").await;

    // Ready-made project: project.json at the archive root with usable audio.
    let pj = dir.join("project.json");
    if pj.is_file() {
        let text = std::fs::read_to_string(&pj)?;
        let mut m: ProjectMeta = serde_json::from_str(&text)
            .map_err(|e| ApiError::BadRequest(format!("invalid project.json in archive: {e}")))?;
        let playable = m
            .working_audio
            .as_ref()
            .is_some_and(|r| dir.join(r).is_file())
            || (m.instrumental.as_ref().is_some_and(|r| dir.join(r).is_file())
                && m.vocals.as_ref().is_some_and(|r| dir.join(r).is_file()));
        if !playable {
            return Err(ApiError::BadRequest(
                "archive project.json references no usable audio".into(),
            ));
        }
        m.id = meta.id.clone();
        if m.created_at == 0 {
            m.created_at = crate::jobs::now_unix();
        }
        *meta = m;
        return Ok(None);
    }

    let audio = crate::archive::find_audio(dir)
        .ok_or_else(|| ApiError::BadRequest("archive contains no audio file".into()))?;
    Ok(Some(audio))
}

/// Resolve a URL to video metadata (title/artist/duration/thumbnail) without downloading.
pub async fn resolve_url(state: &AppState, url: &str) -> ApiResult<Value> {
    let bin = crate::tools::ensure_ytdlp(state).await?;
    run_yt_dlp_json(&bin, url).await
}

async fn download_youtube(
    state: &AppState,
    job_id: &str,
    dir: &Path,
    url: &str,
    prefetched_meta: Option<&Value>,
    meta: &mut ProjectMeta,
) -> ApiResult<PathBuf> {
    let bin = crate::tools::ensure_ytdlp(state).await?;

    // 1) Metadata via yt-dlp -J (no download) — reuse prefetched if provided.
    jobs::update_job(state, job_id, 0.05, "fetching metadata").await;
    let meta_json = match prefetched_meta {
        Some(v) if v.is_object() => v.clone(),
        _ => run_yt_dlp_json(&bin, url).await?,
    };
    // YouTube Music often splits metadata: prefer track title, fall back to video title.
    let title = meta_json
        .get("track")
        .and_then(|t| t.as_str())
        .filter(|t| !t.trim().is_empty())
        .or_else(|| meta_json.get("title").and_then(|t| t.as_str()))
        .unwrap_or("");
    if !title.is_empty() {
        meta.title = title.to_string();
    }
    let artist = meta_json
        .get("artist")
        .or_else(|| meta_json.get("album_artist"))
        .or_else(|| meta_json.get("uploader"))
        .or_else(|| meta_json.get("channel"))
        .and_then(|a| a.as_str())
        .unwrap_or("")
        .to_string();
    if !artist.is_empty() {
        meta.artist = artist;
    }
    meta.duration_ms = meta_json
        .get("duration")
        .and_then(|d| d.as_f64())
        .map(|s| (s * 1000.0) as u64);
    meta.source_url = Some(url.to_string());
    let _ = storage::save_meta(dir, meta);

    // Cover art: the video's own thumbnail is the real artwork for this track.
    let thumb_url = meta_json
        .get("thumbnail")
        .and_then(|t| t.as_str())
        .map(str::to_string)
        .or_else(|| {
            meta_json
                .get("thumbnails")
                .and_then(|t| t.as_array())
                .and_then(|a| a.last())
                .and_then(|t| t.get("url"))
                .and_then(|u| u.as_str())
                .map(str::to_string)
        });
    if let Some(turl) = thumb_url {
        if let Ok(resp) = state.http.get(&turl).send().await {
            if let Ok(bytes) = resp.bytes().await {
                let ext = turl
                    .split(['?', '#'])
                    .next()
                    .and_then(|u| u.rsplit('.').next())
                    .filter(|e| matches!(*e, "jpg" | "jpeg" | "png" | "webp" | "gif" | "avif"))
                    .unwrap_or("jpg");
                let name = format!("cover.{}", if ext == "jpeg" { "jpg" } else { ext });
                let _ = tokio::fs::write(dir.join(name), &bytes).await;
            }
        }
    }

    // 2) Download bestaudio.
    jobs::update_job(state, job_id, 0.15, "downloading").await;
    let out_tpl = dir.join("source.%(ext)s");
    let mut cmd = tokio::process::Command::new(&bin);
    cmd.args([
        "--no-playlist",
        "-f", "bestaudio[ext=m4a]/bestaudio/best",
        "--newline",
        "--no-part",
        "--socket-timeout", "30",
        "-o",
    ])
    .arg(&out_tpl)
    .arg(url)
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        ApiError::Internal(anyhow::anyhow!("yt-dlp spawn failed: {e}"))
    })?;

    use tokio::io::{AsyncBufReadExt, BufReader};
    let stdout = child.stdout.take().expect("piped stdout");
    let mut lines = BufReader::new(stdout).lines();
    let mut last_pct = 0.0f32;
    loop {
        // Kill the download if yt-dlp goes silent for 3 minutes (stalled connection).
        let line = match tokio::time::timeout(std::time::Duration::from_secs(180), lines.next_line()).await {
            Ok(Ok(Some(l))) => l,
            Ok(Ok(None)) => break,
            Ok(Err(e)) => return Err(ApiError::Internal(anyhow::anyhow!("yt-dlp output read failed: {e}"))),
            Err(_) => {
                let _ = child.kill().await;
                return Err(ApiError::BadRequest("yt-dlp download stalled".into()));
            }
        };
        // yt-dlp --newline emits lines like: [download]  42.3% of ~4.00MiB
        if let Some(pct) = parse_download_pct(&line) {
            if pct > last_pct {
                last_pct = pct;
                let overall = 0.15 + 0.55 * (pct / 100.0);
                jobs::update_job(state, job_id, overall, "downloading").await;
            }
        }
    }
    let status = child.wait().await.map_err(ApiError::from)?;
    if !status.success() {
        let stderr = child.stderr.take();
        let _ = stderr;
        return Err(ApiError::BadRequest("yt-dlp download failed".into()));
    }

    // Find the produced file (ext may vary).
    let mut rd = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = rd.next_entry().await? {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("source.") {
            return Ok(entry.path());
        }
    }
    Err(ApiError::Internal(anyhow::anyhow!("yt-dlp produced no file")))
}

fn parse_download_pct(line: &str) -> Option<f32> {
    // "[download]  12.3%" or "[download] 100%"
    let idx = line.find("[download]")?;
    let rest = &line[idx + "[download]".len()..];
    let pct_str: String = rest
        .chars()
        .skip_while(|c| c.is_whitespace())
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    pct_str.parse().ok()
}

async fn run_yt_dlp_json(bin: &Path, url: &str) -> ApiResult<Value> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        tokio::process::Command::new(bin)
            .args(["--no-playlist", "-J", "--no-warnings"])
            .arg(url)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await
    .map_err(|_| ApiError::BadRequest("yt-dlp metadata timed out".into()))?
    .map_err(|e| ApiError::Internal(anyhow::anyhow!("yt-dlp spawn failed: {e}")))?;
    if !out.status.success() {
        return Err(ApiError::BadRequest(format!(
            "yt-dlp metadata failed: {}",
            String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>()
        )));
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}
