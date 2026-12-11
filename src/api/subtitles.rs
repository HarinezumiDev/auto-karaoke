use std::path::PathBuf;
use std::process::Stdio;

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::api::jobs;
use crate::error::{ApiError, ApiResult};
use crate::jobs::JobStatus;
use crate::python_env;
use crate::state::AppState;
use crate::storage;
use crate::subtitles;

#[derive(Debug, Deserialize)]
pub struct TranscribeBody {
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_device")]
    pub device: String,
    #[serde(default = "default_compute")]
    pub compute: String,
    #[serde(default)]
    pub diarize: bool,
    #[serde(default)]
    pub language: Option<String>,
    /// "vocals" (default, needs stems) or "working" (full mix).
    #[serde(default = "default_source")]
    pub source: String,
}

fn default_model() -> String { "small".into() }
fn default_device() -> String { "auto".into() }
fn default_compute() -> String { "auto".into() }
fn default_source() -> String { "vocals".into() }

const ALLOWED_MODELS: &[&str] = &["tiny", "tiny.en", "base", "base.en", "small", "small.en", "medium", "medium.en", "large-v3"];

/// POST /api/projects/{id}/transcribe — start ASR job.
pub async fn transcribe(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<TranscribeBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let dir = state
        .resolve_project_dir(&id)
        .ok_or(ApiError::NotFound)?;
    if !ALLOWED_MODELS.contains(&body.model.as_str()) {
        return Err(ApiError::BadRequest(format!("unknown model {}", body.model)));
    }
    let meta = storage::load_meta(&dir)?;
    let input_rel = match body.source.as_str() {
        "working" => meta.working_audio.clone(),
        _ => meta.vocals.clone().or(meta.working_audio.clone()),
    }
    .ok_or_else(|| ApiError::BadRequest("no audio to transcribe".into()))?;
    if !dir.join(&input_rel).is_file() {
        return Err(ApiError::BadRequest("audio file missing".into()));
    }

    let job_id = jobs::create_job(
        &state,
        "transcribe",
        Some(id.clone()),
        json!({ "model": body.model, "device": body.device, "diarize": body.diarize, "source": body.source }),
    )
    .await;
    let st = state.clone();
    let jid = job_id.clone();
    let pid = id.clone();
    tokio::spawn(async move {
        run_transcribe(st, jid, pid, body, input_rel).await;
    });
    Ok(Json(json!({ "job_id": job_id })))
}

async fn run_transcribe(
    state: AppState,
    job_id: String,
    project_id: String,
    body: TranscribeBody,
    input_rel: String,
) {
    // Serialize heavy jobs per [jobs] max_concurrent; keep the job "queued" meanwhile.
    jobs::update_job(&state, &job_id, 0.0, "queued").await;
    let _permit = state.job_permits.acquire().await.expect("semaphore closed");
    let result = transcribe_inner(&state, &job_id, &project_id, &body, &input_rel).await;
    match result {
        Ok(()) => {
            jobs::finish_job(&state, &job_id, JobStatus::Done, Some(json!({ "ok": true })), None).await;
        }
        Err(e) => {
            jobs::finish_job(&state, &job_id, JobStatus::Error, None, Some(e.to_string())).await;
        }
    }
}

async fn transcribe_inner(
    state: &AppState,
    job_id: &str,
    project_id: &str,
    body: &TranscribeBody,
    input_rel: &str,
) -> ApiResult<()> {
    let dir = state
        .resolve_project_dir(project_id)
        .ok_or(ApiError::NotFound)?;
    jobs::update_job(state, job_id, 0.02, "setting up python env").await;
    let py = python_env::ensure_transcribe(state, body.diarize, Some(job_id)).await?;

    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scripts")
        .join("transcribe.py");
    if !script.is_file() {
        return Err(ApiError::Internal(anyhow::anyhow!("transcribe.py not found")));
    }

    let input = dir.join(input_rel);
    let out = dir.join("subtitles.json");

    jobs::update_job(state, job_id, 0.1, "starting transcription").await;
    let mut cmd = tokio::process::Command::new(&py);
    cmd.arg(&script)
        .args(["--input"]).arg(&input)
        .args(["--out"]).arg(&out)
        .args(["--model", &body.model, "--device", &body.device, "--compute", &body.compute])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if body.diarize {
        cmd.arg("--diarize");
    }
    if let Some(lang) = &body.language {
        cmd.args(["--language", lang]);
    }

    let mut child = cmd.spawn().map_err(|e| ApiError::Internal(anyhow::anyhow!("spawn failed: {e}")))?;
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        use tokio::io::AsyncReadExt;
        let mut s = stderr;
        let _ = s.read_to_string(&mut buf).await;
        buf
    });

    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(rest) = line.strip_prefix("AK_PROGRESS ") {
            if let Ok(v) = serde_json::from_str::<Value>(rest) {
                let progress = v.get("progress").and_then(|p| p.as_f64()).unwrap_or(0.0) as f32;
                let stage = v.get("stage").and_then(|s| s.as_str()).unwrap_or("working").to_string();
                jobs::update_job(state, job_id, progress, &stage).await;
            }
        }
    }

    let status = child.wait().await.map_err(ApiError::from)?;
    let stderr_buf = stderr_task.await.unwrap_or_default();
    if !status.success() || !out.is_file() {
        let tail: String = stderr_buf.chars().rev().take(500).collect::<String>().chars().rev().collect();
        return Err(ApiError::Internal(anyhow::anyhow!("transcription failed: {tail}")));
    }

    // Validate output JSON.
    let data: Value = serde_json::from_str(&tokio::fs::read_to_string(&out).await?)?;
    let nseg = data.get("segments").and_then(|s| s.as_array()).map(|a| a.len()).unwrap_or(0);
    if nseg == 0 {
        return Err(ApiError::Internal(anyhow::anyhow!("no speech detected")));
    }

    let mut meta = storage::load_meta(&dir)?;
    meta.subtitles_file = Some("subtitles.json".into());
    storage::save_meta(&dir, &meta)?;
    jobs::update_job(state, job_id, 1.0, "done").await;
    Ok(())
}

/// POST /api/projects/{id}/subtitles/as-lyrics — use ASR words (with speakers) as karaoke lyrics.
pub async fn as_lyrics(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let dir = state
        .resolve_project_dir(&id)
        .ok_or(ApiError::NotFound)?;
    let raw = tokio::fs::read_to_string(dir.join("subtitles.json"))
        .await
        .map_err(|_| ApiError::NotFound)?;
    let data: Value = serde_json::from_str(&raw)?;
    let words = data
        .get("words")
        .and_then(|w| w.as_array())
        .ok_or_else(|| ApiError::BadRequest("subtitles.json has no words".into()))?;
    if words.is_empty() {
        return Err(ApiError::BadRequest("empty words".into()));
    }
    let payload = json!({
        "provider": "asr",
        "model": data.get("model"),
        "words": words,
    });
    tokio::fs::write(dir.join("lyrics.json"), serde_json::to_string(&payload)?).await?;
    let mut meta = storage::load_meta(&dir)?;
    meta.lyrics_file = Some("lyrics.json".into());
    storage::save_meta(&dir, &meta)?;
    Ok(Json(json!({ "ok": true, "words": words.len() })))
}

#[derive(Debug, Deserialize)]
pub struct ExportQuery {
    pub format: Option<String>,
}

/// GET /api/projects/{id}/subtitles?format=srt|vtt|ass|lrc|json
pub async fn export(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<ExportQuery>,
) -> ApiResult<Response> {
    let dir = state
        .resolve_project_dir(&id)
        .ok_or(ApiError::NotFound)?;
    let meta = storage::load_meta(&dir)?;
    let rel = meta.subtitles_file.clone().ok_or(ApiError::NotFound)?;
    let raw = tokio::fs::read_to_string(dir.join(&rel)).await?;
    let data: Value = serde_json::from_str(&raw)?;

    let format = q.format.unwrap_or_else(|| "json".into());
    let (body, mime, ext) = match format.as_str() {
        "srt" => (subtitles::to_srt(&data), "application/x-subrip", "srt"),
        "vtt" => (subtitles::to_vtt(&data), "text/vtt", "vtt"),
        "ass" => (subtitles::to_ass(&data), "text/x-ssa", "ass"),
        "lrc" => (subtitles::to_lrc(&data), "text/plain", "lrc"),
        _ => (raw, "application/json", "json"),
    };

    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"subtitles.{ext}\""))
        .body(axum::body::Body::from(body))
        .unwrap())
}
