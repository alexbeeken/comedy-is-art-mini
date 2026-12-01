//! Improv practice: games, warm-ups and suggestion decks. Nothing is saved. The decks are
//! embedded from `seeds/improv.json`, and the page script shuffles them in memory.

use askama::Template;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::PageResult;
use crate::core::page::{render, Page};

/// The decks as JSON, served to the page script.
const DECK_JSON: &str = include_str!("../../../seeds/improv.json");

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/improv/games", get(improv_games))
        .route("/improv/warmups", get(improv_warmups))
        .route("/improv/suggestions", get(improv_suggestions))
        .route("/api/improv/deck", get(api_improv_deck))
}

#[derive(Template)]
#[template(path = "improv/games.html")]
struct GamesTpl {
    page: Page,
}

#[derive(Template)]
#[template(path = "improv/warmups.html")]
struct WarmupsTpl {
    page: Page,
}

#[derive(Template)]
#[template(path = "improv/suggestions.html")]
struct SuggestionsTpl {
    page: Page,
}

async fn improv_games(_: Owner, page: Page) -> PageResult {
    render(&GamesTpl {
        page: page.at("/improv/games", "Games"),
    })
}

async fn improv_warmups(_: Owner, page: Page) -> PageResult {
    render(&WarmupsTpl {
        page: page.at("/improv/warmups", "Warm-ups"),
    })
}

async fn improv_suggestions(_: Owner, page: Page) -> PageResult {
    render(&SuggestionsTpl {
        page: page.at("/improv/suggestions", "Suggestions"),
    })
}

async fn api_improv_deck(_: Owner) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], DECK_JSON).into_response()
}
