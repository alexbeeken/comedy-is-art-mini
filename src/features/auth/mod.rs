//! First-run setup, sign-in with a passkey and then the PIN (or the backup password, or
//! a guest code), sign-out,
//! and the in-memory state behind them (setup-code hash, per-IP rate limiter, WebAuthn
//! challenges). The PIN, the backup password and their lock are in [`credentials`].
//! SPEC section 7.
//!
//! Secrets never touch the database or the log in usable form: the setup code lives
//! only as a SHA-256 in memory, the recovery code, guest codes and session tokens are
//! stored as SHA-256 only, and the password and PIN as salted Argon2id hashes.

pub mod credentials;
pub mod passkeys;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use askama::Template;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use axum_extra::extract::cookie::CookieJar;
use rand::RngExt;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;

use crate::app::AppState;
use crate::core::auth::{
    self, hash_token, hashes_equal, new_token, rate_client, session_cookie, GuestCtx, GuestKind,
    Public, RateClient, SessionScope, Viewer, SESSION_COOKIE,
};
use crate::core::error::{PageError, PageResult};
use crate::core::page::Page;
use crate::core::time;
use credentials::{Hashed, Kind, Outcome};

/// How long a setup code stays valid.
pub const SETUP_CODE_TTL: Duration = Duration::from_secs(15 * 60);
/// Failures per IP before backoff starts.
pub const FREE_FAILURES: u32 = 5;
/// First backoff after the free failures; doubles with each further failure.
pub const BACKOFF_BASE: Duration = Duration::from_secs(1);
/// Longest backoff.
pub const BACKOFF_MAX: Duration = Duration::from_secs(15 * 60);
/// A quiet day forgets an IP's failures.
const FAILURE_MEMORY: Duration = Duration::from_secs(24 * 60 * 60);
/// Above this many tracked IPs, stale entries are pruned.
const LIMITER_PRUNE_AT: usize = 1024;
/// Hard cap on tracked IPs, so a flood of addresses cannot grow memory without bound.
const LIMITER_MAX: usize = 4096;
/// Wrong setup codes, from all clients together, after which the setup code is burned
/// until the app restarts and prints a new one.
pub const SETUP_MAX_FAILURES: u32 = 50;
/// Inputs longer than this are failures without further work (still hashed, see `check_code`).
const MAX_CODE_LEN: usize = 200;

const BAD_CODE: &str = "That code did not work.";
const BAD_SETUP_CODE: &str =
    "That setup code did not work. Check it, or restart the app to print a new one.";
const SETUP_BURNED: &str =
    "Too many wrong setup codes. The code is disabled: restart the app to print a new one.";

// ------------------------------------------------------------------ state

/// In-memory auth state: the setup code's hash and expiry, the rate limiter, and the
/// outstanding passkey challenges.
#[derive(Default)]
pub struct AuthState {
    setup: Mutex<Option<SetupCode>>,
    /// Wrong setup codes since start, from every client together.
    setup_failures: Mutex<u32>,
    limiter: Mutex<HashMap<IpAddr, Failures>>,
    challenges: Mutex<passkeys::Challenges>,
    /// The key sign-in challenges are derived with, and the spent ones (`passkeys`).
    challenge_key: passkeys::ChallengeKey,
    spent_challenges: Mutex<passkeys::Spent>,
}

impl std::fmt::Debug for AuthState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthState").finish_non_exhaustive()
    }
}

struct SetupCode {
    hash: Vec<u8>,
    expires: Instant,
}

struct Failures {
    count: u32,
    last: Instant,
    blocked_until: Option<Instant>,
}

impl AuthState {
    /// Generates a fresh 12-digit setup code valid for `ttl`, keeps only its hash and
    /// expiry, and returns the raw digits (the caller prints them; nothing else may).
    /// Replaces any earlier setup code.
    pub fn issue_setup_code(&self, ttl: Duration) -> String {
        let mut rng = rand::rng();
        let code: String = (0..12)
            .map(|_| char::from(b'0' + rng.random_range(0..10u8)))
            .collect();
        *lock(&self.setup) = Some(SetupCode {
            hash: hash_token(&code),
            expires: Instant::now() + ttl,
        });
        code
    }

    /// Checks a setup code and, if it is right and unexpired, consumes it. Separators
    /// and spaces are ignored. Always false once a code has been used.
    pub fn take_setup_code(&self, input: &str) -> bool {
        let digits: String = input
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .take(MAX_CODE_LEN)
            .collect();
        let given = hash_token(&digits);
        let mut slot = lock(&self.setup);
        let ok = match slot.as_ref() {
            Some(s) => {
                let matches = hashes_equal(&s.hash, &given);
                matches && Instant::now() < s.expires
            }
            None => false,
        };
        if ok {
            *slot = None;
            return true;
        }
        let mut failures = lock(&self.setup_failures);
        *failures = failures.saturating_add(1);
        if *failures == SETUP_MAX_FAILURES && slot.is_some() {
            *slot = None;
            println!(
                "Setup code disabled after {SETUP_MAX_FAILURES} wrong attempts. \
                 Restart the app to print a new one."
            );
        }
        false
    }

    /// True once [`SETUP_MAX_FAILURES`] wrong setup codes have burned the code.
    pub fn setup_burned(&self) -> bool {
        *lock(&self.setup_failures) >= SETUP_MAX_FAILURES
    }

    /// Forgets the setup code (once an owner exists).
    pub fn clear_setup_code(&self) {
        *lock(&self.setup) = None;
    }

    /// `Some(wait)` while `ip` is backing off.
    pub fn blocked_for(&self, ip: IpAddr) -> Option<Duration> {
        let ip = limiter_key(ip);
        let now = Instant::now();
        let map = lock(&self.limiter);
        map.get(&ip)
            .and_then(|f| f.blocked_until)
            .filter(|until| *until > now)
            .map(|until| until - now)
    }

    /// Records a failed attempt from `ip`. After [`FREE_FAILURES`] failures each one
    /// blocks the IP for `BACKOFF_BASE * 2^(n - FREE_FAILURES)`, capped at [`BACKOFF_MAX`].
    pub fn record_failure(&self, ip: IpAddr) {
        let ip = limiter_key(ip);
        let now = Instant::now();
        let mut map = lock(&self.limiter);
        if map.len() >= LIMITER_PRUNE_AT && !map.contains_key(&ip) {
            let blocked = |f: &Failures| f.blocked_until.is_some_and(|u| u > now);
            map.retain(|_, f| blocked(f) || now - f.last < FAILURE_MEMORY);
            // Still full: forget the unblocked address that has been quiet longest. A
            // blocked address is never forgotten, or a flood of fresh addresses would
            // lift its block.
            while map.len() >= LIMITER_MAX {
                let oldest = map
                    .iter()
                    .filter(|(_, f)| !blocked(f))
                    .min_by_key(|(_, f)| f.last)
                    .map(|(k, _)| *k);
                match oldest {
                    Some(k) => map.remove(&k),
                    // Every tracked address is blocked: do not track this one (memory
                    // stays bounded; it is no worse off than a never-seen address).
                    None => return,
                };
            }
        }
        let f = map.entry(ip).or_insert(Failures {
            count: 0,
            last: now,
            blocked_until: None,
        });
        if now - f.last >= FAILURE_MEMORY {
            f.count = 0;
        }
        f.count = f.count.saturating_add(1);
        f.last = now;
        if f.count >= FREE_FAILURES {
            let exp = (f.count - FREE_FAILURES).min(20);
            let wait = BACKOFF_BASE.saturating_mul(1u32 << exp).min(BACKOFF_MAX);
            f.blocked_until = Some(now + wait);
        }
    }

    /// Clears `ip`'s failures after a successful sign-in.
    pub fn record_success(&self, ip: IpAddr) {
        lock(&self.limiter).remove(&limiter_key(ip));
    }

    /// Checked before a credential is: `Some(wait)` refuses the attempt unseen.
    ///
    /// The shared proxy bucket ([`RateClient::shared`]) is never refused up front: it
    /// holds every visitor, so blocking it would let anyone lock the owner out. Its
    /// credentials are always checked, a correct one always gets in, and only wrong ones
    /// are told to wait (see [`AuthState::fail`]). Guessing stays hopeless: long and
    /// guest codes carry over 230 bits, passkeys cannot be forged, and the setup code
    /// burns after [`SETUP_MAX_FAILURES`] wrong tries from all sources.
    pub fn gate(&self, c: RateClient) -> Option<Duration> {
        if c.shared {
            None
        } else {
            self.blocked_for(c.ip)
        }
    }

    /// Records a wrong credential. For the shared bucket, returns the wait to report
    /// instead of the plain "did not work" once it is backing off.
    pub fn fail(&self, c: RateClient) -> Option<Duration> {
        self.record_failure(c.ip);
        if c.shared {
            self.blocked_for(c.ip)
        } else {
            None
        }
    }

    /// Records a correct credential: clears the client's failures, but never the shared
    /// bucket's (the owner getting in must not reset an attacker's count).
    pub fn succeed(&self, c: RateClient) {
        if !c.shared {
            self.record_success(c.ip);
        }
    }

    /// How many addresses the limiter tracks right now (for tests).
    pub fn tracked_ips(&self) -> usize {
        lock(&self.limiter).len()
    }
}

/// The key an address is rate limited under: IPv4 as is (also when IPv4-mapped), IPv6
/// by its /64. One client usually holds a whole /64 and could otherwise rotate through
/// it for unlimited attempts and unbounded limiter memory.
pub fn limiter_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(std::net::Ipv6Addr::from(
                u128::from(v6) & !((1u128 << 64) - 1),
            )),
        },
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `482173901166` → `4821-7390-1166`.
pub fn format_setup_code(code: &str) -> String {
    code.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// Runs once at startup after migrations. With no owner, prints a fresh setup code to
/// stdout (the journal under systemd). The code is never stored or logged elsewhere.
pub fn startup(state: &AppState) {
    if state.owner_exists() {
        return;
    }
    let code = state.auth.issue_setup_code(SETUP_CODE_TTL);
    println!(
        "Setup code: {} (valid 15 minutes). Enter it at {}/setup",
        format_setup_code(&code),
        state.config.public_url
    );
}

// ------------------------------------------------------------------ codes

/// A new recovery code: `cia_` + 43 base62 characters (256 bits). It signs the owner in
/// only while there is no password (after `comedy reset-code`, or on an install from
/// before passwords), and only as far as choosing one.
pub fn new_long_code() -> String {
    new_token("cia_", 43)
}

/// `comedy reset-code`: removes the password (and with it its lock), unlocks the PIN,
/// issues a new recovery code and deletes all owner sessions, in one transaction.
/// Returns the code, or `None` if there is no owner yet. Passkeys and the PIN stay.
pub fn reset_long_code(conn: &Connection) -> rusqlite::Result<Option<String>> {
    let code = new_long_code();
    let tx = conn.unchecked_transaction()?;
    let n = tx.execute(
        "UPDATE auth_owner SET code_hash = ?1 WHERE id = 1",
        [hash_token(&code)],
    )?;
    if n == 0 {
        return Ok(None);
    }
    tx.execute("DELETE FROM auth_secrets WHERE kind = 'password'", [])?;
    tx.execute(
        "UPDATE auth_secrets SET failures = 0, locked_until = NULL",
        [],
    )?;
    auth::delete_sessions(&tx, SessionScope::AllOwner)?;
    tx.commit()?;
    Ok(Some(code))
}

/// Who a sign-in code belongs to. Every candidate hash is compared in constant time and
/// the loop never exits early, so the work done does not depend on which (if any) matched.
/// The owner's recovery code counts only while there is no password.
fn check_code(conn: &Connection, input: &str) -> rusqlite::Result<Option<Viewer>> {
    let input = input.trim();
    let given = hash_token(input);
    let has_password = credentials::is_set(conn, Kind::Password)?;
    let owner_hash: Option<Vec<u8>> = conn
        .query_row("SELECT code_hash FROM auth_owner WHERE id = 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    let mut st = conn.prepare_cached(
        "SELECT id, kind, code_hash FROM guest_codes
         WHERE revoked_at IS NULL AND expires_at > ?1",
    )?;
    let guests = st
        .query_map([time::now_utc()], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut found: Option<Viewer> = None;
    if owner_hash.is_some_and(|h| hashes_equal(&h, &given)) && !has_password {
        found = Some(Viewer::Owner);
    }
    for (id, kind, hash) in &guests {
        if hashes_equal(hash, &given) && found.is_none() {
            found =
                GuestKind::parse(kind).map(|kind| Viewer::Guest(GuestCtx { code_id: *id, kind }));
        }
    }
    if input.is_empty() || input.len() > MAX_CODE_LEN {
        return Ok(None);
    }
    Ok(found)
}

// ------------------------------------------------------------------ routes

/// Largest request body the sign-in, setup and passkey routes read. Their forms are a few
/// fields and a passkey response is a few KB; axum's default would read 2 MiB per request, and
/// a couple of dozen such requests at once would push the service past its 64 MB memory cap.
pub const AUTH_BODY_LIMIT: usize = 64 * 1024;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/signin", get(signin_page).post(signin))
        .route("/setup", get(setup_page).post(setup))
        .route("/signout", post(signout))
        .merge(credentials::router())
        .merge(passkeys::router())
        .layer(DefaultBodyLimit::max(AUTH_BODY_LIMIT))
}

#[derive(Deserialize)]
struct CodeForm {
    #[serde(default)]
    code: String,
}

#[derive(Deserialize)]
struct SetupForm {
    #[serde(default)]
    code: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    confirm: String,
    #[serde(default)]
    pin: String,
    #[serde(default)]
    pin_confirm: String,
}

#[derive(Deserialize)]
struct SigninQuery {
    /// `?password=1`: show the password field in the Android app too.
    #[serde(default)]
    password: Option<String>,
}

fn guest_page(state: &AppState, title: &str) -> Page {
    Page::guest(state, title)
}

pub(super) fn no_store(mut res: Response) -> Response {
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    res
}

pub(super) fn with_status(status: StatusCode, res: PageResult) -> PageResult {
    res.map(|mut r| {
        *r.status_mut() = status;
        r
    })
}

fn wait_message(wait: Duration) -> String {
    let secs = wait.as_secs().max(1);
    if secs < 120 {
        format!("Too many attempts. Try again in {secs} seconds.")
    } else {
        format!(
            "Too many attempts. Try again in {} minutes.",
            secs.div_ceil(60)
        )
    }
}

/// Deletes the session behind the request's cookie, if any.
fn drop_current_session(state: &AppState, jar: &CookieJar) -> rusqlite::Result<()> {
    if let Some(c) = jar.get(SESSION_COOKIE) {
        let token = c.value().to_string();
        state
            .db
            .with(|conn| auth::delete_sessions(conn, SessionScope::Token(&token)))?;
    }
    Ok(())
}

// ---------------------------------------------------------------- sign-in

#[derive(Template)]
#[template(path = "auth/signin.html")]
struct SigninTpl {
    page: Page,
    error: Option<String>,
    /// The password field is offered. The Android app leaves it out once the phone
    /// has its passkey, unless asked for with `?password=1`.
    show_password: bool,
}

fn render_signin(state: &AppState, error: Option<String>, show_password: bool) -> PageResult {
    let html = SigninTpl {
        page: guest_page(state, "Sign in"),
        error,
        show_password,
    }
    .render()?;
    Ok(no_store(Html(html).into_response()))
}

async fn signin_page(
    _: Public,
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SigninQuery>,
) -> PageResult {
    let passkey_only = q.password.is_none()
        && credentials::is_app(&headers)
        && state.db.with(|conn| credentials::phone_ready(conn))?;
    render_signin(&state, None, !passkey_only)
}

/// What the sign-in field held.
enum Entered {
    Guest(GuestCtx),
    /// The password, or the recovery code while there is no password.
    Owner(credentials::First),
    /// Wrong: counts against the client's address like any wrong code.
    Refused(StatusCode, String),
    /// The password is locked. Nothing was checked, so nothing counts: trying again
    /// must not slow this address down for its passkey.
    Locked(String),
}

async fn signin(
    _: Public,
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    jar: CookieJar,
    Form(form): Form<CodeForm>,
) -> PageResult {
    let client = rate_client(&headers, peer, &state.config);
    if let Some(wait) = state.auth.gate(client) {
        return with_status(
            StatusCode::TOO_MANY_REQUESTS,
            render_signin(&state, Some(wait_message(wait)), true),
        );
    }
    let entered = match state.db.with(|conn| check_code(conn, &form.code))? {
        Some(Viewer::Guest(g)) => Entered::Guest(g),
        Some(Viewer::Owner) => Entered::Owner(credentials::First::RecoveryCode),
        None => try_password(&state, &form.code, credentials::device_of(&jar))?,
    };
    let mut first = credentials::First::RecoveryCode;
    let who = match entered {
        Entered::Guest(g) => Viewer::Guest(g),
        Entered::Owner(by) => {
            first = by;
            Viewer::Owner
        }
        Entered::Refused(status, msg) => {
            let (status, msg) = match state.auth.fail(client) {
                Some(wait) => (StatusCode::TOO_MANY_REQUESTS, wait_message(wait)),
                None => (status, msg),
            };
            return with_status(status, render_signin(&state, Some(msg), true));
        }
        Entered::Locked(msg) => {
            return with_status(
                StatusCode::TOO_MANY_REQUESTS,
                render_signin(&state, Some(msg), true),
            );
        }
    };
    state.auth.succeed(client);
    drop_current_session(&state, &jar)?;
    let (token, to) = state
        .db
        .with(|conn| -> rusqlite::Result<(String, &'static str)> {
            match who {
                Viewer::Guest(g) => {
                    conn.execute(
                        "UPDATE guest_codes SET last_used_at = ?1 WHERE id = ?2",
                        (time::now_utc(), g.code_id),
                    )?;
                    Ok((auth::create_session(conn, who)?, "/g"))
                }
                Viewer::Owner => credentials::begin_owner_session(conn, &headers, first),
            }
        })?;
    Ok((jar.add(session_cookie(&state, token)), Redirect::to(to)).into_response())
}

/// Tries a sign-in input that matched no code as the owner's password. Input shaped
/// like a code (`cia_…`, `cg_…`) is never tried, so a mistyped guest code cannot lock
/// the owner's password.
fn try_password(state: &AppState, input: &str, device: Option<&str>) -> rusqlite::Result<Entered> {
    let bad = || Entered::Refused(StatusCode::UNAUTHORIZED, BAD_CODE.into());
    if input.is_empty() || input.len() > MAX_CODE_LEN || credentials::looks_like_code(input.trim())
    {
        return Ok(bad());
    }
    Ok(
        match credentials::check_from(&state.db, Kind::Password, input, device)? {
            Outcome::Ok => Entered::Owner(credentials::First::Password),
            Outcome::Unset => bad(),
            refused @ Outcome::Wrong(_) => Entered::Refused(
                StatusCode::UNAUTHORIZED,
                credentials::password_refusal(refused),
            ),
            refused @ Outcome::Locked(_) => Entered::Locked(credentials::password_refusal(refused)),
        },
    )
}

// ---------------------------------------------------------------- setup

#[derive(Template)]
#[template(path = "auth/setup.html")]
struct SetupTpl {
    page: Page,
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "auth/welcome.html")]
struct WelcomeTpl {
    page: Page,
}

fn render_setup(state: &AppState, error: Option<String>) -> PageResult {
    let html = SetupTpl {
        page: guest_page(state, "Set up"),
        error,
    }
    .render()?;
    Ok(no_store(Html(html).into_response()))
}

async fn setup_page(_: Public, State(state): State<AppState>) -> PageResult {
    if state.owner_exists() {
        return Err(PageError::not_found());
    }
    render_setup(&state, None)
}

async fn setup(
    _: Public,
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    jar: CookieJar,
    Form(form): Form<SetupForm>,
) -> PageResult {
    if state.owner_exists() {
        return Err(PageError::not_found());
    }
    let client = rate_client(&headers, peer, &state.config);
    if let Some(wait) = state.auth.gate(client) {
        return with_status(
            StatusCode::TOO_MANY_REQUESTS,
            render_setup(&state, Some(wait_message(wait))),
        );
    }
    // The password and PIN are looked at first: a bad one must not use up the setup code.
    let pin = form.pin.trim();
    if let Some(problem) = credentials::password_problem(&form.password, &form.confirm)
        .or_else(|| credentials::pin_problem(pin, form.pin_confirm.trim()))
    {
        return with_status(
            StatusCode::UNPROCESSABLE_ENTITY,
            render_setup(&state, Some(problem)),
        );
    }
    if !state.auth.take_setup_code(&form.code) {
        let wait = state.auth.fail(client);
        let (status, msg) = if state.auth.setup_burned() {
            (StatusCode::UNAUTHORIZED, SETUP_BURNED.into())
        } else if let Some(wait) = wait {
            (StatusCode::TOO_MANY_REQUESTS, wait_message(wait))
        } else {
            (StatusCode::UNAUTHORIZED, BAD_SETUP_CODE.into())
        };
        return with_status(status, render_setup(&state, Some(msg)));
    }
    state.auth.succeed(client);
    // Nobody is shown this code: the password is the way in. `comedy reset-code`
    // issues a usable one.
    let code = new_long_code();
    let hashed = Hashed::new(&form.password);
    let hashed_pin = Hashed::new(pin);
    let token = state.db.with(|conn| -> rusqlite::Result<Option<String>> {
        let tx = conn.unchecked_transaction()?;
        let now = time::now_utc();
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO auth_owner (id, code_hash, created_at) VALUES (1, ?1, ?2)",
            (hash_token(&code), &now),
        )?;
        if inserted == 0 {
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO settings (key, value) VALUES ('setup_done', ?1)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [&now],
        )?;
        hashed.save(&tx, Kind::Password)?;
        hashed_pin.save(&tx, Kind::Pin)?;
        let token = auth::create_session(&tx, Viewer::Owner)?;
        tx.commit()?;
        Ok(Some(token))
    })?;
    let Some(token) = token else {
        // Someone else finished setup first.
        return Err(PageError::not_found());
    };
    state.auth.clear_setup_code();
    state.owner_exists();
    let html = WelcomeTpl {
        page: guest_page(&state, "You are the owner"),
    }
    .render()?;
    Ok(no_store(
        (jar.add(session_cookie(&state, token)), Html(html)).into_response(),
    ))
}

// ---------------------------------------------------------------- sign-out

async fn signout(_: Public, State(state): State<AppState>, jar: CookieJar) -> PageResult {
    drop_current_session(&state, &jar)?;
    // Signing out also ends this device's day without the PIN.
    state
        .db
        .with(|conn| credentials::forget_pin_grant(conn, &jar))?;
    Ok((
        jar.remove(auth::clear_session_cookie())
            .remove(credentials::clear_pin_cookie()),
        Redirect::to("/signin"),
    )
        .into_response())
}
