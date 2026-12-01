//! Shows and the tech view. Stub: replace the handlers, keep the routes.

use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::{Owner, Viewer};
use crate::core::error::{ApiError, PageResult};
use crate::core::page::{not_built, not_built_guest, Page};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/shows", get(sketch_shows))
        .route("/sketch/shows/{id}/tech", get(sketch_shows_id_tech))
        .route("/g/shows/{id}/tech", get(g_shows_id_tech))
        .route("/api/shows/{id}/versions", get(get_api_shows_id_versions))
}

async fn sketch_shows(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/sketch/shows", "Shows"))
}

async fn sketch_shows_id_tech(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/sketch/shows", "Tech view"))
}

async fn g_shows_id_tech(_: Viewer) -> PageResult {
    not_built_guest("Tech view")
}

async fn get_api_shows_id_versions(_: Viewer) -> ApiError {
    ApiError::not_built()
}
