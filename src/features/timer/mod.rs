//! Writing timer (sidebar widget and API). Stub: replace the handlers, keep the routes.

use axum::routing::{get, post};
use axum::Router;

use crate::app::AppState;
use crate::core::auth::Viewer;
use crate::core::error::ApiError;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/timer", get(get_api_timer))
        .route("/api/timer/start", post(post_api_timer_start))
        .route("/api/timer/stop", post(post_api_timer_stop))
        .route("/api/timer/heartbeat", post(post_api_timer_heartbeat))
        .route("/api/timer/focus", post(post_api_timer_focus))
}

async fn get_api_timer(_: Viewer) -> ApiError {
    ApiError::not_built()
}

async fn post_api_timer_start(_: Viewer) -> ApiError {
    ApiError::not_built()
}

async fn post_api_timer_stop(_: Viewer) -> ApiError {
    ApiError::not_built()
}

async fn post_api_timer_heartbeat(_: Viewer) -> ApiError {
    ApiError::not_built()
}

async fn post_api_timer_focus(_: Viewer) -> ApiError {
    ApiError::not_built()
}
