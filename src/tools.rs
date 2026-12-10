use std::path::PathBuf;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Bundled yt-dlp binary inside data/bin (downloaded on first use / at startup).
pub fn ytdlp_path(config: &crate::config::Config) -> PathBuf {
    let name = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" };
    config.data_dir.join("bin").join(name)
}

/// True if a usable yt-dlp exists (bundled or on PATH).
pub fn ytdlp_available(config: &crate::config::Config) -> bool {
    ytdlp_path(config).exists() || which::which("yt-dlp").is_ok()
}


static ENSURED: tokio::sync::OnceCell<PathBuf> = tokio::sync::OnceCell::const_new();

/// Ensure the bundled yt-dlp binary exists in data/bin; returns its path.
/// Falls back to PATH yt-dlp if the download fails but one is installed.
pub async fn ensure_ytdlp(state: &AppState) -> ApiResult<PathBuf> {
    ENSURED
        .get_or_try_init(|| async {
            let config = &state.config;
            let dest = ytdlp_path(config);
            if dest.exists() {
                return Ok(dest.clone());
            }
            let url = if cfg!(windows) {
                "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe"
            } else {
                "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp"
            };
            let bin_dir = config.data_dir.join("bin");
            tokio::fs::create_dir_all(&bin_dir).await?;
            let tmp = bin_dir.join("yt-dlp.download");
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(300))
                .build()
                .map_err(|e| ApiError::Internal(anyhow::anyhow!("http client: {e}")))?;
            let mut resp = match client.get(url).send().await {
                Ok(r) => r,
                Err(e) => {
                    if which::which("yt-dlp").is_ok() {
                        return Ok(PathBuf::from("yt-dlp"));
                    }
                    return Err(ApiError::Internal(anyhow::anyhow!("yt-dlp download failed: {e}")));
                }
            };
            if !resp.status().is_success() {
                if which::which("yt-dlp").is_ok() {
                    return Ok(PathBuf::from("yt-dlp"));
                }
                return Err(ApiError::Internal(anyhow::anyhow!(
                    "yt-dlp download HTTP {}",
                    resp.status()
                )));
            }
            {
                use tokio::io::AsyncWriteExt;
                let mut f = tokio::fs::File::create(&tmp).await?;
                while let Some(chunk) = resp.chunk().await.map_err(|e| {
                    ApiError::Internal(anyhow::anyhow!("yt-dlp download read: {e}"))
                })? {
                    f.write_all(&chunk).await?;
                }
                f.flush().await?;
            }
            tokio::fs::rename(&tmp, &dest).await?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = tokio::fs::metadata(&dest).await?.permissions();
                perms.set_mode(0o755);
                tokio::fs::set_permissions(&dest, perms).await?;
            }
            // sanity check
            let ok = tokio::process::Command::new(&dest)
                .arg("--version")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .await
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                let _ = tokio::fs::remove_file(&dest).await;
                // Last resort: a system yt-dlp, if any.
                if which::which("yt-dlp").is_ok() {
                    return Ok(PathBuf::from("yt-dlp"));
                }
                return Err(ApiError::Internal(anyhow::anyhow!(
                    "downloaded yt-dlp failed --version check"
                )));
            }
            Ok(dest)
        })
        .await
        .cloned()
}
