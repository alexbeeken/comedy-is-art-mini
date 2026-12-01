//! Sign-in, setup, sessions, passkeys. Stub: replace the handlers, keep the routes.

use axum::routing::get;
use axum::Router;

use crate::app::AppState;
use crate::core::auth::Public;
use crate::core::error::PageResult;
use crate::core::page::not_built_guest;

/// In-memory auth state (setup-code hash, rate limiter). Filled in by the auth issue.
#[derive(Debug, Default)]
pub struct AuthState {}

/// Runs once at startup after migrations. The auth issue will generate and print the setup code when there is no owner.
pub fn startup(_state: &AppState) {}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/signin", get(signin))
        .route("/setup", get(setup))
}

async fn signin(_: Public) -> PageResult {
    not_built_guest("Sign in")
}

async fn setup(_: Public) -> PageResult {
    not_built_guest("Set up")
}
