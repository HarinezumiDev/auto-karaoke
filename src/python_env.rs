use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::api::jobs;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Report a real setup stage to the job watcher (no-op without a job).
async fn stage(state: &AppState, job: Option<&str>, progress: f32, s: &str) {
    if let Some(j) = job {
        jobs::update_job(state, j, progress, s).await;
    }
}

fn venv_python(venv: &Path) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

/// Create data/venv if missing; returns python path.
pub async fn ensure_venv(state: &AppState, job: Option<&str>) -> ApiResult<PathBuf> {
    let venv = state.config.venv_dir();
    let py = venv_python(&venv);
    if py.exists() {
        return Ok(py);
    }
    stage(state, job, 0.02, "creating python venv").await;
    let system_py = which::which("python3")
        .or_else(|_| which::which("python"))
        .map_err(|_| ApiError::BadRequest("python3 not found".into()))?;

    let status = tokio::process::Command::new(&system_py)
        .args(["-m", "venv"])
        .arg(&venv)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .await
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("venv spawn failed: {e}")))?;
    if !status.success() {
        return Err(ApiError::BadRequest("failed to create python venv".into()));
    }
    // upgrade pip
    stage(state, job, 0.03, "upgrading pip").await;
    let s = tokio::process::Command::new(&py)
        .args(["-m", "pip", "install", "--upgrade", "pip"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map_err(ApiError::from)?;
    if !s.success() {
        tracing::warn!("pip upgrade failed (continuing anyway)");
    }
    Ok(py)
}

async fn pip_install(
    state: &AppState,
    job: Option<&str>,
    py: &Path,
    packages: &[&str],
    index_url: Option<&str>,
    progress: f32,
    label: &str,
) -> ApiResult<()> {
    stage(state, job, progress, label).await;
    // Wheels unpack into TMPDIR; /tmp is a small tmpfs — keep it on the data disk.
    let pip_tmp = state.config.data_dir.join("tmp");
    let _ = std::fs::create_dir_all(&pip_tmp);
    // Source builds (e.g. diffq) need Python.h; the extracted python3-devel
    // headers live here when the system devel package is absent.
    let pyinclude = state.config.data_dir.join("pydev").join("usr").join("include");
    let mut last_err = String::new();
    for attempt in 1..=3 {
        let mut cmd = tokio::process::Command::new(py);
        cmd.env("TMPDIR", &pip_tmp);
        if pyinclude.is_dir() {
            cmd.env("CPATH", &pyinclude);
        }
        cmd.args(["-m", "pip", "install", "--timeout", "120", "--retries", "8"]);
        if let Some(idx) = index_url {
            cmd.args(["--index-url", idx]);
        }
        cmd.args(packages)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        match cmd.output().await {
            Ok(out) if out.status.success() => return Ok(()),
            Ok(out) => {
                last_err = String::from_utf8_lossy(&out.stderr)
                    .chars()
                    .take(400)
                    .collect::<String>();
            }
            Err(e) => last_err = e.to_string(),
        }
        if attempt < 3 {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    }
    Err(ApiError::Internal(anyhow::anyhow!(
        "pip install {packages:?} failed after 3 attempts: {last_err}"
    )))
}

async fn module_importable(py: &Path, module: &str) -> bool {
    tokio::process::Command::new(py)
        .args(["-c", &format!("import {module}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Ensure venv with audio-separator (separation pipeline).
pub async fn ensure_python(state: &AppState, job: Option<&str>) -> ApiResult<PathBuf> {
    let py = ensure_venv(state, job).await?;
    // onnxruntime lives in the cpu/gpu extras — a bare install can't separate.
    let gpu = which::which("nvidia-smi").is_ok();
    let extra = if gpu { "gpu" } else { "cpu" };
    if !module_importable(&py, "audio_separator").await
        || !module_importable(&py, "onnxruntime").await
    {
        let pkg = format!("audio-separator[{extra}]");
        pip_install(
            state, job, &py,
            &[pkg.as_str()],
            None, 0.05, "installing audio-separator",
        )
        .await?;
    }
    if gpu && !torch_cuda_ok(&py).await {
        // Prefer CUDA torch on GPU machines.
        let _ = pip_install(
            state, job, &py,
            &["torch", "torchaudio"],
            Some("https://download.pytorch.org/whl/cu124"),
            0.07,
            "installing CUDA torch",
        )
        .await;
    }
    Ok(py)
}

async fn torch_cuda_ok(py: &Path) -> bool {
    let out = tokio::process::Command::new(py)
        .args(["-c", "import torch;print(torch.cuda.is_available())"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await;
    matches!(out, Ok(o) if o.status.success() && String::from_utf8_lossy(&o.stdout).contains("True"))
}

/// Ensure venv with faster-whisper (+ pyannote if diarizing).
pub async fn ensure_transcribe(state: &AppState, diarize: bool, job: Option<&str>) -> ApiResult<PathBuf> {
    let py = ensure_venv(state, job).await?;
    if !module_importable(&py, "faster_whisper").await {
        pip_install(state, job, &py, &["faster-whisper"], None, 0.05, "installing faster-whisper").await?;
    }
    if diarize && !module_importable(&py, "pyannote.audio").await {
        pip_install(state, job, &py, &["pyannote.audio"], None, 0.06, "installing pyannote").await?;
        // pyannote needs torch; ensure CUDA build on GPU machines.
        if which::which("nvidia-smi").is_ok() && !torch_cuda_ok(&py).await {
            let _ = pip_install(
                state, job, &py,
                &["torch", "torchaudio"],
                Some("https://download.pytorch.org/whl/cu124"),
                0.08,
                "installing CUDA torch",
            )
            .await;
        }
    }
    Ok(py)
}

/// Probe GPU/torch availability for capabilities endpoint.
pub async fn probe_capabilities(state: &AppState) -> serde_json::Value {
    let venv = state.config.venv_dir();
    let py = venv_python(&venv);

    let mut out = serde_json::json!({
        "venv_exists": py.exists(),
        "nvidia_smi": which::which("nvidia-smi").is_ok(),
        "python3": which::which("python3").is_ok() || which::which("python").is_ok(),
        "ffmpeg": which::which("ffmpeg").is_ok(),
        "yt_dlp": crate::tools::ytdlp_available(&state.config),
        "torch": null,
        "cuda_available": null,
        "gpu_name": null,
        "audio_separator": false,
        "faster_whisper": false,
        "pyannote": false,
    });

    if py.exists() {
        let script = r#"
import json, sys
info = {"audio_separator": False, "faster_whisper": False, "pyannote": False, "torch": None, "cuda_available": None, "gpu_name": None}
for mod, key in [("audio_separator","audio_separator"),("faster_whisper","faster_whisper"),("pyannote.audio","pyannote")]:
    try:
        __import__(mod)
        info[key] = True
    except Exception:
        pass
try:
    import torch
    info["torch"] = torch.__version__
    info["cuda_available"] = bool(torch.cuda.is_available())
    if info["cuda_available"]:
        info["gpu_name"] = torch.cuda.get_device_name(0)
except Exception:
    pass
print("__JSON__" + json.dumps(info))
"#;
        if let Ok(o) = tokio::process::Command::new(&py)
            .args(["-c", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .await
        {
            let stdout = String::from_utf8_lossy(&o.stdout);
            if let Some(pos) = stdout.find("__JSON__") {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&stdout[pos + 8..]) {
                    for (k, val) in v.as_object().into_iter().flatten() {
                        out[k] = val.clone();
                    }
                }
            }
        }
    }
    out
}
