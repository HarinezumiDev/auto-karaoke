use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{header, HeaderValue};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{get, get_service, post};
use axum::Router;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::api;
use crate::gate;
use crate::state::AppState;

/// Revalidate static assets on every load so JS/HTML changes are picked up.
async fn no_cache_static(req: Request, next: Next) -> Response {
    let is_api = req.uri().path().starts_with("/api");
    let mut res = next.run(req).await;
    if !is_api {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    res
}

pub fn router(state: AppState) -> Router {
    let body_limit = state.config.uploads.body_limit_bytes();
    let api_routes = Router::new()
        .route("/health", get(api::health::health))
        .route("/auth/login", post(api::admin::login))
        .route("/auth/logout", post(api::admin::logout))
        .route(
            "/stats",
            get(api::admin::stats).layer(middleware::from_fn(gate::admin_gate)),
        )
        .route("/projects", get(api::projects::list).post(api::projects::create))
        .route("/projects/upload", post(api::projects::upload))
        .route("/projects/from-url", post(api::projects::from_url))
        .route("/resolve-url", post(api::projects::resolve_url))
        .route(
            "/projects/{id}",
            get(api::projects::get_one)
                .patch(api::projects::update_meta)
                .delete(api::projects::delete),
        )
        .route("/projects/{id}/files/{*path}", get(api::projects::get_file))
        .route(
            "/projects/{id}/export",
            get(api::projects::export_download).post(api::projects::export),
        )
        .route(
            "/jobs",
            get(api::jobs::list),
        )
        .route("/jobs/events", get(api::jobs::events))
        .route(
            "/jobs/{id}",
            get(api::jobs::get_one).delete(api::jobs::delete),
        )
        .route("/separation/capabilities", get(api::separation::capabilities))
        .route("/projects/{id}/separate", post(api::separation::separate))
        .route("/projects/{id}/takes", post(api::takes::upload_take))
        .route(
            "/projects/{id}/takes/{take_id}",
            axum::routing::delete(api::takes::delete_take),
        )
        .route("/projects/{id}/mix", post(api::takes::mix))
        .route("/projects/{id}/mixes", post(api::takes::upload_mix))
        .route("/lyrics/providers", get(api::lyrics::providers_list))
        .route("/lyrics/lookup", post(api::lyrics::lookup))
        .route("/projects/{id}/lyrics", post(api::lyrics::save).delete(api::lyrics::remove))
        .route("/projects/{id}/transcribe", post(api::subtitles::transcribe))
        .route("/projects/{id}/subtitles", get(api::subtitles::export))
        .route("/projects/{id}/subtitles/as-lyrics", post(api::subtitles::as_lyrics))
        // uploads can be large (audio files / takes / archives)
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(middleware::from_fn_with_state(state.clone(), gate::library_gate))
        .layer(middleware::from_fn_with_state(state.clone(), gate::feature_gate))
        .layer(middleware::from_fn_with_state(state.clone(), gate::auth_gate))
        .with_state(state.clone());

    let web_dir = state.config.web_dir.clone();
    Router::new()
        .route("/auth", get_service(ServeFile::new(web_dir.join("auth.html"))))
        .route("/dashboard", get_service(ServeFile::new(web_dir.join("dashboard.html"))))
        .route("/library", get_service(ServeFile::new(web_dir.join("library.html"))))
        .route("/project", get_service(ServeFile::new(web_dir.join("project.html"))))
        .nest("/api", api_routes)
        .fallback_service(ServeDir::new(&web_dir))
        .layer(middleware::from_fn(no_cache_static))
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
}
