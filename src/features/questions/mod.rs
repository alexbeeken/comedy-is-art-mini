//! Daily questions. Stub: replace the handlers, keep the routes.

use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::PageResult;
use crate::core::page::{not_built, Page};

/// Runs once at startup after migrations. The questions issue will seed built-in questions.
pub fn startup(_state: &AppState) {}

pub fn router() -> Router<AppState> {
    Router::new().route("/questions", get(questions))
}

async fn questions(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/questions", "Questions"))
}
