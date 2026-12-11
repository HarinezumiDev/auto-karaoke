use std::process::Stdio;

use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::audio;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::storage::{self, TakeMeta};

/// POST /api/projects/{id}/takes — multipart "file" (recorded vocal take).
pub async fn upload_take(
    State(state): State<AppState>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<Json<serde_json::Value>> {
    let dir = state
        .resolve_project_dir(&id)
        .ok_or(ApiError::NotFound)?;

    let mut bytes: Option<bytes::Bytes> = None;
    let mut ext = "webm".to_string();
    while let Some(field) = multipart.next_field().await.map_err(|e| {
        ApiError::BadRequest(format!("multipart error: {e}"))
    })? {
        if field.name() != Some("file") {
            continue;
        }
        if let Some(fname) = field.file_name() {
            if let Some(e) = std::path::Path::new(fname).extension().and_then(|e| e.to_str()) {
                ext = e.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
            }
        }
        if ext.is_empty() {
            ext = "webm".into();
        }
        bytes = Some(field.bytes().await.map_err(|e| {
            ApiError::BadRequest(format!("read failed: {e}"))
        })?);
        break;
    }
    let Some(bytes) = bytes else {
        return Err(ApiError::BadRequest("no file field".into()));
    };
    if bytes.is_empty() {
        return Err(ApiError::BadRequest("empty take".into()));
    }

    let take_id = Uuid::new_v4().to_string();
    let takes_dir = dir.join("takes");
    tokio::fs::create_dir_all(&takes_dir).await?;
    let raw_path = takes_dir.join(format!("{take_id}.{ext}"));
    tokio::fs::write(&raw_path, &bytes).await?;

    // Normalize to wav for mixing (skip if already wav).
    let wav_path = if ext.eq_ignore_ascii_case("wav") {
        raw_path.clone()
    } else {
        let p = takes_dir.join(format!("{take_id}.wav"));
        audio::to_wav(&raw_path, &p).await?;
        let _ = tokio::fs::remove_file(&raw_path).await;
        p
    };

    let probe = audio::probe(&wav_path).await.unwrap_or_default();

    let mut meta = storage::load_meta(&dir)?;
    meta.takes.push(TakeMeta {
        id: take_id.clone(),
        file: format!("takes/{take_id}.wav"),
        created_at: crate::jobs::now_unix(),
        duration_ms: probe.duration_ms,
    });
    storage::save_meta(&dir, &meta)?;

    Ok(Json(json!({ "take": meta.takes.last().unwrap() })))
}

#[derive(Debug, Deserialize)]
pub struct MixBody {
    pub take_id: String,
}

/// POST /api/projects/{id}/mix — {take_id} → mixes take + instrumental.
pub async fn mix(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<MixBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let dir = state
        .resolve_project_dir(&id)
        .ok_or(ApiError::NotFound)?;
    let mut meta = storage::load_meta(&dir)?;

    let take = meta
        .takes
        .iter()
        .find(|t| t.id == body.take_id)
        .ok_or_else(|| ApiError::BadRequest("unknown take_id".into()))?
        .clone();
    let instrumental_rel = meta
        .instrumental
        .clone()
        .ok_or_else(|| ApiError::BadRequest("no instrumental stem — run separation first".into()))?;

    let take_path = dir.join(&take.file);
    let inst_path = dir.join(&instrumental_rel);
    if !take_path.is_file() || !inst_path.is_file() {
        return Err(ApiError::BadRequest("audio file missing".into()));
    }

    let mix_id = Uuid::new_v4().to_string();
    let mixes_dir = dir.join("mixes");
    tokio::fs::create_dir_all(&mixes_dir).await?;
    let out_path = mixes_dir.join(format!("{mix_id}.wav"));

    // amix take + instrumental, limiter to avoid clipping.
    let fc = "[0:a]aformat=channel_layouts=stereo,highpass=f=80[take];\
              [1:a]aformat=channel_layouts=stereo[inst];\
              [take][inst]amix=inputs=2:duration=first:normalize=0[m];\
              [m]alimiter=limit=0.95[out]";

    let status = tokio::process::Command::new("ffmpeg")
        .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(&take_path)
        .arg("-i")
        .arg(&inst_path)
        .args(["-filter_complex", fc, "-map", "[out]", "-ar", "48000", "-c:a", "pcm_s16le"])
        .arg(&out_path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .await
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("ffmpeg spawn failed: {e}")))?;

    if !status.success() {
        return Err(ApiError::BadRequest("ffmpeg mix failed".into()));
    }

    let probe = audio::probe(&out_path).await.unwrap_or_default();
    let rel = format!("mixes/{mix_id}.wav");
    meta.mixes.push(crate::storage::MixMeta {
        id: mix_id.clone(),
        file: rel.clone(),
        take_id: body.take_id,
        created_at: crate::jobs::now_unix(),
    });
    let _ = probe;
    storage::save_meta(&dir, &meta)?;

    Ok(Json(json!({ "mix": meta.mixes.last().unwrap() })))
}

/// POST /api/projects/{id}/mixes — multipart "file": a mix rendered in the
/// browser (instrumental + vocal). Stored as mixes/{id}.wav like server mixes.
pub async fn upload_mix(
    State(state): State<AppState>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<Json<serde_json::Value>> {
    let dir = state
        .resolve_project_dir(&id)
        .ok_or(ApiError::NotFound)?;

    let mut bytes: Option<bytes::Bytes> = None;
    let mut ext = "wav".to_string();
    let mut take_id = "local".to_string();
    while let Some(field) = multipart.next_field().await.map_err(|e| {
        ApiError::BadRequest(format!("multipart error: {e}"))
    })? {
        match field.name() {
            Some("take_id") => {
                take_id = field.text().await.unwrap_or_else(|_| "local".into());
            }
            Some("file") => {
                if let Some(fname) = field.file_name() {
                    if let Some(e) = std::path::Path::new(fname).extension().and_then(|e| e.to_str()) {
                        ext = e.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
                    }
                }
                if ext.is_empty() {
                    ext = "wav".into();
                }
                bytes = Some(field.bytes().await.map_err(|e| {
                    ApiError::BadRequest(format!("read failed: {e}"))
                })?);
            }
            _ => {}
        }
    }
    let Some(bytes) = bytes else {
        return Err(ApiError::BadRequest("no file field".into()));
    };
    if bytes.is_empty() {
        return Err(ApiError::BadRequest("empty mix".into()));
    }

    let mix_id = Uuid::new_v4().to_string();
    let mixes_dir = dir.join("mixes");
    tokio::fs::create_dir_all(&mixes_dir).await?;
    let raw_path = mixes_dir.join(format!("{mix_id}.{ext}"));
    tokio::fs::write(&raw_path, &bytes).await?;

    let wav_path = if ext.eq_ignore_ascii_case("wav") {
        raw_path.clone()
    } else {
        let p = mixes_dir.join(format!("{mix_id}.wav"));
        audio::to_wav(&raw_path, &p).await?;
        let _ = tokio::fs::remove_file(&raw_path).await;
        p
    };

    let mut meta = storage::load_meta(&dir)?;
    meta.mixes.push(crate::storage::MixMeta {
        id: mix_id.clone(),
        file: format!("mixes/{mix_id}.wav"),
        take_id,
        created_at: crate::jobs::now_unix(),
    });
    storage::save_meta(&dir, &meta)?;
    let _ = wav_path;

    Ok(Json(json!({ "mix": meta.mixes.last().unwrap() })))
}

/// DELETE /api/projects/{id}/takes/{take_id}
pub async fn delete_take(
    State(state): State<AppState>,
    Path((id, take_id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    let dir = state
        .resolve_project_dir(&id)
        .ok_or(ApiError::NotFound)?;
    let mut meta = storage::load_meta(&dir)?;
    let Some(pos) = meta.takes.iter().position(|t| t.id == take_id) else {
        return Err(ApiError::NotFound);
    };
    let take = meta.takes.remove(pos);
    let _ = tokio::fs::remove_file(dir.join(&take.file)).await;
    storage::save_meta(&dir, &meta)?;
    Ok(StatusCode::NO_CONTENT)
}
