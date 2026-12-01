//! Feature modules. Each owns its folder, templates, static files and tests.

use axum::Router;

use crate::app::AppState;

pub mod archive;
pub mod auth;
pub mod calendar;
pub mod comments;
pub mod editor;
pub mod google;
pub mod guests;
pub mod home;
pub mod improv;
pub mod memorizer;
pub mod notes;
pub mod pitches;
pub mod portfolio;
pub mod questions;
pub mod scripts;
pub mod sets;
pub mod settings;
pub mod shows;
pub mod standup;
pub mod tape;
pub mod timer;

/// All feature routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .merge(auth::router())
        .merge(settings::router())
        .merge(home::router())
        .merge(questions::router())
        .merge(notes::router())
        .merge(tape::router())
        .merge(calendar::router())
        .merge(google::router())
        .merge(timer::router())
        .merge(standup::router())
        .merge(pitches::router())
        .merge(scripts::router())
        .merge(editor::router())
        .merge(shows::router())
        .merge(guests::router())
        .merge(comments::router())
        .merge(memorizer::router())
        .merge(improv::router())
        .merge(sets::router())
        .merge(archive::router())
        .merge(portfolio::router())
}
