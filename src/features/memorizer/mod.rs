//! Line memorizer. Stub: replace the handlers, keep the routes.

use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::{Owner, Viewer};
use crate::core::error::PageResult;
use crate::core::page::{not_built, not_built_guest, Page};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/sketch/scripts/{id}/memorize",
            get(sketch_scripts_id_memorize),
        )
        .route("/g/scripts/{id}/memorize", get(g_scripts_id_memorize))
}

async fn sketch_scripts_id_memorize(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/sketch/scripts", "Memorize"))
}

async fn g_scripts_id_memorize(_: Viewer) -> PageResult {
    not_built_guest("Memorize")
}
