//! One-way push to Google Calendar. Stub: replace the handlers, keep the routes.

use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::PageResult;
use crate::core::page::{not_built, Page};

/// Runs once at startup after migrations. The google issue will start the push queue worker.
pub fn startup(_state: &AppState) {}

pub fn router() -> Router<AppState> {
    Router::new().route("/settings/google", get(settings_google))
}

async fn settings_google(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/settings", "Google Calendar"))
}
