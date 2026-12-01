//! Stand-up ideas wall, board and cut/edit modal. Stub: replace the handlers, keep the routes.

use axum::response::Response;
use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::PageResult;
use crate::core::page::{not_built, not_built_fragment, Page};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/standup/ideas", get(standup_ideas))
        .route("/standup/board", get(standup_board))
        .route(
            "/standup/stickies/{id}/modal",
            get(standup_stickies_id_modal),
        )
}

async fn standup_ideas(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/standup/ideas", "Ideas"))
}

async fn standup_board(_: Owner, page: Page) -> PageResult {
    not_built(page.at("/standup/board", "Board"))
}

async fn standup_stickies_id_modal(_: Owner) -> Response {
    not_built_fragment("Sticky")
}
