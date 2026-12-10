use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::error::{ApiError, ApiResult};
use crate::python_env;
use crate::separation;
use crate::state::AppState;

/// GET /api/separation/capabilities
pub async fn capabilities(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let mut caps = python_env::probe_capabilities(&state).await;
    caps["qualities"] = json!([
        { "id": "fast", "label": "Fast", "arch": "NEURAL", "models": ["MDX23C_D1581.ckpt"], "hint": "lightest" },
        { "id": "balanced", "label": "Balanced", "arch": "NEURAL", "models": ["MDX23C-8KFFT-InstVoc_HQ.ckpt"], "hint": "≈ minutes" },
        { "id": "high", "label": "High", "arch": "NEURAL", "models": ["model_bs_roformer_ep_317_sdr_12.9755.ckpt"], "hint": "best single model" },
        { "id": "maximum", "label": "Maximum", "arch": "2× NEURAL", "models": ["model_bs_roformer_ep_317_sdr_12.9755.ckpt", "MDX23C-8KFFT-InstVoc_HQ.ckpt"], "hint": "ensemble, slowest" },
    ]);
    Ok(Json(caps))
}

#[derive(Debug, Deserialize)]
pub struct SeparateBody {
    pub quality: String,
}

/// POST /api/projects/{id}/separate — {quality}
pub async fn separate(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SeparateBody>,
) -> ApiResult<Json<serde_json::Value>> {
    // validate project exists
    let dir = state.project_dir(&id);
    if !dir.is_dir() {
        return Err(ApiError::NotFound);
    }
    let job_id = separation::enqueue_separation(&state, &id, &body.quality).await?;
    Ok(Json(json!({ "job_id": job_id })))
}
