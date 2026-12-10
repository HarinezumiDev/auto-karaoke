use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::error::{ApiError, ApiResult};
use crate::lyrics::providers::{self, Word};
use crate::state::AppState;
use crate::storage::{self};

/// GET /api/lyrics/providers
pub async fn providers_list() -> Json<serde_json::Value> {
    Json(json!({ "providers": providers::PROVIDERS }))
}

#[derive(Debug, Deserialize)]
pub struct LookupBody {
    pub artist: String,
    pub title: String,
}

/// POST /api/lyrics/lookup — {artist, title} → timed-lyrics candidates.
pub async fn lookup(
    State(state): State<AppState>,
    Json(body): Json<LookupBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let artist = body.artist.trim().to_string();
    let title = body.title.trim().to_string();
    if title.is_empty() {
        return Err(ApiError::BadRequest("title required".into()));
    }
    let results = providers::lookup(&state, &artist, &title).await?;
    Ok(Json(json!({ "results": results })))
}

#[derive(Debug, Deserialize)]
pub struct SaveLyricsBody {
    pub provider: String,
    pub words: Vec<Word>,
}

/// POST /api/projects/{id}/lyrics — save chosen timed lyrics to the project.
pub async fn save(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SaveLyricsBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let dir = state.project_dir(&id);
    if !dir.is_dir() {
        return Err(ApiError::NotFound);
    }
    if body.words.is_empty() {
        return Err(ApiError::BadRequest("empty lyrics".into()));
    }
    let payload = json!({
        "provider": body.provider,
        "words": body.words,
    });
    tokio::fs::write(
        dir.join("lyrics.json"),
        serde_json::to_string(&payload)?,
    )
    .await?;
    // Also write a plain .lrc for compatibility/export.
    let lrc = words_to_lrc(&body.words);
    let _ = tokio::fs::write(dir.join("lyrics.lrc"), lrc).await;

    let mut meta = storage::load_meta(&dir)?;
    meta.lyrics_file = Some("lyrics.json".into());
    storage::save_meta(&dir, &meta)?;
    Ok(Json(json!({ "ok": true, "words": body.words.len() })))
}

/// DELETE /api/projects/{id}/lyrics
pub async fn remove(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let dir = state.project_dir(&id);
    if !dir.is_dir() {
        return Err(ApiError::NotFound);
    }
    let _ = tokio::fs::remove_file(dir.join("lyrics.json")).await;
    let _ = tokio::fs::remove_file(dir.join("lyrics.lrc")).await;
    if let Ok(mut meta) = storage::load_meta(&dir) {
        meta.lyrics_file = None;
        let _ = storage::save_meta(&dir, &meta);
    }
    Ok(Json(json!({ "ok": true })))
}

/// Convert word list back to plain LRC (line granularity).
fn words_to_lrc(words: &[Word]) -> String {
    let mut out = String::new();
    let mut cur_line: Vec<&Word> = Vec::new();
    let mut last_end = -1.0f64;
    let mut lines: Vec<(f64, String)> = Vec::new();
    for w in words {
        if w.start - last_end > 0.8 && !cur_line.is_empty() {
            let start = cur_line[0].start;
            let text = cur_line.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            lines.push((start, text));
            cur_line.clear();
        }
        cur_line.push(w);
        last_end = w.end;
    }
    if !cur_line.is_empty() {
        let start = cur_line[0].start;
        let text = cur_line.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        lines.push((start, text));
    }
    for (start, text) in lines {
        let total_cs = (start * 100.0).round() as u64;
        let m = total_cs / 6000;
        let s = (total_cs / 100) % 60;
        let cs = total_cs % 100;
        out.push_str(&format!("[{m:02}:{s:02}.{cs:02}]{text}\n"));
    }
    out
}
