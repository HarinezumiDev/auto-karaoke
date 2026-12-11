use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct LoginBody {
    pub token: String,
}

/// POST /api/auth/login — exchange the admin token for a session id.
pub async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let expected = state
        .config
        .auth_token
        .as_deref()
        .ok_or_else(|| ApiError::BadRequest("admin auth is not configured".into()))?;
    if body.token != expected {
        return Err(ApiError::Unauthorized);
    }
    let sid = state.create_session().await;
    Ok(Json(json!({
        "session": sid,
        "ttl_secs": state.config.session_ttl_secs,
    })))
}

/// POST /api/auth/logout — invalidate the caller's session.
pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    if let Some(sid) = headers
        .get("x-ak-session")
        .and_then(|v| v.to_str().ok())
    {
        state.drop_session(sid).await;
    }
    Ok(Json(json!({ "ok": true })))
}

fn dir_size(path: &std::path::Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

fn count_projects(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().join("project.json").is_file())
                .count()
        })
        .unwrap_or(0)
}

/// GET /api/admin/stats — server statistics for the admin panel.
pub async fn stats(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let jobs = state.jobs.lock().await;
    let mut by_kind: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    for j in jobs.values() {
        let entry = by_kind
            .entry(j.kind.clone())
            .or_insert_with(|| json!({ "total": 0, "queued": 0, "running": 0, "done": 0, "error": 0 }));
        entry["total"] = json!(entry["total"].as_u64().unwrap_or(0) + 1);
        let key = match j.status {
            crate::jobs::JobStatus::Queued => "queued",
            crate::jobs::JobStatus::Running => "running",
            crate::jobs::JobStatus::Done => "done",
            crate::jobs::JobStatus::Error => "error",
        };
        entry[key] = json!(entry[key].as_u64().unwrap_or(0) + 1);
    }

    let lib_projects = state
        .config
        .library_dir
        .as_ref()
        .map(|d| count_projects(d))
        .unwrap_or(0);
    let lib_size = state
        .config
        .library_dir
        .as_ref()
        .map(|d| dir_size(d))
        .unwrap_or(0);

    Ok(Json(json!({
        "uptime_secs": state.started.elapsed().as_secs(),
        "version": env!("CARGO_PKG_VERSION"),
        "auth": {
            "token_configured": state.config.auth_token.is_some(),
            "session_ttl_secs": state.config.session_ttl_secs,
            "active_sessions": state.sessions.lock().await.len(),
        },
        "features": {
            "allow_uploads": state.config.features.allow_uploads,
            "allow_separation": state.config.features.allow_separation,
            "allow_transcription": state.config.features.allow_transcription,
            "allow_auto_lyrics": state.config.features.allow_auto_lyrics,
            "allow_youtube": state.config.features.allow_youtube,
        },
        "uploads": {
            "max_upload_mb": state.config.uploads.max_upload_mb,
            "max_archive_mb": state.config.uploads.max_archive_mb,
            "max_archive_files": state.config.uploads.max_archive_files,
            "max_extract_mb": state.config.uploads.max_extract_mb,
        },
        "jobs": {
            "max_concurrent": state.config.max_concurrent_jobs,
            "total": jobs.len(),
            "by_kind": by_kind,
        },
        "projects": {
            "user": count_projects(&state.config.projects_dir()),
            "library": lib_projects,
        },
        "disk": {
            "data_dir": state.config.data_dir,
            "data_bytes": dir_size(&state.config.data_dir),
            "library_bytes": lib_size,
        },
        "tools": {
            "ffmpeg": which::which("ffmpeg").is_ok(),
            "ffprobe": which::which("ffprobe").is_ok(),
            "python3": which::which("python3").is_ok(),
            "yt_dlp": crate::tools::ytdlp_available(&state.config),
        },
    })))
}
