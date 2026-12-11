use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::Json;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};
use crate::jobs::{JobRecord, JobStatus};
use crate::state::{AppState, JobEvent};

pub async fn list(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let jobs = state.jobs.lock().await;
    let list: Vec<_> = jobs.values().map(|j| j.snapshot()).collect();
    Ok(Json(json!({ "jobs": list })))
}

pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let jobs = state.jobs.lock().await;
    let job = jobs.get(&id).ok_or(ApiError::NotFound)?;
    Ok(Json(json!({ "job": job.snapshot() })))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let mut jobs = state.jobs.lock().await;
    jobs.remove(&id).ok_or(ApiError::NotFound)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    /// Only events for this job id.
    pub job_id: Option<String>,
}

/// SSE stream of job progress events.
pub async fn events(
    State(state): State<AppState>,
    Query(q): Query<EventsQuery>,
) -> axum::response::Response {
    let rx = state.job_events.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(move |res| {
        let job_id = q.job_id.clone();
        async move {
            match res {
                Ok(ev) => {
                    if let Some(filter) = &job_id {
                        if ev.job_id != *filter {
                            return None;
                        }
                    }
                    let data = serde_json::to_string(&ev).unwrap_or_default();
                    Some(Ok::<_, Infallible>(Event::default().event("job").data(data)))
                }
                Err(_) => None,
            }
        }
    });
    let mut res = Sse::new(stream).keep_alive(KeepAlive::default()).into_response();
    // Reverse proxies (nginx etc.) buffer SSE by default, which delays every
    // progress event until the stream ends — tell them not to.
    let h = res.headers_mut();
    h.insert("x-accel-buffering", axum::http::HeaderValue::from_static("no"));
    h.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    res
}

/// Update progress/stage of a running job and broadcast an event.
pub async fn update_job(state: &AppState, id: &str, progress: f32, stage: &str) {
    {
        let mut jobs = state.jobs.lock().await;
        if let Some(job) = jobs.get_mut(id) {
            let _g = job.lock.lock().await;
            job.status = JobStatus::Running;
            job.progress = progress.clamp(0.0, 1.0);
            job.stage = stage.to_string();
        }
    }
    let _ = state.job_events.send(JobEvent {
        job_id: id.to_string(),
        update: crate::state::JobUpdate::Progress {
            progress: progress.clamp(0.0, 1.0),
            stage: stage.to_string(),
        },
    });
}

/// Create a job record and return its id. Actual work is spawned by the caller.
pub async fn create_job(
    state: &AppState,
    kind: &str,
    project_id: Option<String>,
    params: serde_json::Value,
) -> String {
    let id = Uuid::new_v4().to_string();
    let log_path = state
        .config
        .jobs_dir()
        .join(format!("{id}.log"));
    let record = JobRecord::new(id.clone(), kind.into(), project_id, params, log_path);
    state.jobs.lock().await.insert(id.clone(), record);
    id
}

/// Mark a job running/done/error and broadcast an event.
pub async fn finish_job(state: &AppState, id: &str, status: JobStatus, result: Option<serde_json::Value>, error: Option<String>) {
    let mut jobs = state.jobs.lock().await;
    if let Some(job) = jobs.get_mut(id) {
        let _g = job.lock.lock().await;
        job.status = status.clone();
        job.result = result.clone();
        job.error = error.clone();
        job.progress = if status == JobStatus::Done { 1.0 } else { job.progress };
        if status == JobStatus::Done {
            job.stage = "done".into();
        } else if status == JobStatus::Error {
            job.stage = "error".into();
        }
        let _ = state.job_events.send(JobEvent {
            job_id: id.to_string(),
            update: match status {
                JobStatus::Done => crate::state::JobUpdate::Done {
                    result: result.unwrap_or(serde_json::Value::Null),
                },
                JobStatus::Error => crate::state::JobUpdate::Error {
                    error: error.unwrap_or_else(|| "unknown".into()),
                },
                _ => crate::state::JobUpdate::Progress {
                    progress: job.progress,
                    stage: job.stage.clone(),
                },
            },
        });
    }
}
