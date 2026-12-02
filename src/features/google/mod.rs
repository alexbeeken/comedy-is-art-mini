//! One-way push to Google Calendar: settings page, OAuth (authorization code + PKCE),
//! sealed secrets, and a background queue worker. See `sync` for the queue and `client`
//! for the HTTP calls.

pub mod client;
pub mod secrets;
pub mod sync;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use askama::Template;
use axum::extract::{Query, State};
use axum::response::{IntoResponse, Redirect};
use axum::routing::{get, post};
use axum::{Form, Router};
use base64::Engine;
use serde::Deserialize;
use subtle::ConstantTimeEq;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::{PageError, PageResult};
use crate::core::limits;
use crate::core::page::{render, Page};
use sync::{clear_setting, set_setting, setting, SECRET_CLIENT, SECRET_PENDING, SECRET_REFRESH};

const PAGE: &str = "/settings/google";
const INTERVAL: Duration = Duration::from_secs(10 * 60);
/// How long a started sign-in stays valid.
const PENDING_SECS: i64 = 15 * 60;

static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
static FORCE: AtomicBool = AtomicBool::new(false);

/// Runs once at startup after migrations: spawns the queue worker when a tokio runtime
/// is present (tests that build the app outside one skip it).
pub fn startup(state: &AppState) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let state = state.clone();
    handle.spawn(async move {
        // Let the server come up first.
        tokio::time::sleep(Duration::from_secs(20)).await;
        loop {
            let force = FORCE.swap(false, Ordering::SeqCst);
            let s = state.clone();
            // The HTTP calls are blocking; keep them off the async thread. Failures are
            // recorded in settings (shown on the page), never panicked on.
            let _ = tokio::task::spawn_blocking(move || {
                let _ = sync::run_cycle(&s.db, &s.config, force);
            })
            .await;
            tokio::select! {
                _ = tokio::time::sleep(INTERVAL) => {}
                _ = WAKE.notified() => {}
            }
        }
    });
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(PAGE, get(settings_google))
        .route("/settings/google/credentials", post(save_credentials))
        .route("/settings/google/connect", get(connect))
        .route("/settings/google/callback", get(callback))
        .route("/settings/google/sync", post(sync_now))
        .route("/settings/google/disconnect", post(disconnect))
}

#[derive(Template)]
#[template(path = "google/index.html")]
struct IndexTpl {
    page: Page,
    connected: bool,
    client_id: String,
    has_secret: bool,
    last_sync: String,
    last_error: String,
    pending: i64,
    redirect_uri: String,
}

fn redirect_uri(state: &AppState) -> String {
    format!("{}/settings/google/callback", state.config.public_url)
}

fn is_connected(conn: &rusqlite::Connection) -> bool {
    secrets::exists(conn, SECRET_REFRESH) && setting(conn, "google_calendar_id").is_some()
}

async fn settings_google(_: Owner, State(state): State<AppState>, page: Page) -> PageResult {
    let tpl = state.db.with(|conn| -> rusqlite::Result<IndexTpl> {
        Ok(IndexTpl {
            page: page.at("/settings", "Google Calendar"),
            connected: is_connected(conn),
            client_id: setting(conn, "google_client_id").unwrap_or_default(),
            has_secret: secrets::exists(conn, SECRET_CLIENT),
            last_sync: setting(conn, "google_last_sync").unwrap_or_default(),
            last_error: setting(conn, "google_last_error").unwrap_or_default(),
            pending: conn.query_row(
                "SELECT COUNT(*) FROM google_sync WHERE state != 'synced'",
                [],
                |r| r.get(0),
            )?,
            redirect_uri: redirect_uri(&state),
        })
    })?;
    render(&tpl)
}

#[derive(Deserialize)]
struct CredForm {
    client_id: String,
    #[serde(default)]
    client_secret: String,
}

fn key_for(state: &AppState) -> Result<[u8; secrets::KEY_LEN], PageError> {
    secrets::load_key(&state.config.secret_key_path()).map_err(PageError::internal)
}

async fn save_credentials(
    _: Owner,
    State(state): State<AppState>,
    Form(f): Form<CredForm>,
) -> PageResult {
    let id = f.client_id.trim();
    let secret = f.client_secret.trim();
    limits::required("Client ID", id, 255)?;
    limits::max_len("Client secret", secret, 255)?;
    let key = key_for(&state)?;
    state.db.with(|conn| -> rusqlite::Result<()> {
        set_setting(conn, "google_client_id", id)?;
        if !secret.is_empty() {
            secrets::put(conn, &key, SECRET_CLIENT, secret)?;
        }
        Ok(())
    })?;
    Ok(Redirect::to(PAGE).into_response())
}

fn random_token() -> String {
    let mut b = [0u8; 32];
    rand::fill(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// A link, not a form: `form-action 'self'` would block a form that redirects to Google.
async fn connect(_: Owner, State(state): State<AppState>) -> PageResult {
    let key = key_for(&state)?;
    let uri = redirect_uri(&state);
    let url = state.db.with(|conn| -> Result<String, PageError> {
        let id = setting(conn, "google_client_id").filter(|s| !s.is_empty());
        let (Some(id), true) = (id, secrets::exists(conn, SECRET_CLIENT)) else {
            return Err(PageError::conflict("Save the client ID and secret first."));
        };
        let (st, verifier) = (random_token(), random_token());
        let expires = chrono::Utc::now().timestamp() + PENDING_SECS;
        secrets::put(
            conn,
            &key,
            SECRET_PENDING,
            &format!("{st}\n{verifier}\n{expires}"),
        )?;
        Ok(client::authorize_url(
            &client::Urls::load(conn),
            &id,
            &uri,
            &st,
            &verifier,
        ))
    })?;
    Ok(Redirect::to(&url).into_response())
}

#[derive(Deserialize)]
struct Callback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn callback(
    _: Owner,
    State(state): State<AppState>,
    Query(q): Query<Callback>,
) -> PageResult {
    let s = state.clone();
    let result = tokio::task::spawn_blocking(move || finish_connect(&s, q))
        .await
        .map_err(PageError::internal)?;
    state.db.with(|conn| match &result {
        Ok(()) => clear_setting(conn, "google_last_error"),
        Err(msg) => set_setting(conn, "google_last_error", msg),
    })?;
    if result.is_ok() {
        trigger(false);
    }
    Ok(Redirect::to(PAGE).into_response())
}

/// Shown for a callback whose `state` is not the pending sign-in's. Nothing else
/// happens: the pending sign-in (if any) stays, so a forged link cannot cancel it.
pub const UNMATCHED: &str =
    "Ignored a sign-in answer that did not match a sign-in started here. If you were connecting, press Connect again.";
/// Shown when Google sends `error` for the pending sign-in. Google's own text is never
/// shown: anyone can put any text in a callback link.
pub const REFUSED: &str = "Google did not grant access. Press Connect again.";

/// Checks `state`, trades the code for tokens, creates the calendar if there is none yet
/// and seals the refresh token. The error text is shown on the page: no secrets in it.
///
/// Only a callback whose `state` matches the pending sign-in is acted on, and only then
/// is the pending sign-in consumed (single use); `error` is looked at after that check.
fn finish_connect(state: &AppState, q: Callback) -> Result<(), String> {
    let key = secrets::load_key(&state.config.secret_key_path()).map_err(|e| e.to_string())?;
    let got = q.state.unwrap_or_default();
    let pending = state
        .db
        .with(|conn| secrets::get(conn, &key, SECRET_PENDING));
    let Some(pending) = pending else {
        return Err(UNMATCHED.into());
    };
    let mut parts = pending.splitn(3, '\n');
    let (want_state, verifier, expires) = (
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0),
    );
    if want_state.is_empty() || !bool::from(want_state.as_bytes().ct_eq(got.as_bytes())) {
        return Err(UNMATCHED.into());
    }
    let (id, secret, urls) = state.db.with(|conn| {
        let _ = secrets::delete(conn, SECRET_PENDING); // single use
        (
            setting(conn, "google_client_id"),
            secrets::get(conn, &key, SECRET_CLIENT),
            client::Urls::load(conn),
        )
    });
    if q.error.is_some() {
        return Err(REFUSED.into());
    }
    if chrono::Utc::now().timestamp() > expires {
        return Err("The sign-in took too long. Press Connect again.".into());
    }
    let code = q.code.ok_or("Google sent no code.")?;
    let (Some(id), Some(secret)) = (id, secret) else {
        return Err("Save the client ID and secret first.".into());
    };
    let tokens = client::exchange_code(&urls, &id, &secret, &redirect_uri(state), &code, verifier)?;
    let refresh = tokens.refresh.ok_or(
        "Google sent no refresh token. Remove this app at myaccount.google.com/permissions and connect again.",
    )?;
    let existing = state.db.with(|c| setting(c, "google_calendar_id"));
    let calendar = match existing {
        Some(c) => c,
        None => client::create_calendar(&urls, &tokens.access, &sync::time_zone())?,
    };
    state
        .db
        .with(|conn| -> rusqlite::Result<()> {
            secrets::put(conn, &key, SECRET_REFRESH, &refresh)?;
            set_setting(conn, "google_calendar_id", &calendar)
        })
        .map_err(|e| e.to_string())
}

fn trigger(force: bool) {
    if force {
        FORCE.store(true, Ordering::SeqCst);
    }
    WAKE.notify_one();
}

async fn sync_now(_: Owner, State(state): State<AppState>) -> PageResult {
    if !state.db.with(|c| is_connected(c)) {
        return Err(PageError::conflict("Connect Google first."));
    }
    trigger(true);
    Ok(Redirect::to(PAGE).into_response())
}

async fn disconnect(_: Owner, State(state): State<AppState>) -> PageResult {
    let s = state.clone();
    tokio::task::spawn_blocking(move || disconnect_now(&s))
        .await
        .map_err(PageError::internal)??;
    Ok(Redirect::to(PAGE).into_response())
}

/// Revokes at Google (best effort), then deletes the secrets, the calendar link and the
/// queue. Events already in Google stay.
pub fn disconnect_now(state: &AppState) -> Result<(), PageError> {
    let key = key_for(state)?;
    let (refresh, urls) = state.db.with(|conn| {
        (
            secrets::get(conn, &key, SECRET_REFRESH),
            client::Urls::load(conn),
        )
    });
    if let Some(t) = refresh {
        client::revoke(&urls, &t);
    }
    state.db.with(|conn| -> rusqlite::Result<()> {
        for name in [SECRET_REFRESH, SECRET_CLIENT, SECRET_PENDING] {
            secrets::delete(conn, name)?;
        }
        for k in [
            "google_calendar_id",
            "google_last_sync",
            "google_last_error",
        ] {
            clear_setting(conn, k)?;
        }
        conn.execute("DELETE FROM google_sync", [])?;
        Ok(())
    })?;
    Ok(())
}
