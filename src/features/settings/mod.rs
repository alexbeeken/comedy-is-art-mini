//! Settings page: daily goal, passkeys, sign out everywhere, Google link, theme.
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
use crate::core::theme::{self, ActiveTheme, ThemeInfo};
use crate::features::auth::passkeys::{self, PasskeyRow};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/settings", get(settings))
        .route("/settings/goal", post(set_goal))
        .route("/settings/sign-out-everywhere", post(sign_out_everywhere))
        .route("/settings/theme", post(set_theme))
}

#[derive(Template)]
#[template(path = "settings/index.html")]
struct SettingsTpl {
    page: Page,
    passkeys: Vec<PasskeyRow>,
    themes: Vec<ThemeInfo>,
    /// What the backup script last reported; `None` when it is not installed.
    backups: Option<crate::core::backup_status::Report>,
}

async fn settings(_: Owner, State(state): State<AppState>, page: Page) -> PageResult {
    let passkeys = state.db.with(|conn| passkeys::list(conn))?;
    render(&SettingsTpl {
        page: page.at("/settings", "Settings"),
        passkeys,
        themes: theme::list(),
        backups: crate::core::backup_status::report(&state.config.data_dir, chrono::Utc::now()),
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

#[derive(Deserialize)]
struct ThemeForm {
    #[serde(default)]
    theme: String,
}

/// `POST /settings/theme`: makes `theme` (a built-in theme's name) the one active theme.
/// Everyone, guests included, gets it from their next page load.
async fn set_theme(
    _: Owner,
    State(state): State<AppState>,
    Form(form): Form<ThemeForm>,
) -> PageResult {
    let name = form.theme.trim();
    if !theme::exists(name) {
        return Err(PageError::invalid("That theme is not installed."));
    }
    state.db.with(|conn| theme::store(conn, name))?;
    state.theme.set(ActiveTheme::resolve(name));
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
