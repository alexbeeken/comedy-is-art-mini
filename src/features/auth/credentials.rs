//! The owner's PIN and backup password: how they are stored, the lock that follows
//! a wrong one, the sign-in steps that can come after a first factor, and the pages
//! that set and change them. SPEC section 7.
//!
//! - Both are stored as Argon2id hashes with their own salt (`auth_secrets`).
//! - **The lock.** A wrong password locks password sign-in, and a wrong PIN locks the
//!   PIN, for one hour; each further wrong one in a row locks for an hour longer (2, 3,
//!   …). While locked nothing is checked, so an attempt costs nothing and counts for
//!   nothing. A right entry clears the count. The lock lives in the database and so
//!   survives a restart; `comedy reset-code` clears it.
//! - **Steps.** Signing in is a passkey, then the PIN. The password is the backup for
//!   when no passkey is at hand, and the PIN follows it too: neither is enough alone.
//!   (A forgotten PIN is replaced with `comedy reset-code`, whose recovery code owes no
//!   PIN.) After the first factor a step may be owed: the PIN, then finishing setup
//!   if the owner still lacks a password or a PIN. Until the steps are done the session
//!   is *pending*: it opens only its step's page.
//! - **Known devices.** The password field is public, so anyone can start its lock. A
//!   device that has held an owner session keeps a token in its `cia_device` cookie
//!   (`auth_devices` stores its hash) and its wrong passwords are counted there, not
//!   against the shared lock: a stranger cannot lock the owner's own devices out of
//!   the password, and every device still gets the same hour-per-failure lock.
//! - **The PIN once a day.** A right PIN after a passkey leaves a *grant* on that
//!   device: a random token in the `cia_pin` cookie, stored here only as its hash
//!   (`pin_grants`) with the passkey that signed in. For [`PIN_GRANT_HOURS`] from the
//!   moment the PIN was typed, never extended, the same passkey on the same device
//!   signs in without the PIN step, provided the passkey verified the user (fingerprint,
//!   face or screen lock) and the PIN is not locked. Nothing the client says decides
//!   this; only a stored grant does. A wrong PIN, a new PIN or password, and signing out
//!   everywhere end every grant; signing out ends that device's; removing a passkey
//!   ends that passkey's.

use std::time::Duration;

use askama::Template;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect};
use axum::routing::get;
use axum::{Form, Router};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;

use super::{no_store, with_status};
use crate::app::AppState;
use crate::core::auth::{
    self, hash_token, hashes_equal, new_session_token, Owner, Public, Viewer, OWNER_SESSION_DAYS,
    SESSION_COOKIE,
};
use crate::core::db::Db;
use crate::core::error::PageResult;
use crate::core::page::{render, Page};
use crate::core::time;

/// Argon2id memory in KiB for a newly stored password or PIN (19 MiB with 2 passes is
/// the OWASP baseline). One hash runs at a time, and the app's own few MB plus this
/// stay well inside the Pi's 64 MB service limit. A secret stored at another cost is
/// hashed again at this one the next time it is entered right ([`check_from`]).
pub const MEM_KIB: u32 = 19 * 1024;
/// Argon2id passes.
pub const PASSES: u32 = 2;
/// Shortest password that can be newly chosen. One chosen earlier, when 8 was enough,
/// keeps working: sign-in never looks at this.
pub const PASSWORD_MIN: usize = 12;
/// The cookie naming a device the owner has been signed in on ([`remember_device`]).
pub const DEVICE_COOKIE: &str = "cia_device";
/// How long a device is remembered (the longest a browser keeps a cookie).
pub const DEVICE_DAYS: i64 = 400;
/// Devices remembered at most; the oldest are forgotten beyond this.
pub const MAX_DEVICES: i64 = 50;
/// Longest password (and the longest sign-in input that is looked at).
pub const PASSWORD_MAX: usize = 200;
/// A PIN is this many digits.
pub const PIN_MIN: usize = 4;
pub const PIN_MAX: usize = 8;
/// How long a pending session may wait for its step.
pub const PENDING_MINUTES: i64 = 10;
/// The cookie holding a device's PIN grant.
pub const PIN_COOKIE: &str = "cia_pin";
/// How long after the PIN was typed a passkey signs in without it on that device.
pub const PIN_GRANT_HOURS: i64 = 24;
/// The Android app adds this to its `User-Agent`.
pub const APP_USER_AGENT: &str = "ComedyIsArtApp/";

/// True when the request comes from the Android app. This only picks what to show (the
/// phone's own passkey, its setup in Settings); it decides nothing about access.
pub fn is_app(headers: &HeaderMap) -> bool {
    headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ua| ua.contains(APP_USER_AGENT))
}

// ------------------------------------------------------------------ secrets

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Password,
    Pin,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Password => "password",
            Kind::Pin => "pin",
        }
    }
}

fn derive(input: &str, salt: &[u8], mem_kib: u32, passes: u32) -> Option<[u8; 32]> {
    let params = argon2::Params::new(mem_kib, passes, 1, Some(32)).ok()?;
    let hasher = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut out = [0u8; 32];
    hasher
        .hash_password_into(input.as_bytes(), salt, &mut out)
        .ok()?;
    Some(out)
}

/// A freshly hashed password or PIN, ready to [`Hashed::save`]. Hashing is slow on
/// purpose, so it happens here, outside any database lock.
pub struct Hashed {
    salt: [u8; 16],
    hash: [u8; 32],
    mem_kib: u32,
    passes: u32,
}

impl Hashed {
    pub fn new(input: &str) -> Hashed {
        Hashed::with_cost(input, MEM_KIB, PASSES)
    }

    /// Like [`Hashed::new`] with another cost (tests use a cheap one).
    pub fn with_cost(input: &str, mem_kib: u32, passes: u32) -> Hashed {
        let mut salt = [0u8; 16];
        rand::fill(&mut salt);
        let hash = derive(input, &salt, mem_kib, passes).expect("valid Argon2 parameters");
        Hashed {
            salt,
            hash,
            mem_kib,
            passes,
        }
    }

    /// Stores this as the owner's `kind`, replacing any earlier one and clearing its lock.
    pub fn save(&self, conn: &Connection, kind: Kind) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO auth_secrets (kind, salt, hash, mem_kib, passes, failures, locked_until, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, ?6)
             ON CONFLICT (kind) DO UPDATE SET salt = excluded.salt, hash = excluded.hash,
               mem_kib = excluded.mem_kib, passes = excluded.passes, failures = 0,
               locked_until = NULL, updated_at = excluded.updated_at",
            (
                kind.as_str(),
                &self.salt[..],
                &self.hash[..],
                self.mem_kib,
                self.passes,
                time::now_utc(),
            ),
        )?;
        if kind == Kind::Pin {
            // A new PIN has not been typed at a sign-in anywhere yet.
            end_pin_grants(conn)?;
        }
        Ok(())
    }
}

/// Whether the owner has a password / a PIN.
pub fn is_set(conn: &Connection, kind: Kind) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM auth_secrets WHERE kind = ?1)",
        [kind.as_str()],
        |r| r.get(0),
    )
}

fn remaining(locked_until: Option<&str>) -> Option<Duration> {
    let until = time::parse_utc(locked_until?)?;
    (until - chrono::Utc::now())
        .to_std()
        .ok()
        .filter(|d| !d.is_zero())
}

/// `Some(wait)` while `kind` is locked.
pub fn locked_for(conn: &Connection, kind: Kind) -> rusqlite::Result<Option<Duration>> {
    let until: Option<Option<String>> = conn
        .query_row(
            "SELECT locked_until FROM auth_secrets WHERE kind = ?1",
            [kind.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(remaining(until.flatten().as_deref()))
}

/// What [`check`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Right. The failure count is cleared.
    Ok,
    /// Wrong. It is now locked for this long.
    Wrong(Duration),
    /// Locked: nothing was checked or counted. This long remains.
    Locked(Duration),
    /// The owner has no such secret.
    Unset,
}

/// Checks `input` against the owner's `kind` and applies the lock.
///
/// The failure is written down *before* the slow hash is computed and taken back if
/// the input turns out right. Requests racing each other therefore meet the lock, so a
/// burst of guesses still gets exactly one checked.
pub fn check(db: &Db, kind: Kind, input: &str) -> rusqlite::Result<Outcome> {
    check_from(db, kind, input, None)
}

/// [`check`] for a request that may come from a known device: `device` is its
/// `cia_device` cookie value, if it sent one. A password tried from a device in
/// `auth_devices` is counted and locked there, on that device alone; everything else
/// (no cookie, an unknown one, the PIN) uses the secret's own shared lock.
///
/// A right entry stored at an older cost is hashed again at [`MEM_KIB`] / [`PASSES`].
pub fn check_from(
    db: &Db,
    kind: Kind,
    input: &str,
    device: Option<&str>,
) -> rusqlite::Result<Outcome> {
    type Stored = (Vec<u8>, Vec<u8>, u32, u32);
    /// The stored secret, the lock this try earned, and the known device it counts on.
    type Reserved = (Stored, Duration, Option<Vec<u8>>);
    let device = device.filter(|_| kind == Kind::Password).map(hash_token);
    let reserved = db.with(|conn| -> rusqlite::Result<Result<Reserved, Outcome>> {
        let tx = conn.transaction()?;
        let row = tx
            .query_row(
                "SELECT salt, hash, mem_kib, passes, failures, locked_until
                 FROM auth_secrets WHERE kind = ?1",
                [kind.as_str()],
                |r| {
                    Ok((
                        (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?),
                        r.get::<_, i64>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((stored, mut failures, mut locked_until)) = row else {
            return Ok(Err(Outcome::Unset));
        };
        // A known device answers for its own wrong tries only.
        let mut known = None;
        if let Some(hash) = device {
            let own: Option<(i64, Option<String>)> = tx
                .query_row(
                    "SELECT failures, locked_until FROM auth_devices WHERE token_hash = ?1",
                    [&hash],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some(own) = own {
                (failures, locked_until) = own;
                known = Some(hash);
            }
        }
        if let Some(wait) = remaining(locked_until.as_deref()) {
            return Ok(Err(Outcome::Locked(wait)));
        }
        let failures = (failures + 1).clamp(1, 10_000);
        let until = time::fmt_utc(chrono::Utc::now() + chrono::Duration::hours(failures));
        match &known {
            Some(hash) => tx.execute(
                "UPDATE auth_devices SET failures = ?1, locked_until = ?2 WHERE token_hash = ?3",
                (failures, until, hash),
            )?,
            None => tx.execute(
                "UPDATE auth_secrets SET failures = ?1, locked_until = ?2 WHERE kind = ?3",
                (failures, until, kind.as_str()),
            )?,
        };
        tx.commit()?;
        let wait = Duration::from_secs(failures as u64 * 60 * 60);
        Ok(Ok((stored, wait, known)))
    })?;
    let ((salt, hash, mem_kib, passes), wait, known) = match reserved {
        Ok(r) => r,
        Err(outcome) => return Ok(outcome),
    };
    let right =
        derive(input, &salt, mem_kib, passes).is_some_and(|given| hashes_equal(&given, &hash));
    if !right {
        if kind == Kind::Pin {
            // Whoever holds a passkey and guesses at the PIN: every device asks again.
            db.with(|conn| end_pin_grants(conn))?;
        }
        return Ok(Outcome::Wrong(wait));
    }
    // Stored at an older cost: hash it again at today's, now that the input is at hand.
    let stronger = ((mem_kib, passes) != (MEM_KIB, PASSES)).then(|| Hashed::new(input));
    db.with(|conn| -> rusqlite::Result<()> {
        match &known {
            Some(device) => conn.execute(
                "UPDATE auth_devices SET failures = 0, locked_until = NULL WHERE token_hash = ?1",
                [device],
            )?,
            None => conn.execute(
                "UPDATE auth_secrets SET failures = 0, locked_until = NULL WHERE kind = ?1",
                [kind.as_str()],
            )?,
        };
        if let Some(h) = &stronger {
            // Only over the very hash that was just checked: a secret changed meanwhile
            // stays as it was set.
            conn.execute(
                "UPDATE auth_secrets SET salt = ?1, hash = ?2, mem_kib = ?3, passes = ?4
                 WHERE kind = ?5 AND hash = ?6",
                (
                    &h.salt[..],
                    &h.hash[..],
                    h.mem_kib,
                    h.passes,
                    kind.as_str(),
                    &hash,
                ),
            )?;
        }
        Ok(())
    })?;
    Ok(Outcome::Ok)
}

/// `1 hour`, `2 hours 5 minutes`, `12 minutes` (rounded up to the minute).
pub fn wait_text(wait: Duration) -> String {
    let minutes = wait.as_secs().div_ceil(60).max(1);
    let (h, m) = (minutes / 60, minutes % 60);
    let unit = |n: u64, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    match (h, m) {
        (0, m) => unit(m, "minute"),
        (h, 0) => unit(h, "hour"),
        (h, m) => format!("{} {}", unit(h, "hour"), unit(m, "minute")),
    }
}

/// The message for a wrong or locked password on the sign-in page.
pub fn password_refusal(outcome: Outcome) -> String {
    match outcome {
        Outcome::Wrong(wait) => format!(
            "That password did not work. Password sign-in is now locked for {}, and your passkey keeps working.",
            wait_text(wait)
        ),
        Outcome::Locked(wait) => format!(
            "Password sign-in is locked. Try again in {}, or use a passkey.",
            wait_text(wait)
        ),
        Outcome::Ok | Outcome::Unset => "That code did not work.".into(),
    }
}

fn pin_refusal(outcome: Outcome) -> String {
    match outcome {
        Outcome::Wrong(wait) => format!(
            "That PIN did not work. The PIN is now locked for {}.",
            wait_text(wait)
        ),
        Outcome::Locked(wait) => {
            format!("The PIN is locked. Try again in {}.", wait_text(wait))
        }
        Outcome::Ok | Outcome::Unset => "That PIN did not work.".into(),
    }
}

/// 401 for a wrong entry, 429 while locked.
fn refusal_status(outcome: Outcome) -> StatusCode {
    match outcome {
        Outcome::Locked(_) => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::UNAUTHORIZED,
    }
}

/// A sign-in input that is a code by its shape (`cia_…`, `cg_…`). Such input is never
/// tried as the password, so a guest mistyping a guest code cannot lock the owner out,
/// and for the same reason a password may not start this way.
pub fn looks_like_code(input: &str) -> bool {
    input.starts_with("cia_") || input.starts_with("cg_")
}

/// Why a new password is not acceptable, if it is not.
pub fn password_problem(password: &str, confirm: &str) -> Option<String> {
    let n = password.chars().count();
    if n < PASSWORD_MIN {
        Some(format!(
            "Choose a password of at least {PASSWORD_MIN} characters."
        ))
    } else if n > PASSWORD_MAX || password.len() > 4 * PASSWORD_MAX {
        Some(format!(
            "A password can be at most {PASSWORD_MAX} characters."
        ))
    } else if looks_like_code(password) {
        Some("A password cannot start with cia_ or cg_ (those are codes).".into())
    } else if too_plain(password) {
        Some(
            "Choose a password that is harder to guess: not only digits, and not one \
             character repeated."
                .into(),
        )
    } else if password != confirm {
        Some("The two passwords are not the same.".into())
    } else {
        None
    }
}

/// True for a password a guesser would try early whatever its length: only digits (a
/// phone number, a date), or fewer than four different characters.
fn too_plain(password: &str) -> bool {
    let mut distinct: Vec<char> = password.chars().collect();
    distinct.sort_unstable();
    distinct.dedup();
    distinct.len() < 4 || password.chars().all(|c| c.is_ascii_digit())
}

/// True for 4 to 8 ASCII digits.
pub fn pin_shaped(pin: &str) -> bool {
    (PIN_MIN..=PIN_MAX).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

pub fn pin_problem(pin: &str, confirm: &str) -> Option<String> {
    if !pin_shaped(pin) {
        Some(format!("A PIN is {PIN_MIN} to {PIN_MAX} digits."))
    } else if pin != confirm {
        Some("The two PINs are not the same.".into())
    } else {
        None
    }
}

/// True once the Android app has what it signs in with: a PIN and the phone's passkey.
pub fn phone_ready(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM auth_secrets WHERE kind = 'pin')
            AND EXISTS (SELECT 1 FROM passkeys WHERE phone = 1)",
        [],
        |r| r.get(0),
    )
}

/// What Settings shows about the password and the phone.
#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub has_password: bool,
    pub has_pin: bool,
    pub has_phone_passkey: bool,
    /// "1 hour 12 minutes" while password sign-in is locked.
    pub password_locked: Option<String>,
    /// The same for the PIN.
    pub pin_locked: Option<String>,
}

pub fn summary(conn: &Connection) -> rusqlite::Result<Summary> {
    Ok(Summary {
        has_password: is_set(conn, Kind::Password)?,
        has_pin: is_set(conn, Kind::Pin)?,
        has_phone_passkey: conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM passkeys WHERE phone = 1)",
            [],
            |r| r.get(0),
        )?,
        password_locked: locked_for(conn, Kind::Password)?.map(wait_text),
        pin_locked: locked_for(conn, Kind::Pin)?.map(wait_text),
    })
}

// ------------------------------------------------------------------ the PIN once a day

/// Ends every device's day without the PIN.
pub fn end_pin_grants(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM pin_grants", [])?;
    Ok(())
}

/// True when this device typed the right PIN after `passkey_id` within the last
/// [`PIN_GRANT_HOURS`] and nothing has ended that since. Never true while the PIN is
/// locked.
pub fn pin_typed_lately(
    conn: &Connection,
    jar: &CookieJar,
    passkey_id: i64,
) -> rusqlite::Result<bool> {
    let Some(token) = jar.get(PIN_COOKIE).map(|c| c.value()) else {
        return Ok(false);
    };
    if !is_set(conn, Kind::Pin)? || locked_for(conn, Kind::Pin)?.is_some() {
        return Ok(false);
    }
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pin_grants
                        WHERE token_hash = ?1 AND passkey_id = ?2 AND expires_at > ?3)",
        (hash_token(token), passkey_id, time::now_utc()),
        |r| r.get(0),
    )
}

/// Writes the grant for a PIN just typed after `passkey_id` and returns its cookie
/// token. It replaces the grant the device held, and expired ones are swept out.
fn grant_pin(conn: &Connection, jar: &CookieJar, passkey_id: i64) -> rusqlite::Result<String> {
    let now = chrono::Utc::now();
    conn.execute(
        "DELETE FROM pin_grants WHERE expires_at <= ?1",
        [time::fmt_utc(now)],
    )?;
    forget_pin_grant(conn, jar)?;
    let token = new_session_token();
    conn.execute(
        "INSERT INTO pin_grants (token_hash, passkey_id, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4)",
        (
            hash_token(&token),
            passkey_id,
            time::fmt_utc(now),
            time::fmt_utc(now + chrono::Duration::hours(PIN_GRANT_HOURS)),
        ),
    )?;
    Ok(token)
}

/// Ends the grant behind the request's `cia_pin` cookie, if any (sign-out).
pub fn forget_pin_grant(conn: &Connection, jar: &CookieJar) -> rusqlite::Result<()> {
    if let Some(c) = jar.get(PIN_COOKIE) {
        conn.execute(
            "DELETE FROM pin_grants WHERE token_hash = ?1",
            [hash_token(c.value())],
        )?;
    }
    Ok(())
}

/// The `cia_pin` cookie: HttpOnly, SameSite=Strict, Path=/, Secure on https, gone from
/// the device after [`PIN_GRANT_HOURS`]. The stored grant's own expiry is what counts.
fn pin_cookie(state: &AppState, token: String) -> Cookie<'static> {
    let max_age = PIN_GRANT_HOURS * 60 * 60;
    let mut c = Cookie::parse(format!("{PIN_COOKIE}={token}; Max-Age={max_age}"))
        .unwrap_or_else(|_| Cookie::new(PIN_COOKIE, token));
    c.set_http_only(true);
    c.set_same_site(SameSite::Strict);
    c.set_path("/");
    c.set_secure(state.config.secure_cookies());
    c
}

/// A cookie that clears `cia_pin`.
pub fn clear_pin_cookie() -> Cookie<'static> {
    let mut c = Cookie::from(PIN_COOKIE);
    c.set_path("/");
    c
}

// ------------------------------------------------------------------ known devices

/// Forgets every known device (sign out everywhere, a new password, `reset-code`).
pub fn end_devices(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM auth_devices", [])?;
    Ok(())
}

/// The request's `cia_device` cookie value, if it sent one.
pub fn device_of(jar: &CookieJar) -> Option<&str> {
    jar.get(DEVICE_COOKIE).map(|c| c.value())
}

/// The `cia_device` cookie: HttpOnly, SameSite=Strict, Path=/, Secure on https. It is
/// no credential: all it does is pick which lock a wrong password counts against.
fn device_cookie(state: &AppState, token: &str) -> Cookie<'static> {
    let max_age = DEVICE_DAYS * 24 * 60 * 60;
    let mut c = Cookie::parse(format!("{DEVICE_COOKIE}={token}; Max-Age={max_age}"))
        .unwrap_or_else(|_| Cookie::new(DEVICE_COOKIE, token.to_string()));
    c.set_http_only(true);
    c.set_same_site(SameSite::Strict);
    c.set_path("/");
    c.set_secure(state.config.secure_cookies());
    c
}

/// Makes the device behind an owner session a known one: when the signed-in owner
/// opens Home or Settings from a device that has no (or a forgotten) `cia_device`
/// cookie, the response sets a new one. Those two pages are where every sign-in lands,
/// so a device is known from its first sign-in on, and one already signed in when this
/// was introduced becomes known the next time it opens either page.
pub async fn remember_device(
    State(state): State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let path = req.uri().path();
    let landing = req.method() == axum::http::Method::GET && (path == "/" || path == "/settings");
    let jar = CookieJar::from_headers(req.headers());
    let mut res = next.run(req).await;
    if !landing || !res.status().is_success() {
        return res;
    }
    let Some(session) = jar.get(SESSION_COOKIE).map(|c| c.value()) else {
        return res;
    };
    let token = state.db.with(|conn| -> rusqlite::Result<Option<String>> {
        if auth::lookup_session(conn, session)? != Some(Viewer::Owner) {
            return Ok(None);
        }
        if let Some(have) = device_of(&jar) {
            let known: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM auth_devices WHERE token_hash = ?1)",
                [hash_token(have)],
                |r| r.get(0),
            )?;
            if known {
                return Ok(None);
            }
        }
        let token = new_session_token();
        conn.execute(
            "INSERT INTO auth_devices (token_hash, created_at) VALUES (?1, ?2)",
            (hash_token(&token), time::now_utc()),
        )?;
        conn.execute(
            "DELETE FROM auth_devices WHERE token_hash NOT IN
               (SELECT token_hash FROM auth_devices ORDER BY created_at DESC, rowid DESC LIMIT ?1)",
            [MAX_DEVICES],
        )?;
        Ok(Some(token))
    });
    if let Ok(Some(token)) = token {
        if let Ok(v) = axum::http::HeaderValue::from_str(&device_cookie(&state, &token).to_string())
        {
            res.headers_mut().append(axum::http::header::SET_COOKIE, v);
        }
    }
    res
}

// ------------------------------------------------------------------ steps

/// A step a sign-in still owes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The PIN, after a passkey.
    Pin,
    /// Choosing whatever the owner still lacks: a password, a PIN.
    Finish,
}

impl Stage {
    fn as_str(self) -> &'static str {
        match self {
            Stage::Pin => "pin",
            Stage::Finish => "finish",
        }
    }

    fn parse(s: &str) -> Option<Stage> {
        match s {
            "pin" => Some(Stage::Pin),
            "finish" => Some(Stage::Finish),
            _ => None,
        }
    }

    /// The page where the step is done.
    pub fn path(self) -> &'static str {
        match self {
            Stage::Pin => "/signin/pin",
            Stage::Finish => "/signin/finish",
        }
    }
}

/// The step owed after a first factor, or after the PIN (`needs_pin` false).
fn stage_after(conn: &Connection, needs_pin: bool) -> rusqlite::Result<Option<Stage>> {
    let has_pin = is_set(conn, Kind::Pin)?;
    if needs_pin && has_pin {
        Ok(Some(Stage::Pin))
    } else if !has_pin || !is_set(conn, Kind::Password)? {
        Ok(Some(Stage::Finish))
    } else {
        Ok(None)
    }
}

/// Where a finished sign-in lands: Home, or in the Android app the phone's setup in
/// Settings until that is done.
fn landing(conn: &Connection, app: bool) -> rusqlite::Result<&'static str> {
    Ok(if app && !phone_ready(conn)? {
        "/settings#phone"
    } else {
        "/"
    })
}

/// What a sign-in began with.
#[derive(Clone, Copy, Debug)]
pub enum First {
    /// A passkey. The PIN follows unless it was typed on this device within the day.
    Passkey(ByPasskey),
    /// The backup password. The PIN always follows.
    Password,
    /// The recovery code from `comedy reset-code` (or an install from before
    /// passwords). It owes no PIN: it is the way back in when the PIN is forgotten.
    RecoveryCode,
}

/// A passkey as the first factor of a sign-in.
#[derive(Clone, Copy, Debug)]
pub struct ByPasskey {
    /// Its `passkeys.id`.
    pub id: i64,
    /// The PIN step is not owed this time: see [`pin_typed_lately`], which the caller
    /// asks only when the passkey verified the user.
    pub pin_typed_lately: bool,
}

/// Starts the owner's session after a first factor and returns `(cookie token, where to
/// go)`. The PIN follows a passkey (unless it was typed on this device within the day)
/// and the password; only the recovery code does not owe it. The session is a full one
/// only if no step is owed.
pub fn begin_owner_session(
    conn: &Connection,
    headers: &HeaderMap,
    first: First,
) -> rusqlite::Result<(String, &'static str)> {
    let app = is_app(headers);
    let (needs_pin, passkey) = match first {
        First::Passkey(p) => (!p.pin_typed_lately, Some(p)),
        First::Password => (true, None),
        First::RecoveryCode => (false, None),
    };
    match stage_after(conn, needs_pin)? {
        None => Ok((
            auth::create_session(conn, Viewer::Owner)?,
            landing(conn, app)?,
        )),
        Some(stage) => {
            let token = new_session_token();
            let now = chrono::Utc::now();
            conn.execute(
                "INSERT INTO sessions (token_hash, role, guest_code_id, created_at, expires_at, last_seen_at, pending, passkey_id)
                 VALUES (?1, 'owner', NULL, ?2, ?3, ?2, ?4, ?5)",
                (
                    hash_token(&token),
                    time::fmt_utc(now),
                    time::fmt_utc(now + chrono::Duration::minutes(PENDING_MINUTES)),
                    stage.as_str(),
                    passkey.map(|p| p.id),
                ),
            )?;
            Ok((token, stage.path()))
        }
    }
}

/// The step the request's session owes, with its cookie token.
fn pending(state: &AppState, jar: &CookieJar) -> rusqlite::Result<Option<(String, Stage)>> {
    let Some(token) = jar.get(SESSION_COOKIE).map(|c| c.value().to_string()) else {
        return Ok(None);
    };
    let stage: Option<String> = state.db.with(|conn| {
        conn.query_row(
            "SELECT pending FROM sessions
             WHERE token_hash = ?1 AND role = 'owner' AND pending IS NOT NULL AND expires_at > ?2",
            (hash_token(&token), time::now_utc()),
            |r| r.get(0),
        )
        .optional()
    })?;
    Ok(stage
        .as_deref()
        .and_then(Stage::parse)
        .map(|stage| (token, stage)))
}

/// Moves a pending session past the step it just did: on to the next one, or to a
/// full 30-day owner session. Returns where to go.
fn advance(conn: &Connection, token: &str, app: bool) -> rusqlite::Result<&'static str> {
    let next = stage_after(conn, false)?;
    let now = chrono::Utc::now();
    let expires = match next {
        Some(_) => now + chrono::Duration::minutes(PENDING_MINUTES),
        None => now + chrono::Duration::days(OWNER_SESSION_DAYS),
    };
    conn.execute(
        "UPDATE sessions SET pending = ?1, expires_at = ?2, last_seen_at = ?3 WHERE token_hash = ?4",
        (
            next.map(Stage::as_str),
            time::fmt_utc(expires),
            time::fmt_utc(now),
            hash_token(token),
        ),
    )?;
    match next {
        Some(stage) => Ok(stage.path()),
        None => landing(conn, app),
    }
}

// ------------------------------------------------------------------ routes

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/signin/pin", get(pin_page).post(pin_submit))
        .route("/signin/finish", get(finish_page).post(finish_submit))
        .route(
            "/settings/password",
            get(password_page).post(password_submit),
        )
        .route("/settings/pin", get(set_pin_page).post(set_pin_submit))
}

fn page_response(html: String, status: StatusCode) -> PageResult {
    with_status(status, Ok(no_store(Html(html).into_response())))
}

// ---------------------------------------------------------------- PIN step

#[derive(Template)]
#[template(path = "auth/pin.html")]
struct PinTpl {
    page: Page,
    error: Option<String>,
    /// The PIN is locked: no field, only the wait.
    locked: bool,
}

#[derive(Deserialize)]
struct PinForm {
    #[serde(default)]
    pin: String,
}

fn render_pin(state: &AppState, error: Option<String>, status: StatusCode) -> PageResult {
    let wait = state.db.with(|conn| locked_for(conn, Kind::Pin))?;
    let error = error.or_else(|| wait.map(|w| pin_refusal(Outcome::Locked(w))));
    let html = PinTpl {
        page: Page::guest(state, "Enter your PIN"),
        error,
        locked: wait.is_some(),
    }
    .render()?;
    page_response(html, status)
}

async fn pin_page(_: Public, State(state): State<AppState>, jar: CookieJar) -> PageResult {
    match pending(&state, &jar)? {
        Some((_, Stage::Pin)) => render_pin(&state, None, StatusCode::OK),
        Some((_, stage)) => Ok(Redirect::to(stage.path()).into_response()),
        None => Ok(Redirect::to("/signin").into_response()),
    }
}

async fn pin_submit(
    _: Public,
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    Form(form): Form<PinForm>,
) -> PageResult {
    let token = match pending(&state, &jar)? {
        Some((token, Stage::Pin)) => token,
        Some((_, stage)) => return Ok(Redirect::to(stage.path()).into_response()),
        None => return Ok(Redirect::to("/signin").into_response()),
    };
    let pin = form.pin.trim();
    if !pin_shaped(pin) {
        // Not a PIN at all (empty, letters): no attempt is spent on it.
        return render_pin(
            &state,
            Some(format!("A PIN is {PIN_MIN} to {PIN_MAX} digits.")),
            StatusCode::UNPROCESSABLE_ENTITY,
        );
    }
    match check(&state.db, Kind::Pin, pin)? {
        outcome @ (Outcome::Ok | Outcome::Unset) => {
            let (to, grant) = state.db.with(|conn| -> rusqlite::Result<_> {
                // The PIN was really typed, after this passkey: this device's day starts.
                let passkey: Option<i64> = conn
                    .query_row(
                        "SELECT passkey_id FROM sessions WHERE token_hash = ?1",
                        [hash_token(&token)],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                let grant = match passkey {
                    Some(id) if outcome == Outcome::Ok => Some(grant_pin(conn, &jar, id)?),
                    _ => None,
                };
                Ok((advance(conn, &token, is_app(&headers))?, grant))
            })?;
            Ok(match grant {
                Some(grant) => {
                    (jar.add(pin_cookie(&state, grant)), Redirect::to(to)).into_response()
                }
                None => Redirect::to(to).into_response(),
            })
        }
        refused => render_pin(&state, Some(pin_refusal(refused)), refusal_status(refused)),
    }
}

// ---------------------------------------------------------------- finish setup

#[derive(Template)]
#[template(path = "auth/finish.html")]
struct FinishTpl {
    page: Page,
    error: Option<String>,
    /// The owner has no password yet: ask for one.
    need_password: bool,
    /// The owner has no PIN yet: ask for one.
    need_pin: bool,
}

#[derive(Deserialize)]
struct FinishForm {
    #[serde(default)]
    password: String,
    #[serde(default)]
    confirm: String,
    #[serde(default)]
    pin: String,
    #[serde(default)]
    pin_confirm: String,
}

/// `(no password yet, no PIN yet)`.
fn missing(state: &AppState) -> rusqlite::Result<(bool, bool)> {
    state
        .db
        .with(|conn| Ok((!is_set(conn, Kind::Password)?, !is_set(conn, Kind::Pin)?)))
}

fn render_finish(state: &AppState, error: Option<String>, status: StatusCode) -> PageResult {
    let (need_password, need_pin) = missing(state)?;
    let html = FinishTpl {
        page: Page::guest(state, "Finish setting up"),
        error,
        need_password,
        need_pin,
    }
    .render()?;
    page_response(html, status)
}

async fn finish_page(_: Public, State(state): State<AppState>, jar: CookieJar) -> PageResult {
    match pending(&state, &jar)? {
        Some((_, Stage::Finish)) => render_finish(&state, None, StatusCode::OK),
        Some((_, stage)) => Ok(Redirect::to(stage.path()).into_response()),
        None => Ok(Redirect::to("/signin").into_response()),
    }
}

/// `POST /signin/finish`: saves the password and the PIN the owner still lacks (never
/// one that already exists) and makes the session a full one.
async fn finish_submit(
    _: Public,
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    Form(form): Form<FinishForm>,
) -> PageResult {
    let token = match pending(&state, &jar)? {
        Some((token, Stage::Finish)) => token,
        Some((_, stage)) => return Ok(Redirect::to(stage.path()).into_response()),
        None => return Ok(Redirect::to("/signin").into_response()),
    };
    let (need_password, need_pin) = missing(&state)?;
    let pin = form.pin.trim();
    let problem = need_password
        .then(|| password_problem(&form.password, &form.confirm))
        .flatten()
        .or_else(|| {
            need_pin
                .then(|| pin_problem(pin, form.pin_confirm.trim()))
                .flatten()
        });
    if let Some(problem) = problem {
        return render_finish(&state, Some(problem), StatusCode::UNPROCESSABLE_ENTITY);
    }
    let password = need_password.then(|| Hashed::new(&form.password));
    let pin = need_pin.then(|| Hashed::new(pin));
    let to = state.db.with(|conn| -> rusqlite::Result<&'static str> {
        let tx = conn.transaction()?;
        // Another pending session may have chosen meanwhile; the first one stands.
        if let Some(h) = password.filter(|_| !is_set(&tx, Kind::Password).unwrap_or(true)) {
            h.save(&tx, Kind::Password)?;
        }
        if let Some(h) = pin.filter(|_| !is_set(&tx, Kind::Pin).unwrap_or(true)) {
            h.save(&tx, Kind::Pin)?;
        }
        let to = advance(&tx, &token, is_app(&headers))?;
        tx.commit()?;
        Ok(to)
    })?;
    Ok(Redirect::to(to).into_response())
}

// ---------------------------------------------------------------- settings: password

#[derive(Template)]
#[template(path = "settings/password.html")]
struct PasswordTpl {
    page: Page,
    error: Option<String>,
    /// There is a password, so the current one is asked for.
    has_password: bool,
}

#[derive(Deserialize)]
struct ChangePasswordForm {
    #[serde(default)]
    current: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    confirm: String,
}

fn render_password(
    state: &AppState,
    page: Page,
    error: Option<String>,
    status: StatusCode,
) -> PageResult {
    let has_password = state.db.with(|conn| is_set(conn, Kind::Password))?;
    with_status(
        status,
        render(&PasswordTpl {
            page: page.at("/settings", "Password"),
            error,
            has_password,
        })
        .map(no_store),
    )
}

async fn password_page(_: Owner, State(state): State<AppState>, page: Page) -> PageResult {
    render_password(&state, page, None, StatusCode::OK)
}

/// `POST /settings/password`: changes the password. The current one is checked through
/// the lock like a sign-in. Every other owner session is signed out.
async fn password_submit(
    _: Owner,
    State(state): State<AppState>,
    page: Page,
    jar: CookieJar,
    Form(form): Form<ChangePasswordForm>,
) -> PageResult {
    if let Some(problem) = password_problem(&form.password, &form.confirm) {
        return render_password(
            &state,
            page,
            Some(problem),
            StatusCode::UNPROCESSABLE_ENTITY,
        );
    }
    if let Some(refused) = current_password_refused(&state, &form.current, &jar)? {
        return render_password(&state, page, Some(refused.0), refused.1);
    }
    let hashed = Hashed::new(&form.password);
    let mine = jar
        .get(SESSION_COOKIE)
        .map(|c| hash_token(c.value()))
        .unwrap_or_default();
    state.db.with(|conn| -> rusqlite::Result<()> {
        let tx = conn.transaction()?;
        hashed.save(&tx, Kind::Password)?;
        tx.execute(
            "DELETE FROM sessions WHERE role = 'owner' AND token_hash <> ?1",
            [mine],
        )?;
        end_pin_grants(&tx)?;
        // Whoever held a device cookie under the old password earns it again.
        end_devices(&tx)?;
        tx.commit()
    })?;
    Ok(Redirect::to("/settings").into_response())
}

/// Checks the current password for a Settings change. `None` when it is right (or the
/// owner has none yet); otherwise the message and status to show. Counted on this
/// device like a sign-in from it ([`check_from`]).
fn current_password_refused(
    state: &AppState,
    current: &str,
    jar: &CookieJar,
) -> rusqlite::Result<Option<(String, StatusCode)>> {
    if !state.db.with(|conn| is_set(conn, Kind::Password))? {
        return Ok(None);
    }
    if current.is_empty() || current.len() > 4 * PASSWORD_MAX {
        return Ok(Some((
            "Enter your current password.".into(),
            StatusCode::UNPROCESSABLE_ENTITY,
        )));
    }
    Ok(
        match check_from(&state.db, Kind::Password, current, device_of(jar))? {
            Outcome::Ok | Outcome::Unset => None,
            Outcome::Wrong(wait) => Some((
                format!(
                    "That is not your current password. The password is now locked for {}.",
                    wait_text(wait)
                ),
                StatusCode::UNAUTHORIZED,
            )),
            Outcome::Locked(wait) => Some((
                format!("The password is locked. Try again in {}.", wait_text(wait)),
                StatusCode::TOO_MANY_REQUESTS,
            )),
        },
    )
}

// ---------------------------------------------------------------- settings: PIN

#[derive(Template)]
#[template(path = "settings/pin.html")]
struct SetPinTpl {
    page: Page,
    error: Option<String>,
    /// There is a PIN already, so changing it asks for the password.
    has_pin: bool,
}

#[derive(Deserialize)]
struct SetPinForm {
    #[serde(default)]
    current: String,
    #[serde(default)]
    pin: String,
    #[serde(default)]
    confirm: String,
}

fn render_set_pin(
    state: &AppState,
    page: Page,
    error: Option<String>,
    status: StatusCode,
) -> PageResult {
    let has_pin = state.db.with(|conn| is_set(conn, Kind::Pin))?;
    with_status(
        status,
        render(&SetPinTpl {
            page: page.at("/settings", "PIN"),
            error,
            has_pin,
        })
        .map(no_store),
    )
}

async fn set_pin_page(_: Owner, State(state): State<AppState>, page: Page) -> PageResult {
    render_set_pin(&state, page, None, StatusCode::OK)
}

/// `POST /settings/pin`: sets the PIN. Changing an existing one needs the password,
/// which is how a forgotten or locked PIN is replaced.
async fn set_pin_submit(
    _: Owner,
    State(state): State<AppState>,
    page: Page,
    jar: CookieJar,
    Form(form): Form<SetPinForm>,
) -> PageResult {
    let (pin, confirm) = (form.pin.trim(), form.confirm.trim());
    if let Some(problem) = pin_problem(pin, confirm) {
        return render_set_pin(
            &state,
            page,
            Some(problem),
            StatusCode::UNPROCESSABLE_ENTITY,
        );
    }
    if state.db.with(|conn| is_set(conn, Kind::Pin))? {
        if let Some(refused) = current_password_refused(&state, &form.current, &jar)? {
            return render_set_pin(&state, page, Some(refused.0), refused.1);
        }
    }
    let hashed = Hashed::new(pin);
    state.db.with(|conn| hashed.save(conn, Kind::Pin))?;
    Ok(Redirect::to("/settings#pin").into_response())
}
