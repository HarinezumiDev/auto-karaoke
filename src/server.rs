use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use axum::Router;
use tower_http::cors::CorsLayer;
use tower_http::services::ServeDir;
use tower_http::trace::TraceLayer;

use crate::api;
use crate::state::AppState;

pub fn router(state: AppState) -> Router {
    let api_routes = Router::new()
        .route("/health", get(api::health::health))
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
        .route("/lyrics/providers", get(api::lyrics::providers_list))
        .route("/lyrics/lookup", post(api::lyrics::lookup))
        .route("/projects/{id}/lyrics", post(api::lyrics::save).delete(api::lyrics::remove))
        .route("/projects/{id}/transcribe", post(api::subtitles::transcribe))
        .route("/projects/{id}/subtitles", get(api::subtitles::export))
        .route("/projects/{id}/subtitles/as-lyrics", post(api::subtitles::as_lyrics))
        // uploads can be large (audio files / takes)
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024 * 1024))
        .with_state(state.clone());

    let web_dir = state.config.web_dir.clone();
    Router::new()
        .nest("/api", api_routes)
        .fallback_service(ServeDir::new(&web_dir))
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
}
