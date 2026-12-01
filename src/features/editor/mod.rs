//! Script editor modal, print and export. Stub: replace the handlers, keep the routes.

use axum::response::Response;
use axum::routing::{get, put};
use axum::Router;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::{ApiError, PageResult};
use crate::core::page::{not_built, not_built_fragment, Page};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/scripts/{id}/modal", get(sketch_scripts_id_modal))
        .route("/sketch/scripts/{id}/print", get(sketch_scripts_id_print))
        .route(
            "/sketch/scripts/{id}/export.fountain",
            get(sketch_scripts_id_export_fountain),
        )
        .route("/api/scripts/{id}", put(put_api_scripts_id))
}

async fn sketch_scripts_id_modal(_: Owner) -> Response {
    not_built_fragment("Script")
}

async fn sketch_scripts_id_print(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/sketch/scripts", "Print script"))
}

async fn sketch_scripts_id_export_fountain(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/sketch/scripts", "Export script"))
}

async fn put_api_scripts_id(_: Owner) -> ApiError {
    ApiError::not_built()
}
