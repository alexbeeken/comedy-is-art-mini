//! AppState, router assembly and middleware (security headers, CSRF, setup gate).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[cfg(debug_assertions)]
use axum::extract::ConnectInfo;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;

use crate::core::auth::Public;
use crate::core::base;
use crate::core::db::Db;
use crate::core::error::{ApiError, PageError};
use crate::core::page;
use crate::core::theme::{self, ThemeHandle};
use crate::features;

pub const CSP: &str =
    "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

/// Settings read from the environment (SPEC section 2).
#[derive(Clone, Debug)]
pub struct Config {
    /// `COMEDY_DATA_DIR`, default `./data`.
    pub data_dir: PathBuf,
    /// `COMEDY_BIND`, default `127.0.0.1:8087`.
    pub bind: String,
    /// `COMEDY_PUBLIC_URL`, default `http://localhost:8087`, without a trailing slash.
    /// Its path part, if any, is the base path the app is served under (`core::base`).
    pub public_url: String,
}

impl Config {
    pub fn from_env() -> Config {
        let var = |k: &str, d: &str| {
            std::env::var(k)
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| d.into())
        };
        Config {
            data_dir: var("COMEDY_DATA_DIR", "./data").into(),
            bind: var("COMEDY_BIND", "127.0.0.1:8087"),
            public_url: var("COMEDY_PUBLIC_URL", "http://localhost:8087")
                .trim_end_matches('/')
                .to_string(),
        }
    }

    /// Checks `COMEDY_PUBLIC_URL` (scheme, host, base path). Run once at startup.
    pub fn validate(&self) -> Result<(), String> {
        crate::core::base::base_path_of(&self.public_url).map(|_| ())
    }

    /// The path the app is served under behind a prefix-stripping proxy: the path part
    /// of the public URL (`https://h/writing` → `/writing`), or `""` at a domain root.
    /// Never ends in `/`. Only meaningful once [`Config::validate`] passed.
    pub fn base_path(&self) -> &str {
        self.public_url[self.public_origin().len()..].trim_end_matches('/')
    }

    /// Cookies get `Secure` when the public URL is https.
    pub fn secure_cookies(&self) -> bool {
        self.public_url.starts_with("https://")
    }

    /// `scheme://host[:port]` of the public URL.
    pub fn public_origin(&self) -> &str {
        let after_scheme = self.public_url.find("://").map(|i| i + 3).unwrap_or(0);
        match self.public_url[after_scheme..].find('/') {
            Some(i) => &self.public_url[..after_scheme + i],
            None => &self.public_url,
        }
    }

    /// Host (without port) of the public URL: the WebAuthn rpId.
    pub fn public_host(&self) -> &str {
        let origin = self.public_origin();
        let host = origin.split("://").nth(1).unwrap_or(origin);
        if host.starts_with('[') {
            return host.split(']').next().map(|h| &h[1..]).unwrap_or(host);
        }
        host.split(':').next().unwrap_or(host)
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("comedy.db")
    }

    pub fn secret_key_path(&self) -> PathBuf {
        self.data_dir.join("secret.key")
    }
}

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub config: Arc<Config>,
    /// In-memory auth state (setup code, rate limits), owned by the auth feature.
    pub auth: Arc<features::auth::AuthState>,
    /// The one active theme (`settings.theme`), loaded at startup.
    pub theme: ThemeHandle,
    owner_exists: Arc<AtomicBool>,
}

impl AppState {
    pub fn new(db: Db, config: Config) -> AppState {
        AppState {
            db,
            config: Arc::new(config),
            auth: Arc::new(features::auth::AuthState::default()),
            theme: ThemeHandle::default(),
            owner_exists: Arc::new(AtomicBool::new(false)),
        }
    }

    /// True once an `auth_owner` row exists. Cached after the first `true`.
    pub fn owner_exists(&self) -> bool {
        if self.owner_exists.load(Ordering::Relaxed) {
            return true;
        }
        let exists = self.db.with(|conn| {
            conn.query_row("SELECT EXISTS (SELECT 1 FROM auth_owner)", [], |r| {
                r.get::<_, bool>(0)
            })
            .unwrap_or(false)
        });
        if exists {
            self.owner_exists.store(true, Ordering::Relaxed);
        }
        exists
    }
}

/// Startup hooks, run once after migrations (also by `TestApp`).
pub fn startup(state: &AppState) {
    state.theme.set(state.db.with(|conn| theme::load(conn)));
    features::auth::startup(state);
    features::questions::startup(state);
    features::google::startup(state);
}

/// The whole app: feature routers, core routes and middleware.
pub fn router(state: AppState) -> Router {
    #[allow(unused_mut)]
    let mut r = Router::new()
        .route("/healthz", get(healthz))
        .route("/static/{*path}", get(page::serve_static))
        .route("/theme/theme.css", get(theme::serve_css))
        .route("/theme/assets/{file}", get(theme::serve_asset))
        .route("/mode/{mode}", get(page::switch_mode))
        .merge(features::router());
    #[cfg(debug_assertions)]
    {
        r = r.route("/dev/signin", get(dev_signin));
    }
    r.fallback(fallback)
        .layer(middleware::from_fn(page::remember_mode))
        .layer(middleware::from_fn_with_state(state.clone(), setup_gate))
        .layer(middleware::from_fn_with_state(state.clone(), csrf))
        .layer(middleware::from_fn(security_headers))
        // Outermost, so error pages from any layer above get the active theme.
        .layer(middleware::from_fn_with_state(
            state.clone(),
            themed_error_pages,
        ))
        // Outermost of all: the base path goes onto everything that leaves the app.
        .layer(middleware::from_fn_with_state(state.clone(), base::layer))
        .with_state(state)
}

async fn healthz(_: Public) -> &'static str {
    "ok"
}

async fn fallback(req: Request) -> Response {
    if req.uri().path().starts_with("/api/") {
        ApiError::not_found().into_response()
    } else {
        PageError::not_found().into_response()
    }
}

// ------------------------------------------------------------------ middleware

/// CSP, nosniff, Referrer-Policy and (unless set) `Cache-Control: no-store` on every
/// response. A handler that sets its own `Content-Security-Policy` (the tape page) or
/// `Cache-Control` (static files) keeps it.
async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    if !h.contains_key(header::CONTENT_SECURITY_POLICY) {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CSP),
        );
    }
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    // Pages and API answers are private: keep them out of shared and back-button caches
    // (a signed-out browser must not show them again). Static files set their own.
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

/// Rejects non-GET/HEAD requests that are not same-origin, judged by `Origin` or, if
/// absent, `Sec-Fetch-Site`. `/api/*` writes also need `X-CIA: 1`.
async fn csrf(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let m = req.method();
    if m == Method::GET || m == Method::HEAD || m == Method::OPTIONS {
        return next.run(req).await;
    }
    let api = req.uri().path().starts_with("/api/");
    let h = req.headers();
    let same_origin = match h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        Some(origin) => {
            let host = h.get(header::HOST).and_then(|v| v.to_str().ok());
            origin == state.config.public_origin()
                || host.is_some_and(|host| origin.split("://").nth(1) == Some(host))
        }
        None => h.get("sec-fetch-site").and_then(|v| v.to_str().ok()) == Some("same-origin"),
    };
    let marked = h.get("x-cia").and_then(|v| v.to_str().ok()) == Some("1");
    if !same_origin || (api && !marked) {
        let msg = "Cross-site request refused.";
        return if api {
            ApiError::new(axum::http::StatusCode::FORBIDDEN, msg).into_response()
        } else {
            PageError::new(axum::http::StatusCode::FORBIDDEN, msg).into_response()
        };
    }
    next.run(req).await
}

/// HTML error pages are built where no state is at hand ([`PageError`]); this re-renders
/// them with the active theme.
async fn themed_error_pages(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    if let Some(page) = res
        .extensions_mut()
        .remove::<crate::core::error::ErrorPage>()
    {
        let html = page.html(&state.theme.get());
        let len = html.len();
        *res.body_mut() = axum::body::Body::from(html);
        if let Ok(v) = HeaderValue::from_str(&len.to_string()) {
            res.headers_mut().insert(header::CONTENT_LENGTH, v);
        }
    }
    res
}

/// Before the owner exists, everything except `/setup`, `/static`, `/theme`, `/healthz`
/// (and the debug `/dev/signin`) redirects to `/setup`.
async fn setup_gate(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let open = path == "/setup"
        || path.starts_with("/static/")
        || path.starts_with("/theme/")
        || path == "/healthz"
        || (cfg!(debug_assertions) && path == "/dev/signin");
    if open || state.owner_exists() {
        return next.run(req).await;
    }
    Redirect::to("/setup").into_response()
}

// ------------------------------------------------------------------ debug sign-in

/// `GET /dev/signin` (debug builds only): creates an owner if there is none and signs
/// in as the owner, so features can be viewed before the auth feature lands.
///
/// Compiled out of release builds. As a second guard (someone may run a debug build
/// behind Caddy), it also refuses unless the request came straight from loopback with
/// no proxy header, the public URL is plain http and has no base path (a base path means
/// a reverse proxy is in front).
#[cfg(debug_assertions)]
async fn dev_signin(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
) -> Result<Response, PageError> {
    use crate::core::auth;
    let local = peer.ip().is_loopback()
        && !headers.contains_key("x-forwarded-for")
        && !headers.contains_key("forwarded")
        && !state.config.secure_cookies()
        && state.config.base_path().is_empty();
    if !local {
        return Err(PageError::not_found());
    }
    let token = state.db.with(|conn| -> rusqlite::Result<String> {
        conn.execute(
            "INSERT OR IGNORE INTO auth_owner (id, code_hash, created_at) VALUES (1, ?1, ?2)",
            (
                auth::hash_token(&auth::new_token("cia_", 43)),
                crate::core::time::now_utc(),
            ),
        )?;
        auth::create_session(conn, auth::Viewer::Owner)
    })?;
    state.owner_exists();
    let jar =
        axum_extra::extract::cookie::CookieJar::new().add(auth::session_cookie(&state, token));
    Ok((jar, Redirect::to("/")).into_response())
}
