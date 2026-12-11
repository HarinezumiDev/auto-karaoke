use serde::Deserialize;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub web_dir: PathBuf,
    pub features: Features,
    pub uploads: UploadLimits,
    pub max_concurrent_jobs: usize,
    pub auth_token: Option<String>,
    pub session_ttl_secs: u64,
    pub library_dir: Option<PathBuf>,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    pub site_name: Option<String>,
    pub site_tagline: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Features {
    pub allow_uploads: bool,
    pub allow_separation: bool,
    pub allow_transcription: bool,
    pub allow_auto_lyrics: bool,
    pub allow_youtube: bool,
}

#[derive(Clone, Debug)]
pub struct UploadLimits {
    pub max_upload_mb: u64,
    pub max_archive_mb: u64,
    pub max_archive_files: u64,
    pub max_extract_mb: u64,
}

impl UploadLimits {
    /// Body limit covering the largest accepted payload.
    pub fn body_limit_bytes(&self) -> usize {
        (self.max_upload_mb.max(self.max_archive_mb) as usize) << 20
    }
}

#[derive(Debug, Default, Deserialize)]
struct FileConfig {
    #[serde(default)]
    server: ServerSection,
    #[serde(default)]
    data: DataSection,
    #[serde(default)]
    features: FeaturesSection,
    #[serde(default)]
    uploads: UploadsSection,
    #[serde(default)]
    jobs: JobsSection,
    #[serde(default)]
    auth: AuthSection,
    #[serde(default)]
    library: LibrarySection,
    #[serde(default)]
    site: SiteSection,
}

#[derive(Debug, Default, Deserialize)]
struct ServerSection {
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    port: Option<u16>,
    /// PEM certificate chain file — set together with tls_key to serve HTTPS.
    #[serde(default)]
    tls_cert: Option<PathBuf>,
    /// PEM private key file for tls_cert.
    #[serde(default)]
    tls_key: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
struct DataSection {
    #[serde(default)]
    dir: Option<PathBuf>,
    #[serde(default)]
    web_dir: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
struct FeaturesSection {
    #[serde(default = "yes")]
    allow_uploads: bool,
    #[serde(default = "yes")]
    allow_separation: bool,
    #[serde(default = "yes")]
    allow_transcription: bool,
    #[serde(default = "yes")]
    allow_auto_lyrics: bool,
    #[serde(default = "yes")]
    allow_youtube: bool,
}
impl Default for FeaturesSection {
    fn default() -> Self {
        Self {
            allow_uploads: true,
            allow_separation: true,
            allow_transcription: true,
            allow_auto_lyrics: true,
            allow_youtube: true,
        }
    }
}

#[derive(Debug, Deserialize)]
struct UploadsSection {
    #[serde(default = "mb2g")]
    max_upload_mb: u64,
    #[serde(default = "mb4g")]
    max_archive_mb: u64,
    #[serde(default)]
    max_archive_files: u64,
    #[serde(default = "mb8g")]
    max_extract_mb: u64,
}
impl Default for UploadsSection {
    fn default() -> Self {
        Self { max_upload_mb: 2048, max_archive_mb: 4096, max_archive_files: 500, max_extract_mb: 8192 }
    }
}
fn mb2g() -> u64 { 2048 }
fn mb4g() -> u64 { 4096 }
fn mb8g() -> u64 { 8192 }

#[derive(Debug, Deserialize)]
struct JobsSection {
    #[serde(default = "one")]
    max_concurrent: usize,
}
impl Default for JobsSection {
    fn default() -> Self { Self { max_concurrent: 1 } }
}
fn one() -> usize { 1 }
fn yes() -> bool { true }

#[derive(Debug, Default, Deserialize)]
struct AuthSection {
    /// Bearer token required for all /api requests when set. Empty = open access.
    #[serde(default)]
    token: Option<String>,
    /// Admin session lifetime after /auth login, in seconds.
    #[serde(default = "session_ttl")]
    session_ttl_secs: u64,
}
fn session_ttl() -> u64 { 43200 }

#[derive(Debug, Default, Deserialize)]
struct LibrarySection {
    /// Extra directory scanned for ready-made projects (read-only library).
    #[serde(default)]
    path: Option<PathBuf>,
}

/// Public site identity shown in the UI (header, titles, splash).
#[derive(Debug, Default, Deserialize)]
struct SiteSection {
    /// Display name replacing "auto-karaoke". Empty = default.
    #[serde(default)]
    name: Option<String>,
    /// Optional one-line description shown under the site name.
    #[serde(default)]
    tagline: Option<String>,
}

impl Config {
    pub fn load() -> anyhow::Result<Self> {
        let path = std::env::var("AK_CONFIG").unwrap_or_else(|_| "config.toml".into());
        let file: FileConfig = match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|e| anyhow::anyhow!("failed to parse {path}: {e}"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileConfig::default(),
            Err(e) => return Err(e.into()),
        };

        let mut cfg = Self {
            host: file.server.host.unwrap_or_else(|| "127.0.0.1".into()),
            port: file.server.port.unwrap_or(8080),
            data_dir: file.data.dir.unwrap_or_else(|| PathBuf::from("data")),
            web_dir: file.data.web_dir.unwrap_or_else(|| PathBuf::from("web")),
            features: Features {
                allow_uploads: file.features.allow_uploads,
                allow_separation: file.features.allow_separation,
                allow_transcription: file.features.allow_transcription,
                allow_auto_lyrics: file.features.allow_auto_lyrics,
                allow_youtube: file.features.allow_youtube,
            },
            uploads: UploadLimits {
                max_upload_mb: file.uploads.max_upload_mb,
                max_archive_mb: file.uploads.max_archive_mb,
                max_archive_files: file.uploads.max_archive_files.max(1),
                max_extract_mb: file.uploads.max_extract_mb,
            },
            max_concurrent_jobs: file.jobs.max_concurrent.max(1),
            auth_token: file.auth.token.filter(|t| !t.trim().is_empty()),
            session_ttl_secs: file.auth.session_ttl_secs.max(60),
            library_dir: file.library.path,
            tls_cert: file.server.tls_cert,
            tls_key: file.server.tls_key,
            site_name: file.site.name.filter(|s| !s.trim().is_empty()),
            site_tagline: file.site.tagline.filter(|s| !s.trim().is_empty()),
        };

        // Env vars override the file (secrets / quick tweaks).
        if let Ok(v) = std::env::var("AK_HOST") { cfg.host = v; }
        if let Ok(v) = std::env::var("AK_PORT") { cfg.port = v.parse()?; }
        if let Ok(v) = std::env::var("AK_DATA_DIR") { cfg.data_dir = PathBuf::from(v); }
        if let Ok(v) = std::env::var("AK_WEB_DIR") { cfg.web_dir = PathBuf::from(v); }
        if let Ok(v) = std::env::var("AK_TOKEN") { cfg.auth_token = Some(v).filter(|t| !t.is_empty()); }
        if let Ok(v) = std::env::var("AK_TLS_CERT") { cfg.tls_cert = Some(PathBuf::from(v)); }
        if let Ok(v) = std::env::var("AK_TLS_KEY") { cfg.tls_key = Some(PathBuf::from(v)); }
        if let Ok(v) = std::env::var("AK_SITE_NAME") { cfg.site_name = Some(v).filter(|s| !s.trim().is_empty()); }
        if let Ok(v) = std::env::var("AK_SITE_TAGLINE") { cfg.site_tagline = Some(v).filter(|s| !s.trim().is_empty()); }
        if let Ok(v) = std::env::var("AK_CONFIG") { let _ = v; }
        if cfg.tls_cert.is_some() != cfg.tls_key.is_some() {
            anyhow::bail!("TLS requires both server.tls_cert and server.tls_key");
        }
        Ok(cfg)
    }

    pub fn ensure_dirs(&self) -> anyhow::Result<()> {
        for dir in [
            &self.data_dir,
            &self.data_dir.join("projects"),
            &self.data_dir.join("jobs"),
            &self.data_dir.join("cache"),
            &self.data_dir.join("lyrics"),
            &self.data_dir.join("tmp"),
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
