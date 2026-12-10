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
    let dir = state.project_dir(project_id);
    if !dir.is_dir() {
        return Err(ApiError::NotFound);
    }
    let mut meta = storage::load_meta(&dir)?;

    let source = params
        .get("source")
        .and_then(|s| s.as_str())
        .unwrap_or("file");

    let original: PathBuf = match source {
        "file" => {
            let rel = params
                .get("path")
                .and_then(|s| s.as_str())
                .ok_or_else(|| ApiError::BadRequest("missing path".into()))?;
            dir.join(rel)
        }
        "url" => {
            let url = params
                .get("url")
                .and_then(|s| s.as_str())
                .ok_or_else(|| ApiError::BadRequest("missing url".into()))?;
            let prefetched = params.get("meta");
            download_youtube(state, job_id, &dir, url, prefetched, &mut meta).await?
        }
        _ => return Err(ApiError::BadRequest(format!("unknown source {source}"))),
    };

    // Probe + extract working audio.
    jobs::update_job(state, job_id, 0.7, "probing").await;
    let probe = audio::probe(&original).await?;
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

    jobs::update_job(state, job_id, 0.85, "extracting audio").await;
    let working = dir.join("working.wav");
    audio::extract_working(&original, &working).await?;
    meta.working_audio = Some("working.wav".into());

    storage::save_meta(&dir, &meta)?;
    jobs::update_job(state, job_id, 0.98, "finalizing").await;
    Ok(meta)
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

    // 2) Download bestaudio.
    jobs::update_job(state, job_id, 0.15, "downloading").await;
    let out_tpl = dir.join("source.%(ext)s");
    let mut cmd = tokio::process::Command::new(&bin);
    cmd.args([
        "--no-playlist",
        "-f", "bestaudio[ext=m4a]/bestaudio/best",
        "--newline",
        "--no-part",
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
    while let Ok(Some(line)) = lines.next_line().await {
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
    let out = tokio::process::Command::new(bin)
        .args(["--no-playlist", "-J", "--no-warnings"])
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("yt-dlp spawn failed: {e}")))?;
    if !out.status.success() {
        return Err(ApiError::BadRequest(format!(
            "yt-dlp metadata failed: {}",
            String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>()
        )));
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}
