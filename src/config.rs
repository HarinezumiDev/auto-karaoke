use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub web_dir: PathBuf,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Self {
            host: std::env::var("AK_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
            port: std::env::var("AK_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(8080),
            data_dir: std::env::var("AK_DATA_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("data")),
            web_dir: std::env::var("AK_WEB_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("web")),
        })
    }

    pub fn ensure_dirs(&self) -> anyhow::Result<()> {
        for dir in [
            &self.data_dir,
            &self.data_dir.join("projects"),
            &self.data_dir.join("jobs"),
            &self.data_dir.join("cache"),
            &self.data_dir.join("lyrics"),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn projects_dir(&self) -> PathBuf {
        self.data_dir.join("projects")
    }

    pub fn jobs_dir(&self) -> PathBuf {
        self.data_dir.join("jobs")
    }

    pub fn venv_dir(&self) -> PathBuf {
        self.data_dir.join("venv")
    }

    pub fn lyrics_cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache").join("lyrics")
    }

    /// Local .lrc files ("Artist - Title.lrc"), like w-lyrics local provider.
    pub fn lyrics_dir(&self) -> PathBuf {
        self.data_dir.join("lyrics")
    }
}
