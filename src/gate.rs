use axum::extract::{Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::Response;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Request extension marking an authenticated admin (bearer token or session).
#[derive(Clone, Copy)]
pub struct AdminSession;

fn bearer_token(req: &Request) -> Option<String> {
    req.headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.to_string())
}

fn session_id(req: &Request) -> Option<String> {
    if let Some(v) = req
        .headers()
        .get("x-ak-session")
        .and_then(|v| v.to_str().ok())
    {
        return Some(v.to_string());
    }
    req.uri().query().and_then(|q| {
        q.split('&').find_map(|p| p.strip_prefix("session=")).map(|s| s.to_string())
    })
}

/// Resolve admin status (bearer token or session) into the AdminSession
/// extension. Public access is always allowed — mutating routes are governed
/// by feature_gate / library_gate, admin-only routes by admin_gate.
pub async fn auth_gate(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> ApiResult<Response> {
    // NOTE: this router is nested under /api, so paths here are stripped.
    let configured = state.config.auth_token.as_deref();

    // 1) Bearer token == admin credential.
    if let (Some(expected), Some(given)) = (configured, bearer_token(&req)) {
        if given == expected {
            req.extensions_mut().insert(AdminSession);
            return Ok(next.run(req).await);
        }
    }
    // Also accept the raw token via x-ak-token (frontend fetches).
    if let (Some(expected), Some(given)) = (
        configured,
        req.headers()
            .get("x-ak-token")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string()),
    ) {
        if given == expected {
            req.extensions_mut().insert(AdminSession);
            return Ok(next.run(req).await);
        }
    }
    // ?token= for SSE / media elements.
    if let Some(expected) = configured {
        let query_ok = req.uri().query().is_some_and(|q| {
            q.split('&').any(|p| p == format!("token={expected}"))
        });
        if query_ok {
            req.extensions_mut().insert(AdminSession);
            return Ok(next.run(req).await);
        }
    }

    // 2) Admin session.
    if let Some(sid) = session_id(&req) {
        if state.validate_session(&sid).await {
            req.extensions_mut().insert(AdminSession);
            return Ok(next.run(req).await);
        }
    }

    // 3) No valid credentials -> regular public user.
    Ok(next.run(req).await)
}

fn is_admin(req: &Request) -> bool {
    req.extensions().get::<AdminSession>().is_some()
}

/// Enforce [features] flags. Admin sessions bypass all feature flags.
pub async fn feature_gate(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> ApiResult<Response> {
    if is_admin(&req) {
        return Ok(next.run(req).await);
    }
    let f = &state.config.features;
    let method = req.method().clone();
    let path = req.uri().path().to_string();

    // Auth endpoints must stay reachable even in read-only mode.
    if path == "/auth/login" || path == "/auth/logout" {
        return Ok(next.run(req).await);
    }
    // Reads and edits of your own projects (meta, theme, lyrics pick, take
    // delete, project delete) are always allowed — feature flags only gate
    // the heavy/content-creating routes below. library_gate still protects
    // shared library projects.
    if method == Method::GET || method == Method::HEAD || method == Method::OPTIONS {
        return Ok(next.run(req).await);
    }

    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let last = segs.last().copied().unwrap_or("");
    let project_sub = segs.len() >= 3 && segs[0] == "projects";

    let (blocked, what) = if path == "/lyrics/lookup" {
        (!f.allow_auto_lyrics, "auto lyrics are disabled")
    } else if path == "/resolve-url" || path == "/projects/from-url" {
        (!f.allow_youtube, "youtube ingest is disabled")
    } else if project_sub && last == "separate" {
        (!f.allow_separation, "separation is disabled")
    } else if project_sub && last == "transcribe" {
        (!f.allow_transcription, "transcription is disabled")
    } else if path == "/projects/upload"
        || (path == "/projects" && method == Method::POST)
        || (project_sub && method == Method::POST && (last == "takes" || last == "mix" || last == "mixes"))
    {
        (!f.allow_uploads, "uploads are disabled")
    } else {
        (false, "")
    };
    if blocked {
        return Err(ApiError::Forbidden(what.into()));
    }
    Ok(next.run(req).await)
}

/// Library projects are read-only for regular users. Admin sessions bypass.
pub async fn library_gate(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> ApiResult<Response> {
    if is_admin(&req) {
        return Ok(next.run(req).await);
    }
    let method = req.method();
    if *method == Method::GET || *method == Method::HEAD || *method == Method::OPTIONS {
        return Ok(next.run(req).await);
    }
    // Nested under /api: paths look like /projects/{id}/...
    let mut segs = req.uri().path().trim_start_matches('/').split('/');
    if segs.next() == Some("projects") {
        if let Some(id) = segs.next() {
            // Export only reads the project dir (packs to tmp/) — it does not
            // modify the library, so it isn't a library write.
            if segs.next() == Some("export") {
                return Ok(next.run(req).await);
            }
            if let Some(dir) = state.resolve_project_dir(id) {
                if state.is_library_dir(&dir) {
                    return Err(ApiError::Forbidden(
                        "project is in the read-only library".into(),
                    ));
                }
            }
        }
    }
    Ok(next.run(req).await)
}

/// Require an admin session (or the admin bearer token) — for /admin/* routes.
pub async fn admin_gate(req: Request, next: Next) -> ApiResult<Response> {
    if is_admin(&req) {
        Ok(next.run(req).await)
    } else {
        Err(ApiError::Unauthorized)
    }
}
