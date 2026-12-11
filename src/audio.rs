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

/// Extract embedded cover art (attached picture stream) as PNG. Best-effort:
/// silently does nothing when the input has no cover.
pub async fn extract_cover(input: &Path, output: &Path) {
    let _ = tokio::process::Command::new(FFMPEG)
        .args([
            "-y", "-hide_banner", "-loglevel", "error",
            "-i",
        ])
        .arg(input)
        .args([
            "-map", "0:v:0",
            "-frames:v", "1",
            "-c:v", "png",
        ])
        .arg(output)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

/// Dominant accent color of an image as `#rrggbb`. ffmpeg downscales to 8x8
/// RGB; vivid pixels are averaged preferentially (same heuristic as the UI).
pub async fn image_accent(img: &Path) -> Option<String> {
    let out = tokio::process::Command::new(FFMPEG)
        .args(["-v", "error", "-i"])
        .arg(img)
        .args(["-vf", "scale=8:8", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let px = &out.stdout;
    if px.len() < 64 * 3 {
        return None;
    }
    let (mut r, mut g, mut b, mut n) = (0f64, 0f64, 0f64, 0f64);
    let (mut vr, mut vg, mut vb, mut vn) = (0f64, 0f64, 0f64, 0f64);
    for c in px.chunks_exact(3) {
        let (rr, gg, bb) =
            (c[0] as f64 / 255.0, c[1] as f64 / 255.0, c[2] as f64 / 255.0);
        r += rr;
        g += gg;
        b += bb;
        n += 1.0;
        let mx = rr.max(gg).max(bb);
        let mn = rr.min(gg).min(bb);
        if mx > 0.35 && (mx - mn) / mx > 0.35 {
            vr += rr;
            vg += gg;
            vb += bb;
            vn += 1.0;
        }
    }
    let use_v = vn > 80.0;
    let (rr, gg, bb) = if use_v {
        (vr / vn, vg / vn, vb / vn)
    } else {
        (r / n, g / n, b / n)
    };
    let (h, s, _l) = rgb_to_hsl(rr, gg, bb);
    Some(hsl_to_hex(h, s.clamp(0.6, 0.85), 0.55))
}

fn rgb_to_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let l = (mx + mn) / 2.0;
    if mx == mn {
        return (0.0, 0.0, l);
    }
    let d = mx - mn;
    let s = if l > 0.5 { d / (2.0 - mx - mn) } else { d / (mx + mn) };
    let h = if mx == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if mx == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn hsl_to_hex(h: f64, s: f64, l: f64) -> String {
    let h = h.rem_euclid(360.0) / 360.0;
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |t: f64| {
        let t = (t + 1.0).rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let to = |x: f64| format!("{:02x}", (x * 255.0).round() as u32);
    format!("#{}{}{}", to(f(h + 1.0 / 3.0)), to(f(h)), to(f(h - 1.0 / 3.0)))
}

/// Convert any audio file to wav (used for takes/mixes preview).
pub async fn to_wav(input: &Path, output: &Path) -> ApiResult<()> {
    extract_working(input, output).await
}

pub fn stem_path(project_dir: &Path, name: &str) -> PathBuf {
    project_dir.join("stems").join(format!("{name}.wav"))
}
