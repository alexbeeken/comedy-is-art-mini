//! Archived stickies and pitches. Stub: replace the handlers, keep the routes.

use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::PageResult;
use crate::core::page::{not_built, Page};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/standup/archive", get(standup_archive))
        .route("/sketch/archive", get(sketch_archive))
}

async fn standup_archive(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/standup/archive", "Archive"))
}

async fn sketch_archive(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/sketch/archive", "Archive"))
}
