//! Guest codes and the guest pages. Stub: replace the handlers, keep the routes.

use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::{Owner, Viewer};
use crate::core::error::PageResult;
use crate::core::page::{not_built, not_built_guest, Page};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/guests", get(sketch_guests))
        .route("/g", get(g))
        .route("/g/scripts/{id}", get(g_scripts_id))
}

async fn sketch_guests(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/sketch/guests", "Guest codes"))
}

async fn g(_: Viewer) -> PageResult {
    not_built_guest("Your scripts")
}

async fn g_scripts_id(_: Viewer) -> PageResult {
    not_built_guest("Script")
}
