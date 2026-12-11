use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{broadcast, Mutex, RwLock};

use crate::config::Config;
use crate::jobs::JobRecord;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub http: reqwest::Client,
    pub jobs: Arc<Mutex<HashMap<String, JobRecord>>>,
    pub job_events: broadcast::Sender<JobEvent>,
    /// Gates heavy jobs (separation/transcription) to [jobs] max_concurrent.
    pub job_permits: Arc<tokio::sync::Semaphore>,
    /// Admin sessions issued by /api/auth/login (id -> expiry).
    pub sessions: Arc<Mutex<HashMap<String, std::time::Instant>>>,
    /// Server start time, for stats uptime.
    pub started: std::time::Instant,
    projects_lock: Arc<Mutex<()>>,
    projects_cache: Arc<RwLock<HashMap<String, serde_json::Value>>>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct JobEvent {
    pub job_id: String,
    pub update: JobUpdate,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JobUpdate {
    Progress { progress: f32, stage: String },
    Done { result: serde_json::Value },
    Error { error: String },
}

impl AppState {
    pub async fn new(config: Config) -> anyhow::Result<Self> {
        std::fs::create_dir_all(config.lyrics_cache_dir())?;
        let (job_events, _) = broadcast::channel(256);
        let job_permits = Arc::new(tokio::sync::Semaphore::new(config.max_concurrent_jobs));
        Ok(Self {
            config,
            started: std::time::Instant::now(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()?,
            jobs: Arc::new(Mutex::new(HashMap::new())),
            job_events,
            job_permits,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            projects_lock: Arc::new(Mutex::new(())),
            projects_cache: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    pub fn project_dir(&self, id: &str) -> std::path::PathBuf {
        self.config.projects_dir().join(id)
    }

    /// Resolve a project id to its dir: user projects first, then the
    /// read-only library dir. Returns None when not found in either.
    pub fn resolve_project_dir(&self, id: &str) -> Option<std::path::PathBuf> {
        let own = self.config.projects_dir().join(id);
        if own.is_dir() {
            return Some(own);
        }
        if let Some(lib) = &self.config.library_dir {
            let d = lib.join(id);
            if d.is_dir() {
                return Some(d);
            }
        }
        None
    }

    /// Whether `dir` lives inside the configured library dir (read-only).
    pub fn is_library_dir(&self, dir: &std::path::Path) -> bool {
        let Some(lib) = &self.config.library_dir else {
            return false;
        };
        let lib = lib.canonicalize().unwrap_or_else(|_| lib.clone());
        dir.canonicalize()
            .map(|d| d.starts_with(&lib))
            .unwrap_or_else(|_| dir.starts_with(&lib))
    }

    /// Issue an admin session id valid for the configured TTL.
    pub async fn create_session(&self) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let ttl = std::time::Duration::from_secs(self.config.session_ttl_secs);
        self.sessions
            .lock()
            .await
            .insert(id.clone(), std::time::Instant::now() + ttl);
        id
    }

    /// Validate a session id, lazily dropping expired entries.
    pub async fn validate_session(&self, id: &str) -> bool {
        let mut sessions = self.sessions.lock().await;
        match sessions.get(id) {
            Some(exp) if *exp > std::time::Instant::now() => true,
            Some(_) => {
                sessions.remove(id);
                false
            }
            None => false,
        }
    }

    pub async fn drop_session(&self, id: &str) {
        self.sessions.lock().await.remove(id);
    }

    pub async fn with_projects_lock<R>(
        &self,
        f: impl std::future::Future<Output = R>,
    ) -> R {
        let _guard = self.projects_lock.lock().await;
        f.await
    }

    pub async fn projects_cache_get(&self, id: &str) -> Option<serde_json::Value> {
        self.projects_cache.read().await.get(id).cloned()
    }

    pub async fn projects_cache_put(&self, id: String, meta: serde_json::Value) {
        self.projects_cache.write().await.insert(id, meta);
    }

    pub async fn projects_cache_remove(&self, id: &str) {
        self.projects_cache.write().await.remove(id);
    }
}
