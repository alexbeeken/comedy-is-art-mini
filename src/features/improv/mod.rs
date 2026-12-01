//! Improv decks. Stub: replace the handlers, keep the routes.

use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::PageResult;
use crate::core::page::{not_built, Page};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/improv/games", get(improv_games))
        .route("/improv/warmups", get(improv_warmups))
        .route("/improv/suggestions", get(improv_suggestions))
}

async fn improv_games(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/improv/games", "Games"))
}

async fn improv_warmups(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/improv/warmups", "Warm-ups"))
}

async fn improv_suggestions(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/improv/suggestions", "Suggestions"))
}
