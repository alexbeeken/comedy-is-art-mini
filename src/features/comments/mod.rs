//! Cowriter comments. Stub: replace the handlers, keep the routes.

use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::{Owner, Viewer};
use crate::core::error::PageResult;
use crate::core::page::{not_built, not_built_guest, Page};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/sketch/scripts/{id}/comments",
            get(sketch_scripts_id_comments),
        )
        .route("/g/scripts/{id}/comment", get(g_scripts_id_comment))
}

async fn sketch_scripts_id_comments(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/sketch/scripts", "Comments"))
}

async fn g_scripts_id_comment(_: Viewer) -> PageResult {
    not_built_guest("Comment")
}
