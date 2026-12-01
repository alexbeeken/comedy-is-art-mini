//! Sketch pitches board. Stub: replace the handlers, keep the routes.

use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::PageResult;
use crate::core::page::{not_built, Page};

pub fn router() -> Router<AppState> {
    Router::new().route("/sketch/pitches", get(sketch_pitches))
}

async fn sketch_pitches(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/sketch/pitches", "Pitches"))
}
