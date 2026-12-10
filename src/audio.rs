use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::Deserialize;

use crate::error::{ApiError, ApiResult};

#[derive(Clone, Debug, Default)]
pub struct ProbeInfo {
    pub duration_ms: Option<u64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub title: Option<String>,
    pub artist: Option<String>,
}

#[derive(Deserialize)]
struct FfprobeOut {
    format: Option<FfprobeFormat>,
    streams: Option<Vec<FfprobeStream>>,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
    #[serde(default)]
    tags: Option<std::collections::HashMap<String, String>>,
}

#[derive(Deserialize)]
struct FfprobeStream {
    codec_type: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u32>,
}

const FFMPEG: &str = "ffmpeg";
const FFPROBE: &str = "ffprobe";


pub async fn probe(path: &Path) -> ApiResult<ProbeInfo> {
    let out = tokio::process::Command::new(FFPROBE)
        .args([
            "-v", "quiet",
            "-print_format", "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| ApiError::BadRequest(format!("ffprobe failed to run: {e}")))?;

    if !out.status.success() {
        return Err(ApiError::BadRequest(format!(
            "ffprobe error: {}",
            String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>()
        )));
    }

    let parsed: FfprobeOut = serde_json::from_slice(&out.stdout)?;
    let mut info = ProbeInfo::default();

    if let Some(fmt) = &parsed.format {
        info.duration_ms = fmt.duration.as_deref().and_then(|d| d.parse::<f64>().ok()).map(|s| (s * 1000.0) as u64);
        if let Some(tags) = &fmt.tags {
            info.title = tags.get("title").cloned();
            info.artist = tags
                .get("artist")
                .or_else(|| tags.get("album_artist"))
                .cloned();
        }
    }

    if let Some(streams) = &parsed.streams {
        if let Some(audio) = streams.iter().find(|s| s.codec_type.as_deref() == Some("audio")) {
            info.sample_rate = audio.sample_rate.as_deref().and_then(|s| s.parse().ok());
            info.channels = audio.channels;
        }
    }
    Ok(info)
}

/// Extract a normalized working copy: 48 kHz stereo 16-bit PCM wav.
pub async fn extract_working(input: &Path, output: &Path) -> ApiResult<()> {
    let status = tokio::process::Command::new(FFMPEG)
        .args([
            "-y", "-hide_banner", "-loglevel", "error",
            "-i",
        ])
        .arg(input)
        .args([
            "-vn",
            "-ar", "48000",
            "-ac", "2",
            "-c:a", "pcm_s16le",
        ])
        .arg(output)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .await
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("ffmpeg spawn failed: {e}")))?;

    if !status.success() {
        return Err(ApiError::BadRequest("ffmpeg extraction failed".into()));
    }
    Ok(())
}

/// Convert any audio file to wav (used for takes/mixes preview).
pub async fn to_wav(input: &Path, output: &Path) -> ApiResult<()> {
    extract_working(input, output).await
}

pub fn stem_path(project_dir: &Path, name: &str) -> PathBuf {
    project_dir.join("stems").join(format!("{name}.wav"))
}
