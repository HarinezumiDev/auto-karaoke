use std::path::PathBuf;
use std::process::Stdio;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::api::jobs;
use crate::error::{ApiError, ApiResult};
use crate::jobs::JobStatus;
use crate::python_env;
use crate::state::AppState;
use crate::storage::{self, ProjectMeta};

const QUALITIES: &[&str] = &["fast", "balanced", "high", "maximum"];

pub fn valid_quality(q: &str) -> bool {
    QUALITIES.contains(&q)
}

/// Enqueue a separation job for a project. Returns job id.
pub async fn enqueue_separation(
    state: &AppState,
    project_id: &str,
    quality: &str,
) -> ApiResult<String> {
    if !valid_quality(quality) {
        return Err(ApiError::BadRequest(format!("unknown quality {quality}")));
    }
    let dir = state
        .resolve_project_dir(project_id)
        .ok_or(ApiError::NotFound)?;
    let meta = storage::load_meta(&dir)?;
    if meta.working_audio.is_none() {
        return Err(ApiError::BadRequest("project has no working audio yet".into()));
    }
    let job_id = jobs::create_job(
        state,
        "separation",
        Some(project_id.to_string()),
        json!({ "quality": quality }),
    )
    .await;
    let st = state.clone();
    let jid = job_id.clone();
    let pid = project_id.to_string();
    let q = quality.to_string();
    tokio::spawn(async move {
        run_separation_job(st, jid, pid, q).await;
    });
    Ok(job_id)
}

async fn run_separation_job(state: AppState, job_id: String, project_id: String, quality: String) {
    // Serialize heavy jobs per [jobs] max_concurrent; keep the job "queued" meanwhile.
    jobs::update_job(&state, &job_id, 0.0, "queued").await;
    let _permit = state.job_permits.acquire().await.expect("semaphore closed");
    match separation_inner(&state, &job_id, &project_id, &quality).await {
        Ok(meta) => {
            jobs::finish_job(
                &state,
                &job_id,
                JobStatus::Done,
                Some(json!({ "project": meta })),
                None,
            )
            .await;
        }
        Err(e) => {
            jobs::finish_job(
                &state,
                &job_id,
                JobStatus::Error,
                None,
                Some(e.to_string()),
            )
            .await;
        }
    }
}

async fn separation_inner(
    state: &AppState,
    job_id: &str,
    project_id: &str,
    quality: &str,
) -> ApiResult<ProjectMeta> {
    let dir = state
        .resolve_project_dir(project_id)
        .ok_or(ApiError::NotFound)?;
    let mut meta = storage::load_meta(&dir)?;
    let working = dir.join(meta.working_audio.clone().unwrap_or_else(|| "working.wav".into()));
    if !working.is_file() {
        return Err(ApiError::BadRequest("working.wav missing".into()));
    }

    // Python env (venv + audio-separator). First run downloads torch — slow.
    jobs::update_job(state, job_id, 0.02, "setting up python env").await;
    let py = python_env::ensure_python(state, Some(job_id)).await?;

    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scripts")
        .join("separate.py");
    if !script.is_file() {
        return Err(ApiError::Internal(anyhow::anyhow!("separate.py not found")));
    }

    let outdir = dir.join("stems");
    let tmpdir = dir.join(".sep_tmp");
    let models_dir = state.config.data_dir.join("models");
    std::fs::create_dir_all(&models_dir)?;
    std::fs::create_dir_all(&tmpdir)?;

    jobs::update_job(state, job_id, 0.1, "starting separation").await;

    let mut cmd = tokio::process::Command::new(&py);
    cmd.arg(&script)
        .args([
            "--input",
        ])
        .arg(&working)
        .args(["--outdir"])
        .arg(&outdir)
        .args(["--quality", quality, "--model_dir"])
        .arg(&models_dir)
        .args(["--tmp_dir"])
        .arg(&tmpdir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        ApiError::Internal(anyhow::anyhow!("separate.py spawn failed: {e}"))
    })?;

    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");

    // Read stderr in background for error reporting.
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        use tokio::io::AsyncReadExt;
        let mut s = stderr;
        let _ = s.read_to_string(&mut buf).await;
        buf
    });

    let mut lines = BufReader::new(stdout).lines();
    let mut result: Option<Value> = None;
    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(rest) = line.strip_prefix("AK_PROGRESS ") {
            if let Ok(v) = serde_json::from_str::<Value>(rest) {
                let progress = v.get("progress").and_then(|p| p.as_f64()).unwrap_or(0.0) as f32;
                let stage = v.get("stage").and_then(|s| s.as_str()).unwrap_or("working").to_string();
                jobs::update_job(state, job_id, progress, &stage).await;
            }
        } else if let Some(rest) = line.strip_prefix("AK_RESULT ") {
            result = serde_json::from_str::<Value>(rest).ok();
        }
    }

    let status = child.wait().await.map_err(ApiError::from)?;
    let stderr_buf = stderr_task.await.unwrap_or_default();

    if !status.success() {
        let tail: String = stderr_buf.chars().rev().take(500).collect::<String>().chars().rev().collect();
        return Err(ApiError::Internal(anyhow::anyhow!(
            "separation failed (exit {status}): {tail}"
        )));
    }

    let res = result.ok_or_else(|| ApiError::Internal(anyhow::anyhow!("no AK_RESULT from script")))?;

    // Verify expected stems exist.
    for key in ["vocals", "instrumental"] {
        let p = res.get(key).and_then(|v| v.as_str()).unwrap_or("");
        if p.is_empty() || !PathBuf::from(p).is_file() {
            return Err(ApiError::Internal(anyhow::anyhow!("missing stem {key}")));
        }
    }

    // Update project meta.
    meta.stems_dir = Some("stems".into());
    meta.vocals = Some("stems/vocals.wav".into());
    meta.instrumental = Some("stems/instrumental.wav".into());
    storage::save_meta(&dir, &meta)?;

    // Cleanup tmp dir (keep stems).
    let _ = tokio::fs::remove_dir_all(&tmpdir).await;

    jobs::update_job(state, job_id, 1.0, "done").await;
    Ok(meta)
}
