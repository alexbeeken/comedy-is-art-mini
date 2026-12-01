//! Settings page: daily goal, passkeys, sign out everywhere, Google link.
//! The passkey APIs live in `features::auth::passkeys`.

use askama::Template;
use axum::extract::State;
use axum::response::{IntoResponse, Redirect};
use axum::routing::{get, post};
use axum::{Form, Router};
use axum_extra::extract::cookie::CookieJar;
use serde::Deserialize;

use crate::app::AppState;
use crate::core::auth::{self, Owner, SessionScope};
use crate::core::error::{PageError, PageResult};
use crate::core::page::{render, Page};
use crate::features::auth::passkeys::{self, PasskeyRow};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/settings", get(settings))
        .route("/settings/goal", post(set_goal))
        .route("/settings/sign-out-everywhere", post(sign_out_everywhere))
}

#[derive(Template)]
#[template(path = "settings/index.html")]
struct SettingsTpl {
    page: Page,
    passkeys: Vec<PasskeyRow>,
}

async fn settings(_: Owner, State(state): State<AppState>, page: Page) -> PageResult {
    let passkeys = state.db.with(|conn| passkeys::list(conn))?;
    render(&SettingsTpl {
        page: page.at("/settings", "Settings"),
        passkeys,
    })
}

#[derive(Deserialize)]
struct GoalForm {
    #[serde(default)]
    minutes: String,
}

/// `POST /settings/goal`: `minutes` is `30` or `60`.
async fn set_goal(
    _: Owner,
    State(state): State<AppState>,
    Form(form): Form<GoalForm>,
) -> PageResult {
    let minutes = form.minutes.trim();
    if minutes != "30" && minutes != "60" {
        return Err(PageError::invalid("The daily goal is 30 or 60 minutes."));
    }
    state.db.with(|conn| {
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('daily_goal_minutes', ?1)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [minutes],
        )
    })?;
    Ok(Redirect::to("/settings").into_response())
}

/// `POST /settings/sign-out-everywhere`: deletes every owner session, this one included.
async fn sign_out_everywhere(
    _: Owner,
    State(state): State<AppState>,
    jar: CookieJar,
) -> PageResult {
    state
        .db
        .with(|conn| auth::delete_sessions(conn, SessionScope::AllOwner))?;
    Ok((
        jar.remove(auth::clear_session_cookie()),
        Redirect::to("/signin"),
    )
        .into_response())
}
