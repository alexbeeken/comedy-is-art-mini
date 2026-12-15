//! Sessions and the `Owner` / `Viewer` / `Public` extractors (SPEC section 4).
//!
//! Every handler takes exactly one of these. A missing or invalid session sends pages
//! to `/signin` (303) and gives `/api/*` a 401. A guest session on an owner route goes
//! to `/g` (pages) or gets 403 (API).

use std::net::{IpAddr, SocketAddr};

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use base64::Engine;
use rand::RngExt;
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::app::AppState;
use crate::core::db;
use crate::core::error::ApiError;
use crate::core::time;

pub const SESSION_COOKIE: &str = "cia_session";
pub const OWNER_SESSION_DAYS: i64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestKind {
    Tech,
    Cowriter,
    Cast,
}

impl GuestKind {
    /// The value stored in `guest_codes.kind` and `sessions.role`.
    pub fn as_str(self) -> &'static str {
        match self {
            GuestKind::Tech => "tech",
            GuestKind::Cowriter => "cowriter",
            GuestKind::Cast => "cast",
        }
    }

    pub fn parse(s: &str) -> Option<GuestKind> {
        match s {
            "tech" => Some(GuestKind::Tech),
            "cowriter" => Some(GuestKind::Cowriter),
            "cast" => Some(GuestKind::Cast),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuestCtx {
    pub code_id: i64,
    pub kind: GuestKind,
}

/// Anyone signed in: the owner or a guest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Viewer {
    Owner,
    Guest(GuestCtx),
}

/// A valid owner session.
#[derive(Clone, Copy, Debug)]
pub struct Owner;

/// No session needed. Only for `/signin`, `/setup`, `/static`, `/healthz`.
#[derive(Clone, Copy, Debug)]
pub struct Public;

// ------------------------------------------------------------------ tokens

/// SHA-256 of a token or code. Only this is ever stored.
pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// `prefix` followed by `len` random base62 characters, e.g. `new_token("cia_", 43)`
/// for the owner's long code or `new_token("cg_", 40)` for a guest code.
pub fn new_token(prefix: &str, len: usize) -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut rng = rand::rng();
    let mut s = String::with_capacity(prefix.len() + len);
    s.push_str(prefix);
    for _ in 0..len {
        s.push(ALPHABET[rng.random_range(0..ALPHABET.len())] as char);
    }
    s
}

/// A session cookie value: 32 random bytes, base64url without padding.
pub fn new_session_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Constant-time comparison of two hashes.
pub fn hashes_equal(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

// ------------------------------------------------------------------ sessions

/// Inserts a session for `who` and returns the raw token for the cookie.
/// Owner sessions last 30 days; guest sessions end when their code expires.
pub fn create_session(conn: &Connection, who: Viewer) -> rusqlite::Result<String> {
    let token = new_session_token();
    let now = time::now_utc();
    let (role, code_id, expires_at) = match who {
        Viewer::Owner => (
            "owner",
            None,
            time::fmt_utc(chrono::Utc::now() + chrono::Duration::days(OWNER_SESSION_DAYS)),
        ),
        Viewer::Guest(g) => {
            let expires: String = conn.query_row(
                "SELECT expires_at FROM guest_codes WHERE id = ?1",
                [g.code_id],
                |r| r.get(0),
            )?;
            (g.kind.as_str(), Some(g.code_id), expires)
        }
    };
    conn.execute(
        "INSERT INTO sessions (token_hash, role, guest_code_id, created_at, expires_at, last_seen_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?4)",
        (hash_token(&token), role, code_id, &now, expires_at),
    )?;
    Ok(token)
}

/// Which sessions [`delete_sessions`] removes.
#[derive(Clone, Copy, Debug)]
pub enum SessionScope<'a> {
    /// The session with this raw cookie token (sign out).
    Token(&'a str),
    /// Every owner session (sign out everywhere, `reset-code`).
    AllOwner,
    /// Every session of one guest code (revoke).
    GuestCode(i64),
}

pub fn delete_sessions(conn: &Connection, scope: SessionScope) -> rusqlite::Result<usize> {
    match scope {
        SessionScope::Token(t) => conn.execute(
            "DELETE FROM sessions WHERE token_hash = ?1",
            [hash_token(t)],
        ),
        SessionScope::AllOwner => {
            // Signing out everywhere also ends every device's day without the PIN
            // (`features::auth::credentials`, `pin_grants`).
            conn.execute("DELETE FROM pin_grants", [])?;
            // ...and forgets every known device (`auth_devices`).
            conn.execute("DELETE FROM auth_devices", [])?;
            conn.execute("DELETE FROM sessions WHERE role = 'owner'", [])
        }
        SessionScope::GuestCode(id) => {
            conn.execute("DELETE FROM sessions WHERE guest_code_id = ?1", [id])
        }
    }
}

/// Resolves a raw session token to its viewer, if the session (and for guests, the
/// code) is still valid. A pending session, one that still owes its PIN or a password
/// (`features::auth::credentials`), is nobody yet.
pub fn lookup_session(conn: &Connection, token: &str) -> rusqlite::Result<Option<Viewer>> {
    let now = time::now_utc();
    let hash = hash_token(token);
    let row: Option<(String, Option<i64>, String)> = db::one(
        conn,
        "SELECT s.role, s.guest_code_id, s.last_seen_at FROM sessions s
             LEFT JOIN guest_codes g ON g.id = s.guest_code_id
             WHERE s.token_hash = ?1 AND s.expires_at > ?2 AND s.pending IS NULL
               AND (s.role = 'owner'
                    OR (g.id IS NOT NULL AND g.revoked_at IS NULL AND g.expires_at > ?2))",
        (&hash, &now),
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()?;
    let Some((role, code_id, last_seen)) = row else {
        return Ok(None);
    };
    // Touch last_seen_at at most every 10 minutes to spare the SD card.
    let stale = time::fmt_utc(chrono::Utc::now() - chrono::Duration::minutes(10));
    if last_seen < stale {
        conn.execute(
            "UPDATE sessions SET last_seen_at = ?1 WHERE token_hash = ?2",
            (&now, &hash),
        )?;
    }
    Ok(match (role.as_str(), code_id) {
        ("owner", _) => Some(Viewer::Owner),
        (kind, Some(code_id)) => {
            GuestKind::parse(kind).map(|kind| Viewer::Guest(GuestCtx { code_id, kind }))
        }
        _ => None,
    })
}

/// The `cia_session` cookie: HttpOnly, SameSite=Lax, Path=/, Secure on https, and a
/// 30-day Max-Age so a 30-day owner session outlives a browser restart. The server-side
/// expiry still rules: a guest session ends with its code whatever the cookie says.
pub fn session_cookie(state: &AppState, token: String) -> Cookie<'static> {
    // `Max-Age` is parsed rather than set so the `time` crate need not be a dependency.
    // The token is base64url, so it cannot break out of the cookie value.
    let max_age = OWNER_SESSION_DAYS * 24 * 60 * 60;
    let mut c = Cookie::parse(format!("{SESSION_COOKIE}={token}; Max-Age={max_age}"))
        .unwrap_or_else(|_| Cookie::new(SESSION_COOKIE, token));
    c.set_http_only(true);
    c.set_same_site(SameSite::Lax);
    c.set_path("/");
    c.set_secure(state.config.secure_cookies());
    c
}

/// A cookie that clears `cia_session` (add it to a `CookieJar` response).
pub fn clear_session_cookie() -> Cookie<'static> {
    let mut c = Cookie::from(SESSION_COOKIE);
    c.set_path("/");
    c
}

/// The last `X-Forwarded-For` entry, if it is an IP address. Earlier entries are
/// client-supplied and never looked at.
fn forwarded_for(headers: &HeaderMap) -> Option<IpAddr> {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse().ok())
}

/// Client IP for rate limiting: behind a loopback proxy (Caddy, nginx) the last
/// `X-Forwarded-For` entry if it parses as an IP, otherwise the peer address.
pub fn client_ip(headers: &HeaderMap, peer: SocketAddr) -> IpAddr {
    if peer.ip().is_loopback() {
        if let Some(ip) = forwarded_for(headers) {
            return ip;
        }
    }
    peer.ip()
}

/// Who a sign-in attempt is rate limited as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateClient {
    /// The limiter key ([`client_ip`]).
    pub ip: IpAddr,
    /// True when the real client is unknown: a loopback peer with no usable
    /// `X-Forwarded-For` while the public URL says a proxy is in front. Every visitor
    /// then lands in this one bucket, so it must never shut out a correct credential
    /// (`features::auth` checks the credential first for a shared bucket).
    pub shared: bool,
}

static WARNED_NO_XFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [`client_ip`] plus whether the result is the shared proxy bucket. The first time a
/// shared bucket is seen, logs a warning that the proxy must set `X-Forwarded-For`.
pub fn rate_client(
    headers: &HeaderMap,
    peer: SocketAddr,
    config: &crate::app::Config,
) -> RateClient {
    let ip = client_ip(headers, peer);
    let shared =
        peer.ip().is_loopback() && forwarded_for(headers).is_none() && config.behind_proxy();
    if shared && !WARNED_NO_XFF.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!(
            "warning: a sign-in request came from the local proxy without a usable \
             X-Forwarded-For header, so every visitor shares one rate-limit bucket. \
             Configure the reverse proxy to set it (nginx: \
             `proxy_set_header X-Forwarded-For $remote_addr;`). See docs/INSTALL.md."
        );
    }
    RateClient { ip, shared }
}

// ------------------------------------------------------------------ extractors

fn is_api(parts: &Parts) -> bool {
    parts.uri.path().starts_with("/api/")
}

fn session_viewer(parts: &Parts, state: &AppState) -> Result<Option<Viewer>, ApiError> {
    let jar = CookieJar::from_headers(&parts.headers);
    let Some(token) = jar.get(SESSION_COOKIE).map(|c| c.value().to_string()) else {
        return Ok(None);
    };
    Ok(state.db.with(|conn| lookup_session(conn, &token))?)
}

/// Why an extractor refused a request.
#[derive(Debug)]
pub enum AuthRejection {
    SignIn { api: bool },
    GuestOnOwnerRoute { api: bool },
    Error(ApiError),
}

impl IntoResponse for AuthRejection {
    fn into_response(self) -> Response {
        match self {
            AuthRejection::SignIn { api: true } => ApiError::unauthorized().into_response(),
            AuthRejection::SignIn { api: false } => Redirect::to("/signin").into_response(),
            AuthRejection::GuestOnOwnerRoute { api: true } => ApiError::forbidden().into_response(),
            AuthRejection::GuestOnOwnerRoute { api: false } => Redirect::to("/g").into_response(),
            AuthRejection::Error(e) => e.into_response(),
        }
    }
}

impl FromRequestParts<AppState> for Viewer {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(v) = parts.extensions.get::<Viewer>() {
            return Ok(*v);
        }
        match session_viewer(parts, state).map_err(AuthRejection::Error)? {
            Some(v) => {
                parts.extensions.insert(v);
                Ok(v)
            }
            None => Err(AuthRejection::SignIn { api: is_api(parts) }),
        }
    }
}

impl FromRequestParts<AppState> for Owner {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match Viewer::from_request_parts(parts, state).await? {
            Viewer::Owner => Ok(Owner),
            Viewer::Guest(_) => Err(AuthRejection::GuestOnOwnerRoute { api: is_api(parts) }),
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Public {
    type Rejection = StatusCode;

    async fn from_request_parts(_: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Public)
    }
}

// ------------------------------------------------------------------ guest access

/// Guest access rules (SPEC section 7, guests). Every guest check goes through here.
///
/// - Tech and cast: unarchived scripts in the code's show that are Ready, or that were Ready
///   and moved back (they then see the last Ready text, `ready_text`).
/// - Cowriter: the scripts picked for the code, any column but Ideas, unarchived. While a
///   script is a note again (Ideas) it is unavailable to everyone.
/// - Expired or revoked codes: nothing.
/// - The owner can read everything (handlers still 404 on missing rows).
pub mod access {
    use rusqlite::{Connection, OptionalExtension};

    use super::{GuestCtx, GuestKind, Viewer};
    use crate::core::time;

    /// The show a valid code is tied to, or `None` if the code is expired, revoked or missing.
    fn live_code(conn: &Connection, g: &GuestCtx) -> rusqlite::Result<Option<Option<i64>>> {
        conn.query_row(
            "SELECT show_id FROM guest_codes
             WHERE id = ?1 AND kind = ?2 AND revoked_at IS NULL AND expires_at > ?3",
            (g.code_id, g.kind.as_str(), time::now_utc()),
            |r| r.get(0),
        )
        .optional()
    }

    /// Script ids the guest may open, in show order (tech, cast) or id order (cowriter).
    pub fn scripts_for_guest(conn: &Connection, g: &GuestCtx) -> rusqlite::Result<Vec<i64>> {
        let Some(show_id) = live_code(conn, g)? else {
            return Ok(Vec::new());
        };
        let mut ids = Vec::new();
        match g.kind {
            GuestKind::Tech | GuestKind::Cast => {
                let Some(show_id) = show_id else {
                    return Ok(ids);
                };
                let mut st = conn.prepare(
                    "SELECT s.id FROM show_scripts ss JOIN scripts s ON s.id = ss.script_id
                     WHERE ss.show_id = ?1 AND s.archived_at IS NULL
                       AND (s.col = 'ready' OR (s.col <> 'ideas' AND s.ready_snapshot_id IS NOT NULL))
                     ORDER BY ss.position, s.id",
                )?;
                for id in st.query_map([show_id], |r| r.get(0))? {
                    ids.push(id?);
                }
            }
            GuestKind::Cowriter => {
                let mut st = conn.prepare(
                    "SELECT s.id FROM guest_code_scripts gs JOIN scripts s ON s.id = gs.script_id
                     WHERE gs.guest_code_id = ?1 AND s.archived_at IS NULL AND s.col <> 'ideas'
                     ORDER BY s.id",
                )?;
                for id in st.query_map([g.code_id], |r| r.get(0))? {
                    ids.push(id?);
                }
            }
        }
        Ok(ids)
    }

    /// The text tech and cast guests see: the live script while it is Ready, else the copy
    /// taken when it last left Ready. `None` when there is neither (never Ready, or a note).
    pub fn ready_text(conn: &Connection, script_id: i64) -> rusqlite::Result<Option<ReadyText>> {
        conn.query_row(
            "SELECT CASE WHEN s.col = 'ready' THEN s.title ELSE n.title END,
                    CASE WHEN s.col = 'ready' THEN s.body ELSE n.body END,
                    CASE WHEN s.col = 'ready' THEN s.version ELSE n.version END,
                    CASE WHEN s.col = 'ready' THEN s.is_bit ELSE n.is_bit END
             FROM scripts s LEFT JOIN script_snapshots n ON n.id = s.ready_snapshot_id
             WHERE s.id = ?1 AND s.archived_at IS NULL
               AND (s.col = 'ready' OR (s.col <> 'ideas' AND n.id IS NOT NULL))",
            [script_id],
            |r| {
                Ok(ReadyText {
                    title: r.get(0)?,
                    body: r.get(1)?,
                    version: r.get(2)?,
                    is_bit: r.get(3)?,
                })
            },
        )
        .optional()
    }

    pub struct ReadyText {
        pub title: String,
        pub body: String,
        pub version: i64,
        /// The text is a bit (`fountain::Form::of`), as it was when this text was current.
        pub is_bit: bool,
    }

    pub fn can_read_script(
        conn: &Connection,
        who: &Viewer,
        script_id: i64,
    ) -> rusqlite::Result<bool> {
        match who {
            Viewer::Owner => Ok(true),
            Viewer::Guest(g) => Ok(scripts_for_guest(conn, g)?.contains(&script_id)),
        }
    }

    /// Tech and cast guests may open their own show; cowriters no show.
    pub fn can_read_show(conn: &Connection, who: &Viewer, show_id: i64) -> rusqlite::Result<bool> {
        match who {
            Viewer::Owner => Ok(true),
            Viewer::Guest(g) => match g.kind {
                GuestKind::Cowriter => Ok(false),
                GuestKind::Tech | GuestKind::Cast => {
                    Ok(live_code(conn, g)?.flatten() == Some(show_id))
                }
            },
        }
    }
}
