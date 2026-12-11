use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::gate::AdminSession;
use crate::ingest;
use crate::state::AppState;
use crate::storage::{self, ProjectMeta};

fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok()
}

fn project_dir(state: &AppState, id: &str) -> ApiResult<std::path::PathBuf> {
    if !valid_id(id) {
        return Err(ApiError::BadRequest("invalid project id".into()));
    }
    state
        .resolve_project_dir(id)
        .ok_or(ApiError::NotFound)
}

const COVER_NAMES: &[&str] = &[
    "cover.png", "cover.jpg", "cover.jpeg", "cover.webp", "cover.gif",
    "cover.avif", "cover.bmp", "cover.ico",
];

/// Cover image bundled with the project (cover.png/jpg/...), if any.
fn cover_url(id: &str, dir: &std::path::Path) -> Option<String> {
    COVER_NAMES
        .iter()
        .find(|n| dir.join(n).is_file())
        .map(|n| format!("/api/projects/{id}/files/{n}"))
}

fn project_json(state: &AppState, id: &str, dir: &std::path::Path, meta: &ProjectMeta) -> serde_json::Value {
    json!({
        "id": meta.id,
        "title": meta.title,
        "artist": meta.artist,
        "duration_ms": meta.duration_ms,
        "created_at": meta.created_at,
        "has_stems": meta.instrumental.is_some(),
        "has_lyrics": meta.lyrics_file.is_some(),
        "library": state.is_library_dir(dir),
        "cover_url": cover_url(id, dir),
    })
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    /// "1" → only library projects; default → only user projects; "all" handled via all=1.
    pub library: Option<String>,
    pub all: Option<String>,
}

/// List projects. Default: user projects only. ?library=1: read-only library.
/// ?all=1: everything merged.
pub async fn list(
    State(state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<ListQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let want_library = q.library.as_deref() == Some("1");
    let want_all = q.all.as_deref() == Some("1");
    let mut projects = Vec::new();
    let mut roots = vec![state.config.projects_dir()];
    if let Some(lib) = &state.config.library_dir {
        roots.push(lib.clone());
    }
    for (ri, root) in roots.into_iter().enumerate() {
        let is_lib_root = ri == 1;
        if want_library != is_lib_root && !want_all {
            continue;
        }
        let mut entries = match tokio::fs::read_dir(&root).await {
            Ok(e) => e,
            Err(_) => continue,
        };
        while let Some(entry) = entries.next_entry().await? {
            let id = entry.file_name().to_string_lossy().to_string();
            if !valid_id(&id) {
                continue;
            }
            if let Ok(meta) = storage::load_meta(&entry.path()) {
                projects.push(project_json(&state, &id, &entry.path(), &meta));
            }
        }
    }
    projects.sort_by_key(|p| p["created_at"].as_i64().unwrap_or(0));
    projects.reverse();
    Ok(Json(json!({ "projects": projects })))
}

pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let dir = project_dir(&state, &id)?;
    let meta = storage::load_meta(&dir)?;
    let mut v = serde_json::to_value(&meta)?;
    v["library"] = json!(state.is_library_dir(&dir));
    v["cover_url"] = json!(cover_url(&id, &dir));
    Ok(Json(json!({ "project": v })))
}

/// Create an empty project (placeholder until M2 ingestion lands).
pub async fn create(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let id = Uuid::new_v4().to_string();
    let dir = state.project_dir(&id);
    tokio::fs::create_dir_all(&dir).await?;
    let meta = ProjectMeta {
        id: id.clone(),
        created_at: crate::jobs::now_unix(),
        ..Default::default()
    };
    storage::save_meta(&dir, &meta)?;
    Ok(Json(json!({ "project": meta })))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let dir = project_dir(&state, &id)?;
    tokio::fs::remove_dir_all(&dir).await?;
    state.projects_cache_remove(&id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct DestQuery {
    /// "library" → create the project inside [library] path (admin only).
    pub dest: Option<String>,
}

fn wants_library(
    q: &DestQuery,
    admin: Option<&AdminSession>,
) -> ApiResult<bool> {
    if q.dest.as_deref() != Some("library") {
        return Ok(false);
    }
    if admin.is_none() {
        return Err(ApiError::Forbidden("library destination requires admin".into()));
    }
    Ok(true)
}

async fn new_project_dir(state: &AppState, to_library: bool) -> ApiResult<(String, std::path::PathBuf)> {
    let id = Uuid::new_v4().to_string();
    let root = if to_library {
        state
            .config
            .library_dir
            .clone()
            .ok_or_else(|| ApiError::BadRequest("library path is not configured".into()))?
    } else {
        state.config.projects_dir()
    };
    let dir = root.join(&id);
    tokio::fs::create_dir_all(&dir).await?;
    Ok((id, dir))
}

/// POST /api/projects/upload — multipart file field "file".
pub async fn upload(
    State(state): State<AppState>,
    Query(dq): Query<DestQuery>,
    admin: Option<Extension<AdminSession>>,
    mut multipart: Multipart,
) -> ApiResult<Json<serde_json::Value>> {
    let (id, dir) = new_project_dir(&state, wants_library(&dq, admin.as_deref())?).await?;

    let mut saved_name: Option<(String, bool)> = None;
    while let Some(field) = multipart.next_field().await.map_err(|e| {
        ApiError::BadRequest(format!("multipart error: {e}"))
    })? {
        if field.name() != Some("file") {
            continue;
        }
        let filename = field
            .file_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "upload.bin".into());
        // Keep only a safe extension.
        let raw_ext = std::path::Path::new(&filename)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_archive = raw_ext == "zip";
        let ext = raw_ext
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect::<String>();
        let ext = if ext.is_empty() { "bin".into() } else { ext };
        let safe_name = if is_archive { "archive.zip".into() } else { format!("original.{ext}") };
        let dest = dir.join(&safe_name);
        let bytes = field.bytes().await.map_err(|e| {
            ApiError::BadRequest(format!("read upload failed: {e}"))
        })?;
        if bytes.is_empty() {
            return Err(ApiError::BadRequest("empty file".into()));
        }
        let max_bytes = (if is_archive {
            state.config.uploads.max_archive_mb
        } else {
            state.config.uploads.max_upload_mb
        }) << 20;
        if bytes.len() as u64 > max_bytes {
            return Err(ApiError::BadRequest(format!(
                "file too large (max {} MiB)",
                max_bytes >> 20
            )));
        }
        tokio::fs::write(&dest, &bytes).await?;
        saved_name = Some((safe_name, is_archive));
        break;
    }

    let Some((name, is_archive)) = saved_name else {
        return Err(ApiError::BadRequest("no file field".into()));
    };

    // For archives, skip the placeholder project.json: a ready-made archive
    // provides its own at the project root.
    let meta = if is_archive {
        ProjectMeta {
            id: id.clone(),
            created_at: crate::jobs::now_unix(),
            original_file: Some(name.clone()),
            ..Default::default()
        }
    } else {
        ProjectMeta {
            id: id.clone(),
            title: std::path::Path::new(&name)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
            created_at: crate::jobs::now_unix(),
            original_file: Some(name.clone()),
            ..Default::default()
        }
    };
    if !is_archive {
        storage::save_meta(&dir, &meta)?;
    }

    let job_id = ingest::enqueue_ingest(
        &state,
        &id,
        json!({ "source": if is_archive { "archive" } else { "file" }, "path": name }),
    )
    .await;

    Ok(Json(json!({ "project": meta, "job_id": job_id })))
}

#[derive(Debug, Deserialize)]
pub struct FromUrlBody {
    pub url: String,
    /// Optional pre-resolved yt-dlp metadata (from /resolve-url) to skip re-fetching.
    pub meta: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct ResolveUrlBody {
    pub url: String,
}

/// POST /api/resolve-url — fetch video metadata (no project created yet).
pub async fn resolve_url(
    State(state): State<AppState>,
    Json(body): Json<ResolveUrlBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let url = body.url.trim().to_string();
    if url.is_empty() || !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(ApiError::BadRequest("invalid url".into()));
    }
    let meta = crate::ingest::resolve_url(&state, &url).await?;
    let pick = |keys: &[&str]| -> Option<String> {
        for k in keys {
            if let Some(s) = meta.get(*k).and_then(|v| v.as_str()) {
                if !s.trim().is_empty() {
                    return Some(s.to_string());
                }
            }
        }
        None
    };
    let duration = meta
        .get("duration")
        .and_then(|d| d.as_f64())
        .map(|s| (s * 1000.0) as u64);
    Ok(Json(json!({
        "title": pick(&["track", "title"]),
        "artist": pick(&["artist", "album_artist", "uploader", "channel"]),
        "duration_ms": duration,
        "thumbnail": pick(&["thumbnail"]),
        "uploader": pick(&["uploader", "channel"]),
        "webpage_url": pick(&["webpage_url", "original_url"]),
        "meta": meta,
    })))
}

/// POST /api/projects/from-url — {url, meta?} → yt-dlp download job.
pub async fn from_url(
    State(state): State<AppState>,
    Query(dq): Query<DestQuery>,
    admin: Option<Extension<AdminSession>>,
    Json(body): Json<FromUrlBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let url = body.url.trim().to_string();
    if url.is_empty() || !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(ApiError::BadRequest("invalid url".into()));
    }
    let (id, dir) = new_project_dir(&state, wants_library(&dq, admin.as_deref())?).await?;
    let mut meta = ProjectMeta {
        id: id.clone(),
        created_at: crate::jobs::now_unix(),
        source_url: Some(url.clone()),
        ..Default::default()
    };
    // Pre-fill from resolved metadata so the project has a real name immediately.
    if let Some(m) = &body.meta {
        let pick = |keys: &[&str]| -> String {
            for k in keys {
                if let Some(s) = m.get(*k).and_then(|v| v.as_str()) {
                    if !s.trim().is_empty() {
                        return s.to_string();
                    }
                }
            }
            String::new()
        };
        meta.title = pick(&["track", "title"]);
        meta.artist = pick(&["artist", "album_artist", "uploader", "channel"]);
        meta.duration_ms = m.get("duration").and_then(|d| d.as_f64()).map(|s| (s * 1000.0) as u64);
    }
    storage::save_meta(&dir, &meta)?;

    let job_id = ingest::enqueue_ingest(&state, &id, json!({ "source": "url", "url": url, "meta": body.meta })).await;
    Ok(Json(json!({ "project": meta, "job_id": job_id })))
}

pub async fn update_meta(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<serde_json::Value>,
) -> ApiResult<Json<serde_json::Value>> {
    let dir = project_dir(&state, &id)?;
    let mut meta = storage::load_meta(&dir)?;
    if let Some(obj) = patch.as_object() {
        for (k, v) in obj {
            match k.as_str() {
                "title" => meta.title = v.as_str().unwrap_or_default().into(),
                "artist" => meta.artist = v.as_str().unwrap_or_default().into(),
                "karaoke_theme" => meta.karaoke_theme = Some(v.clone()),
                "record_on_start" => meta.record_on_start = v.as_bool().unwrap_or(false),
                _ => {}
            }
        }
    }
    storage::save_meta(&dir, &meta)?;
    Ok(Json(json!({ "project": meta })))
}

pub async fn get_file(
    State(state): State<AppState>,
    Path(params): Path<std::collections::HashMap<String, String>>,
) -> ApiResult<Response> {
    let id = params.get("id").ok_or(ApiError::NotFound)?;
    let rest = params.get("path").ok_or(ApiError::NotFound)?;
    let dir = project_dir(&state, id)?;
    let path = dir.join(rest);
    // Prevent traversal outside the project dir.
    let canon = path.canonicalize().map_err(|_| ApiError::NotFound)?;
    if !canon.starts_with(dir.canonicalize()?) {
        return Err(ApiError::NotFound);
    }
    if !canon.is_file() {
        return Err(ApiError::NotFound);
    }
    let mime = mime_guess::from_path(&canon).first_or_octet_stream();
    let bytes = tokio::fs::read(&canon).await?;
    Ok((
        [(axum::http::header::CONTENT_TYPE, mime.to_string())],
        bytes,
    )
        .into_response())
}
