//! Test harness for `tests/<feature>.rs`.
//!
//! ```ignore
//! use comedy_is_art::core::testing::TestApp;
//!
//! #[tokio::test]
//! async fn tape_page() {
//!     let app = TestApp::new();
//!     assert_eq!(app.owner().get("/tape").await.status, 200);
//!     assert_eq!(app.anon().get("/tape").await.location(), Some("/signin"));
//! }
//! ```
//!
//! Every app gets a fresh in-memory database with all migrations applied and the
//! startup hooks run. Requests go through the full router and middleware. Writes send
//! a same-origin `Origin` header, and API requests send `X-CIA: 1`, as the browser does.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode};
use axum::Router;
use tower::ServiceExt;

use crate::app::{self, AppState, Config};
use crate::core::auth::{self, GuestCtx, GuestKind, Viewer};
use crate::core::db::Db;
use crate::core::time;
use crate::features::auth::credentials::{Hashed, Kind};

pub const TEST_ORIGIN: &str = "http://localhost:8087";
/// The password of the owner [`TestApp::new`] creates.
pub const TEST_PASSWORD: &str = "correct-horse-battery";
/// The PIN of that owner (asked after every passkey).
pub const TEST_PIN: &str = "4821";

pub struct TestApp {
    pub state: AppState,
    router: Router,
}

impl Default for TestApp {
    fn default() -> Self {
        TestApp::new()
    }
}

impl TestApp {
    /// A fresh app whose owner already exists (so the setup gate is open).
    pub fn new() -> TestApp {
        TestApp::with_base("")
    }

    /// Like [`TestApp::new`], served under the base path `base` (`""` or `/writing`):
    /// the public URL is [`TEST_ORIGIN`] + `base`. Requests still use app paths (`/x`),
    /// as they arrive from a prefix-stripping proxy; responses carry the base.
    pub fn with_base(base: &str) -> TestApp {
        TestApp::with_public_url(&format!("{TEST_ORIGIN}{base}"))
    }

    /// Like [`TestApp::new`] with `COMEDY_PUBLIC_URL` set to `url` (for example
    /// `https://example.org/writing`, as behind a TLS proxy). Requests still come from
    /// a loopback peer.
    pub fn with_public_url(url: &str) -> TestApp {
        let app = TestApp::legacy_with_url(url);
        app.set_password(TEST_PASSWORD);
        app.set_pin(TEST_PIN);
        app
    }

    /// An app whose owner has neither password nor PIN, as on an install from before
    /// them: the recovery code `cia_test` signs in, as far as choosing both.
    pub fn legacy() -> TestApp {
        TestApp::legacy_with_url(TEST_ORIGIN)
    }

    fn legacy_with_url(url: &str) -> TestApp {
        let app = TestApp::empty_with_url(url);
        app.db().with(|conn| {
            conn.execute(
                "INSERT INTO auth_owner (id, code_hash, created_at) VALUES (1, ?1, ?2)",
                (auth::hash_token("cia_test"), time::now_utc()),
            )
            .expect("insert owner");
        });
        app
    }

    /// Makes `password` the owner's password (hashed at a cheap cost, to keep tests fast).
    pub fn set_password(&self, password: &str) {
        let hashed = Hashed::with_cost(password, 16, 1);
        self.db()
            .with(|conn| hashed.save(conn, Kind::Password))
            .expect("set password");
    }

    /// Makes `pin` the owner's PIN (cheap hash, as [`TestApp::set_password`]).
    pub fn set_pin(&self, pin: &str) {
        let hashed = Hashed::with_cost(pin, 16, 1);
        self.db()
            .with(|conn| hashed.save(conn, Kind::Pin))
            .expect("set pin");
    }

    /// A fresh app with no owner yet: everything redirects to `/setup`.
    pub fn empty() -> TestApp {
        TestApp::empty_with_base("")
    }

    /// [`TestApp::empty`] under the base path `base` (see [`TestApp::with_base`]).
    pub fn empty_with_base(base: &str) -> TestApp {
        let app = TestApp::empty_with_url(&format!("{TEST_ORIGIN}{base}"));
        assert_eq!(app.base(), base, "base path must not end in /");
        app
    }

    /// [`TestApp::empty`] with `COMEDY_PUBLIC_URL` set to `url`.
    pub fn empty_with_url(url: &str) -> TestApp {
        let db = Db::open_in_memory().expect("open test db");
        let config = Config {
            data_dir: std::env::temp_dir(),
            bind: "127.0.0.1:0".into(),
            public_url: url.trim_end_matches('/').to_string(),
            android_certs: Vec::new(),
        };
        config.validate().expect("valid test public URL");
        let state = AppState::new(db, config);
        app::startup(&state);
        let router = app::router(state.clone());
        TestApp { state, router }
    }

    /// The base path this app is served under (`""` at the root).
    pub fn base(&self) -> &str {
        self.state.config.base_path()
    }

    pub fn db(&self) -> &Db {
        &self.state.db
    }

    /// A client with no session.
    pub fn anon(&self) -> Client {
        Client {
            router: self.router.clone(),
            origin: self.state.config.public_origin().to_string(),
            cookie: None,
            guest: None,
            user_agent: None,
        }
    }

    /// A client with a valid owner session.
    pub fn owner(&self) -> Client {
        let token = self
            .db()
            .with(|conn| auth::create_session(conn, Viewer::Owner))
            .expect("owner session");
        Client {
            cookie: Some(token),
            ..self.anon()
        }
    }

    /// Creates a guest code (30 days, or 1 day for a cowriter) and returns a client
    /// signed in with it. `show_id` is the show for tech and cast; `script_ids` are the
    /// cowriter's picked scripts (or the cast's scripts with no default part).
    pub fn guest(&self, kind: GuestKind, show_id: Option<i64>, script_ids: &[i64]) -> Client {
        let days = if kind == GuestKind::Cowriter { 1 } else { 30 };
        let expires = time::fmt_utc(chrono::Utc::now() + chrono::Duration::days(days));
        let (code_id, _code) = self.guest_code(kind, show_id, script_ids, &expires);
        self.guest_client(GuestCtx { code_id, kind })
    }

    /// A client signed in with an existing guest code (expired or revoked codes give a
    /// client whose requests are all refused).
    pub fn guest_client(&self, g: GuestCtx) -> Client {
        let token = self.db().with(|conn| -> rusqlite::Result<String> {
            let token = auth::new_session_token();
            conn.execute(
                "INSERT INTO sessions (token_hash, role, guest_code_id, created_at, expires_at, last_seen_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?4)",
                (
                    auth::hash_token(&token),
                    g.kind.as_str(),
                    g.code_id,
                    time::now_utc(),
                    time::fmt_utc(chrono::Utc::now() + chrono::Duration::days(30)),
                ),
            )?;
            Ok(token)
        });
        Client {
            cookie: Some(token.expect("guest session")),
            guest: Some(g),
            ..self.anon()
        }
    }

    /// Inserts a guest code row and returns `(id, raw code)`.
    pub fn guest_code(
        &self,
        kind: GuestKind,
        show_id: Option<i64>,
        script_ids: &[i64],
        expires_at: &str,
    ) -> (i64, String) {
        let code = auth::new_token("cg_", 40);
        let id = self.db().with(|conn| -> rusqlite::Result<i64> {
            conn.execute(
                "INSERT INTO guest_codes (kind, code_hash, show_id, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                (
                    kind.as_str(),
                    auth::hash_token(&code),
                    show_id,
                    time::now_utc(),
                    expires_at,
                ),
            )?;
            let id = conn.last_insert_rowid();
            for s in script_ids {
                conn.execute(
                    "INSERT INTO guest_code_scripts (guest_code_id, script_id) VALUES (?1, ?2)",
                    (id, s),
                )?;
            }
            Ok(id)
        });
        (id.expect("insert guest code"), code)
    }

    /// Inserts a script (`stage` is `first`, `middle` or `final`) and returns its id.
    pub fn add_script(&self, title: &str, stage: &str, body: &str) -> i64 {
        self.db()
            .with(|conn| -> rusqlite::Result<i64> {
                let now = time::now_utc();
                let today = time::today();
                let finalized = (stage == "final").then_some(&today);
                conn.execute(
                    "INSERT INTO scripts (title, body, stage, first_draft_day, finalized_day, created_at, updated_at, pages)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)",
                    (
                        title,
                        body,
                        stage,
                        &today,
                        finalized,
                        &now,
                        crate::core::fountain::Form::stored_pages(false, body),
                    ),
                )?;
                Ok(conn.last_insert_rowid())
            })
            .expect("insert script")
    }

    /// Inserts a sketch note (a card in the board's Ideas column) and returns its id.
    pub fn add_note(&self, text: &str) -> i64 {
        self.db()
            .with(|conn| crate::features::scripts::insert_note(conn, text, false))
            .expect("insert note")
    }

    /// Inserts a show with these scripts in order and returns its id.
    pub fn add_show(&self, name: &str, script_ids: &[i64]) -> i64 {
        self.db()
            .with(|conn| -> rusqlite::Result<i64> {
                conn.execute(
                    "INSERT INTO shows (name, created_at) VALUES (?1, ?2)",
                    (name, time::now_utc()),
                )?;
                let id = conn.last_insert_rowid();
                for (i, s) in script_ids.iter().enumerate() {
                    conn.execute(
                        "INSERT INTO show_scripts (show_id, script_id, position) VALUES (?1, ?2, ?3)",
                        (id, s, i as f64),
                    )?;
                }
                Ok(id)
            })
            .expect("insert show")
    }
}

/// Sends requests through the app with an optional session cookie.
#[derive(Clone)]
pub struct Client {
    router: Router,
    /// The app's public origin, sent as `Origin` on writes (as the browser does).
    origin: String,
    /// Raw `cia_session` token, if signed in.
    pub cookie: Option<String>,
    /// The guest context for clients made by [`TestApp::guest`].
    pub guest: Option<GuestCtx>,
    /// A `User-Agent` to send ([`Client::in_app`]).
    pub user_agent: Option<String>,
}

impl Client {
    pub async fn get(&self, path: &str) -> TestResponse {
        self.send(Method::GET, path, None, None).await
    }

    /// POST `application/x-www-form-urlencoded` (values are percent-encoded).
    pub async fn post_form(&self, path: &str, fields: &[(&str, &str)]) -> TestResponse {
        let body = fields
            .iter()
            .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        self.send(
            Method::POST,
            path,
            Some("application/x-www-form-urlencoded"),
            Some(body),
        )
        .await
    }

    /// A JSON API call like `CIA.api()`: sends `X-CIA: 1` and a same-origin `Origin`.
    pub async fn api(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> TestResponse {
        let body = body.map(|b| b.to_string());
        let ct = body.as_ref().map(|_| "application/json");
        self.send(method, path, ct, body).await
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        ct: Option<&str>,
        body: Option<String>,
    ) -> TestResponse {
        let mut b = Request::builder().method(method.clone()).uri(path);
        if let Some(ct) = ct {
            b = b.header(header::CONTENT_TYPE, ct);
        }
        if method != Method::GET && method != Method::HEAD {
            b = b.header(header::ORIGIN, self.origin.as_str());
        }
        if path.starts_with("/api/") {
            b = b
                .header("x-cia", "1")
                .header(header::ACCEPT, "application/json");
        }
        let req = b
            .body(Body::from(body.unwrap_or_default()))
            .expect("request");
        self.request(req).await
    }

    /// The same client as the Android app sends its requests: with the app's
    /// `User-Agent` marker.
    pub fn in_app(mut self) -> Client {
        self.user_agent = Some("Mozilla/5.0 (Linux; Android 16) ComedyIsArtApp/1.0".into());
        self
    }

    /// Sends a hand-built request, adding only the session cookie, the app's
    /// `User-Agent` (for [`Client::in_app`]) and the peer address.
    pub async fn request(&self, mut req: Request<Body>) -> TestResponse {
        if let Some(ua) = &self.user_agent {
            req.headers_mut().insert(
                header::USER_AGENT,
                HeaderValue::from_str(ua).expect("user agent"),
            );
        }
        if let Some(token) = &self.cookie {
            let v = format!("{}={token}", auth::SESSION_COOKIE);
            req.headers_mut()
                .append(header::COOKIE, HeaderValue::from_str(&v).expect("cookie"));
        }
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
        let res = self.router.clone().oneshot(req).await.expect("infallible");
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .expect("body");
        TestResponse {
            status,
            headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }
}

fn form_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[derive(Debug)]
pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

impl TestResponse {
    /// The body parsed as JSON (panics if it is not JSON).
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.body))
    }

    /// The `Location` header of a redirect.
    pub fn location(&self) -> Option<&str> {
        self.headers
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// True for a 303/302/307 redirect to `to`.
    pub fn redirects_to(&self, to: &str) -> bool {
        self.status.is_redirection() && self.location() == Some(to)
    }

    /// True if the request was refused for lack of the right session: a redirect to
    /// `/signin` or `/g`, or a 401/403.
    pub fn is_denied(&self) -> bool {
        self.redirects_to("/signin")
            || self.redirects_to("/g")
            || self.status == StatusCode::UNAUTHORIZED
            || self.status == StatusCode::FORBIDDEN
    }
}
