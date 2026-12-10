use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Done,
    Error,
}

#[derive(Clone, Debug)]
pub struct JobRecord {
    pub id: String,
    pub kind: String,
    pub status: JobStatus,
    pub progress: f32,
    pub stage: String,
    pub project_id: Option<String>,
    pub params: serde_json::Value,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    pub log_path: PathBuf,
    pub created_at: i64,
    /// Serializes mutations to this record.
    pub lock: Arc<Mutex<()>>,
}

impl JobRecord {
    pub fn new(
        id: String,
        kind: String,
        project_id: Option<String>,
        params: serde_json::Value,
        log_path: PathBuf,
    ) -> Self {
        Self {
            id,
            kind,
            status: JobStatus::Queued,
            progress: 0.0,
            stage: "queued".into(),
            project_id,
            params,
            result: None,
            error: None,
            log_path,
            created_at: now_unix(),
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn snapshot(&self) -> JobSnapshot {
        JobSnapshot {
            id: self.id.clone(),
            kind: self.kind.clone(),
            status: self.status.clone(),
            progress: self.progress,
            stage: self.stage.clone(),
            project_id: self.project_id.clone(),
            result: self.result.clone(),
            error: self.error.clone(),
            created_at: self.created_at,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct JobSnapshot {
    pub id: String,
    pub kind: String,
    pub status: JobStatus,
    pub progress: f32,
    pub stage: String,
    pub project_id: Option<String>,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    pub created_at: i64,
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
