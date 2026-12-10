use axum::extract::State;
use axum::Json;
use serde_json::json;

use crate::error::ApiResult;
use crate::state::AppState;

fn tool_available(name: &str) -> bool {
    which::which(name).is_ok()
}

pub async fn health(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let ffmpeg = tool_available("ffmpeg");
    let ffprobe = tool_available("ffprobe");
    let yt_dlp = crate::tools::ytdlp_available(&state.config);
    let python3 = tool_available("python3");
    let _ = &state;

    Ok(Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "tools": {
            "ffmpeg": ffmpeg,
            "ffprobe": ffprobe,
            "yt_dlp": yt_dlp,
            "python3": python3,
        },
        "data_dir": state.config.data_dir,
    })))
}
