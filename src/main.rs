mod api;
mod archive;
mod audio;
mod config;
mod error;
mod gate;
mod ingest;
mod jobs;
mod lyrics;
mod python_env;
mod separation;
mod server;
mod state;
mod storage;
mod subtitles;
mod tools;

use anyhow::Result;
use config::Config;
use state::AppState;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    // Load .env (if present) before reading config/env overrides.
    dotenvy::dotenv().ok();

    let config = Config::load()?;
    config.ensure_dirs()?;

    // Report tool availability to the journal/console, not the UI.
    {
        let tools = [
            ("ffmpeg", which::which("ffmpeg").is_ok()),
            ("ffprobe", which::which("ffprobe").is_ok()),
            ("python3", which::which("python3").is_ok()),
            ("yt-dlp", tools::ytdlp_available(&config)),
        ];
        for (name, ok) in tools {
            if ok {
                tracing::info!("tool {name}: ok");
            } else {
                tracing::warn!("tool {name}: MISSING");
            }
        }
    }

    let state = AppState::new(config.clone()).await?;
    // Pre-fetch the bundled yt-dlp binary in the background.
    {
        let st = state.clone();
        tokio::spawn(async move {
            match tools::ensure_ytdlp(&st).await {
                Ok(p) => tracing::info!("yt-dlp ready: {}", p.display()),
                Err(e) => tracing::warn!("yt-dlp ensure failed: {e}"),
            }
        });
    }
    let app = server::router(state);

    let addr = format!("{}:{}", config.host, config.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("auto-karaoke listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}
