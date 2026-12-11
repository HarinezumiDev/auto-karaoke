use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::error::{ApiError, ApiResult};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectMeta {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub original_file: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub sample_rate: Option<u32>,
    #[serde(default)]
    pub channels: Option<u32>,
    #[serde(default)]
    pub created_at: i64,
    /// Relative paths inside project dir, populated as pipeline progresses.
    #[serde(default)]
    pub working_audio: Option<String>,
    #[serde(default)]
    pub stems_dir: Option<String>,
    #[serde(default)]
    pub instrumental: Option<String>,
    #[serde(default)]
    pub vocals: Option<String>,
    #[serde(default)]
    pub lyrics_file: Option<String>,
    #[serde(default)]
    pub subtitles_file: Option<String>,
    #[serde(default)]
    pub takes: Vec<TakeMeta>,
    #[serde(default)]
    pub mixes: Vec<MixMeta>,
    /// Karaoke appearance: {"accent": "#ff2b2b", "speakers": {"SPEAKER_00": "#..."}}
    #[serde(default)]
    pub karaoke_theme: Option<serde_json::Value>,
    /// Whether the performance screen should auto-record.
    #[serde(default)]
    pub record_on_start: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TakeMeta {
    pub id: String,
    pub file: String,
    pub created_at: i64,
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MixMeta {
    pub id: String,
    pub file: String,
    pub take_id: String,
    pub created_at: i64,
}

pub fn meta_path(project_dir: &Path) -> std::path::PathBuf {
    project_dir.join("project.json")
}

pub fn load_meta(project_dir: &Path) -> ApiResult<ProjectMeta> {
    let path = meta_path(project_dir);
    let data = std::fs::read_to_string(&path)
        .map_err(|_| ApiError::NotFound)?;
    let mut meta: ProjectMeta = serde_json::from_str(&data)?;
    // The directory name is the canonical project id. An archive-provided
    // project.json can carry a foreign id (e.g. left behind by a failed
    // ingest); normalize so lookups by dir name always resolve.
    if let Some(name) = project_dir.file_name() {
        meta.id = name.to_string_lossy().into_owned();
    }
    Ok(meta)
}

pub fn save_meta(project_dir: &Path, meta: &ProjectMeta) -> ApiResult<()> {
    let data = serde_json::to_string_pretty(meta)?;
    std::fs::write(meta_path(project_dir), data)?;
    Ok(())
}
