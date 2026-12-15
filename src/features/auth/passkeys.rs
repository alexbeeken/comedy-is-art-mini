//! Passkeys: WebAuthn registration and discoverable-credential sign-in, ES256 only.
//! SPEC section 7 ("Passkeys").
//!
//! Built directly on `p256`, `ciborium` and `sha2` (no OpenSSL, no C crypto).
//!
//! What is verified:
//! - Registration (owner only): `clientDataJSON` type `webauthn.create`, a live
//!   single-use registration challenge, the exact public origin (or the Android app's
//!   own `android:apk-key-hash:` origin), not cross-origin; the
//!   authenticator data's rpIdHash, UP flag, attested credential data (credential id
//!   matching the one the browser reported), no trailing bytes; a COSE EC2 key that is
//!   P-256 with alg -7 and a valid curve point. Anything else is refused.
//! - Sign-in (public): `clientDataJSON` type `webauthn.get`, a live single-use sign-in
//!   challenge that belongs to the asking browser's `cia_challenge` cookie (nothing is
//!   kept per started sign-in, so strangers starting sign-ins cannot push the owner's
//!   out), origin, not cross-origin; rpIdHash, UP flag; the ES256 signature over
//!   `authenticatorData || SHA-256(clientDataJSON)` with the stored key; the user handle
//!   (when sent) is ours; and the sign counter (if either the stored or the new count is
//!   non-zero, the new one must be larger). Failures feed the same per-IP rate limiter
//!   as code sign-in and all look the same to the client.
//! - A passkey only starts a pending session: the PIN comes next (`credentials`).
//! - The phone's passkey (`passkeys.phone`, made in the Android app) is like any other
//!   except that there is at most one and the app's sign-in names it.
//!
//! Attestation is `none`: the attestation statement is not trusted or verified, as no
//! authenticator make is required. The stored public key is the 65-byte uncompressed
//! SEC1 point.

use std::collections::HashMap;
use std::io::Cursor;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use base64::Engine;
use ciborium::value::Value;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::credentials::{self, Kind};
use super::{drop_current_session, lock, wait_message, AuthState};
use crate::app::AppState;
use crate::core::auth::{self, rate_client, session_cookie, Owner, Public};
use crate::core::error::{ApiError, ApiResult};
use crate::core::{limits, time};

/// How long a challenge stays valid.
pub const CHALLENGE_TTL: Duration = Duration::from_secs(5 * 60);
/// Relying party name shown by the authenticator.
pub const RP_NAME: &str = "Comedy is Art";
/// The single owner's WebAuthn user handle (fixed; holds no personal data).
pub const USER_HANDLE: &[u8] = b"comedy-is-art-owner";
/// The handle of the phone's passkey. A passkey store keeps one passkey per handle, so
/// with its own handle the phone's passkey sits beside a browser passkey that the same
/// account synced to the phone, instead of overwriting it.
pub const PHONE_USER_HANDLE: &[u8] = b"comedy-is-art-phone";
/// COSE algorithm id for ES256.
pub const COSE_ES256: i128 = -7;
/// Outstanding challenges kept at most per ceremony; the oldest of that ceremony is
/// dropped beyond this. Counted per ceremony so that anonymous sign-in starts can never
/// push out the owner's registration challenge.
pub const MAX_CHALLENGES: usize = 64;
/// WebAuthn caps credential ids at 1023 bytes.
const MAX_CREDENTIAL_ID_LEN: usize = 1023;

const FLAG_UP: u8 = 0x01;
/// User verified: the authenticator checked a fingerprint, a face or the screen lock.
const FLAG_UV: u8 = 0x04;
const FLAG_BE: u8 = 0x08;
const FLAG_BS: u8 = 0x10;
const FLAG_AT: u8 = 0x40;
const FLAG_ED: u8 = 0x80;

const BAD_PASSKEY: &str = "That passkey did not work.";
const BAD_REGISTRATION: &str = "That passkey could not be added. Try again.";

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

// ------------------------------------------------------------------ challenges

/// Which ceremony a challenge was issued for. A challenge only works for its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ceremony {
    Register,
    Signin,
}

pub(super) struct PendingChallenge {
    ceremony: Ceremony,
    expires: Instant,
}

impl AuthState {
    /// Issues a fresh random 32-byte challenge for `ceremony`, valid for `ttl`.
    pub fn issue_challenge(&self, ceremony: Ceremony, ttl: Duration) -> [u8; 32] {
        let mut bytes = [0u8; 32];
        rand::fill(&mut bytes);
        let now = Instant::now();
        let mut map = lock(&self.challenges);
        map.retain(|_, c| c.expires > now);
        while map.values().filter(|c| c.ceremony == ceremony).count() >= MAX_CHALLENGES {
            let oldest = map
                .iter()
                .filter(|(_, c)| c.ceremony == ceremony)
                .min_by_key(|(_, c)| c.expires)
                .map(|(k, _)| *k);
            match oldest {
                Some(k) => map.remove(&k),
                None => break,
            };
        }
        map.insert(
            bytes,
            PendingChallenge {
                ceremony,
                expires: now + ttl,
            },
        );
        bytes
    }

    /// Consumes `challenge`. True only if it was issued for `ceremony` and has not
    /// expired. It is removed whatever the outcome, so it can never be used twice.
    pub fn take_challenge(&self, challenge: &[u8], ceremony: Ceremony) -> bool {
        let Ok(key) = <[u8; 32]>::try_from(challenge) else {
            return false;
        };
        let taken = lock(&self.challenges).remove(&key);
        taken.is_some_and(|c| c.ceremony == ceremony && Instant::now() < c.expires)
    }
}

pub(super) type Challenges = HashMap<[u8; 32], PendingChallenge>;

// ------------------------------------------------------------------ sign-in challenges
//
// Sign-in is open to anyone, so its challenges are not kept in a pool that a flood of
// strangers could fill or push the owner's out of. Instead a sign-in challenge is
// derived: the browser gets a random nonce and an expiry in its `cia_challenge` cookie,
// and the challenge is a MAC over those under a key this process made at start. At
// the finish the server recomputes it from the cookie. Only spent challenges are
// remembered, until they expire, so each works once.

/// The cookie that ties a sign-in challenge to the browser that asked for it.
pub const CHALLENGE_COOKIE: &str = "cia_challenge";
/// Spent sign-in challenges remembered at most (about a megabyte). Spending one takes
/// a started and a finished request, and a failed finish counts against the client's
/// address, so reaching this within the five minutes a challenge lives takes thousands
/// of addresses. Beyond it the one expiring soonest is forgotten rather than sign-in
/// being closed to everyone; replaying a forgotten one would still take a stolen
/// assertion and its cookie, and a larger signature counter than the one stored.
const MAX_SPENT: usize = 16_384;

/// The MAC key for sign-in challenges: random, made when the process starts, never
/// stored. A restart ends the sign-ins in progress (they last five minutes at most).
pub(super) struct ChallengeKey([u8; 32]);

impl Default for ChallengeKey {
    fn default() -> Self {
        let mut key = [0u8; 32];
        rand::fill(&mut key);
        ChallengeKey(key)
    }
}

/// Spent sign-in challenges and the Unix second each expires.
pub(super) type Spent = HashMap<[u8; 32], u64>;

/// HMAC-SHA-256 (RFC 2104).
fn hmac_sha256(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    let (mut inner, mut outer) = ([0x36u8; 64], [0x5cu8; 64]);
    for (i, k) in key.iter().enumerate() {
        inner[i] ^= k;
        outer[i] ^= k;
    }
    let mut h = Sha256::new();
    h.update(inner);
    h.update(message);
    let first = h.finalize();
    let mut h = Sha256::new();
    h.update(outer);
    h.update(first);
    let mut out = [0u8; 32];
    out.copy_from_slice(&h.finalize());
    out
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl AuthState {
    fn signin_challenge(&self, nonce: &[u8], expires: u64) -> [u8; 32] {
        let mut message = b"cia-signin-challenge-v1".to_vec();
        message.extend_from_slice(nonce);
        message.extend_from_slice(&expires.to_be_bytes());
        hmac_sha256(&self.challenge_key.0, &message)
    }

    /// A fresh sign-in challenge valid for `ttl`, and the `cia_challenge` cookie value
    /// it belongs to. Nothing is stored.
    pub fn issue_signin_challenge(&self, ttl: Duration) -> ([u8; 32], String) {
        let mut nonce = [0u8; 32];
        rand::fill(&mut nonce);
        let expires = unix_now().saturating_add(ttl.as_secs());
        let mut cookie = nonce.to_vec();
        cookie.extend_from_slice(&expires.to_be_bytes());
        (self.signin_challenge(&nonce, expires), B64.encode(cookie))
    }

    /// Spends `challenge`. True only if it is the one `cookie` (the request's
    /// `cia_challenge` value) was issued with, has not expired and was not spent
    /// before. A genuine challenge is spent whatever comes of the attempt.
    pub fn take_signin_challenge(&self, challenge: &[u8], cookie: Option<&str>) -> bool {
        let Some(raw) = cookie.and_then(|c| B64.decode(c).ok()) else {
            return false;
        };
        if raw.len() != 40 {
            return false;
        }
        let (nonce, tail) = raw.split_at(32);
        let mut expires = [0u8; 8];
        expires.copy_from_slice(tail);
        let expires = u64::from_be_bytes(expires);
        let expected = self.signin_challenge(nonce, expires);
        let now = unix_now();
        if !auth::hashes_equal(&expected, challenge) || now >= expires {
            return false;
        }
        let mut spent = lock(&self.spent_challenges);
        spent.retain(|_, until| *until > now);
        if spent.contains_key(&expected) {
            return false;
        }
        while spent.len() >= MAX_SPENT {
            let soonest = spent
                .iter()
                .min_by_key(|(_, until)| **until)
                .map(|(k, _)| *k);
            match soonest {
                Some(k) => spent.remove(&k),
                None => break,
            };
        }
        spent.insert(expected, expires);
        true
    }
}

/// The `cia_challenge` cookie: HttpOnly, SameSite=Strict, Path=/, Secure on https, gone
/// with the challenge.
fn challenge_cookie(state: &AppState, value: String) -> Cookie<'static> {
    let max_age = CHALLENGE_TTL.as_secs();
    let mut c = Cookie::parse(format!("{CHALLENGE_COOKIE}={value}; Max-Age={max_age}"))
        .unwrap_or_else(|_| Cookie::new(CHALLENGE_COOKIE, value));
    c.set_http_only(true);
    c.set_same_site(SameSite::Strict);
    c.set_path("/");
    c.set_secure(state.config.secure_cookies());
    c
}

fn clear_challenge_cookie() -> Cookie<'static> {
    let mut c = Cookie::from(CHALLENGE_COOKIE);
    c.set_path("/");
    c
}

// ------------------------------------------------------------------ verification

/// A verification failure. Deliberately carries no detail to the client.
#[derive(Debug, PartialEq, Eq)]
pub struct Reject;

type V<T> = Result<T, Reject>;

fn b64(input: &str) -> V<Vec<u8>> {
    B64.decode(input.trim_end_matches('=')).map_err(|_| Reject)
}

fn rp_id_hash(state: &AppState) -> Vec<u8> {
    Sha256::digest(state.config.public_host().as_bytes()).to_vec()
}

#[derive(Deserialize)]
struct ClientData {
    #[serde(rename = "type")]
    ty: String,
    challenge: String,
    origin: String,
    #[serde(rename = "crossOrigin", default)]
    cross_origin: Option<bool>,
}

/// Where a ceremony's challenge is looked up.
enum Issued<'a> {
    /// A registration: the owner's challenge pool.
    Registration,
    /// A sign-in: derived from the request's `cia_challenge` cookie, if it sent one.
    Signin(Option<&'a str>),
}

/// Parses `clientDataJSON`, consumes its challenge, then checks type and origin.
/// The challenge is consumed before any other check so a failed attempt burns it.
fn check_client_data(state: &AppState, raw: &[u8], ty: &str, issued: Issued) -> V<()> {
    let cd: ClientData = serde_json::from_slice(raw).map_err(|_| Reject)?;
    let challenge = b64(&cd.challenge)?;
    let live = match issued {
        Issued::Registration => state.auth.take_challenge(&challenge, Ceremony::Register),
        Issued::Signin(cookie) => state.auth.take_signin_challenge(&challenge, cookie),
    };
    if !live {
        return Err(Reject);
    }
    if !state.config.accepts_origin(&cd.origin) {
        // Not a secret, and the one thing that tells a misconfigured app or proxy from
        // an attack; keep it short and printable.
        let shown: String = cd
            .origin
            .chars()
            .filter(|c| c.is_ascii_graphic())
            .take(120)
            .collect();
        eprintln!("passkey refused: unexpected origin {shown}");
        return Err(Reject);
    }
    if cd.ty != ty || cd.cross_origin == Some(true) {
        return Err(Reject);
    }
    Ok(())
}

/// Parsed authenticator data.
#[derive(Debug)]
pub struct AuthData {
    pub rp_id_hash: [u8; 32],
    pub flags: u8,
    pub sign_count: u32,
    /// `(credential id, SEC1 public key)` when the AT flag is set.
    pub attested: Option<(Vec<u8>, [u8; 65])>,
}

/// Reads exactly one CBOR item from the front of `bytes`; returns it and the rest.
fn cbor_item(bytes: &[u8]) -> V<(Value, &[u8])> {
    let mut cur = Cursor::new(bytes);
    let v: Value = ciborium::de::from_reader(&mut cur).map_err(|_| Reject)?;
    let used = usize::try_from(cur.position()).map_err(|_| Reject)?;
    Ok((v, bytes.get(used..).ok_or(Reject)?))
}

/// Parses authenticator data strictly: AT must be present for registration and
/// absent for sign-in, extensions (ED) must be one CBOR map, nothing may trail.
pub fn parse_auth_data(b: &[u8], registration: bool) -> V<AuthData> {
    if b.len() < 37 {
        return Err(Reject);
    }
    let mut rp_id_hash = [0u8; 32];
    rp_id_hash.copy_from_slice(&b[..32]);
    let flags = b[32];
    let sign_count = u32::from_be_bytes([b[33], b[34], b[35], b[36]]);
    let mut rest = &b[37..];
    let has_at = flags & FLAG_AT != 0;
    if has_at != registration {
        return Err(Reject);
    }
    let mut attested = None;
    if has_at {
        if rest.len() < 18 {
            return Err(Reject);
        }
        let id_len = usize::from(u16::from_be_bytes([rest[16], rest[17]]));
        if id_len == 0 || id_len > MAX_CREDENTIAL_ID_LEN || rest.len() < 18 + id_len {
            return Err(Reject);
        }
        let cred_id = rest[18..18 + id_len].to_vec();
        let (key, after) = cbor_item(&rest[18 + id_len..])?;
        attested = Some((cred_id, cose_es256_key(&key)?));
        rest = after;
    }
    if flags & FLAG_ED != 0 {
        let (ext, after) = cbor_item(rest)?;
        if !matches!(ext, Value::Map(_)) {
            return Err(Reject);
        }
        rest = after;
    }
    if !rest.is_empty() {
        return Err(Reject);
    }
    Ok(AuthData {
        rp_id_hash,
        flags,
        sign_count,
        attested,
    })
}

fn int(v: &Value) -> Option<i128> {
    match v {
        Value::Integer(i) => Some(i128::from(*i)),
        _ => None,
    }
}

/// A COSE_Key that is EC2 / P-256 / ES256 (-7), as a validated 65-byte SEC1 point.
/// Any other key type, curve or algorithm is refused.
pub fn cose_es256_key(key: &Value) -> V<[u8; 65]> {
    let Value::Map(entries) = key else {
        return Err(Reject);
    };
    let (mut kty, mut alg, mut crv) = (None, None, None);
    let (mut x, mut y): (Option<&[u8]>, Option<&[u8]>) = (None, None);
    let mut seen: Vec<i128> = Vec::new();
    for (k, v) in entries {
        let k = int(k).ok_or(Reject)?;
        if seen.contains(&k) {
            return Err(Reject);
        }
        seen.push(k);
        match k {
            1 => kty = int(v),
            3 => alg = int(v),
            -1 => crv = int(v),
            -2 => x = v.as_bytes().map(|b| b.as_slice()),
            -3 => y = v.as_bytes().map(|b| b.as_slice()),
            _ => {}
        }
    }
    if kty != Some(2) || alg != Some(COSE_ES256) || crv != Some(1) {
        return Err(Reject);
    }
    let (Some(x), Some(y)) = (x, y) else {
        return Err(Reject);
    };
    if x.len() != 32 || y.len() != 32 {
        return Err(Reject);
    }
    let mut sec1 = [0u8; 65];
    sec1[0] = 0x04;
    sec1[1..33].copy_from_slice(x);
    sec1[33..].copy_from_slice(y);
    VerifyingKey::from_sec1_bytes(&sec1).map_err(|_| Reject)?;
    Ok(sec1)
}

/// The rpIdHash and flag checks common to both ceremonies.
fn check_auth_data_common(state: &AppState, ad: &AuthData) -> V<()> {
    let expected = rp_id_hash(state);
    if !auth::hashes_equal(&ad.rp_id_hash, &expected) {
        return Err(Reject);
    }
    if ad.flags & FLAG_UP == 0 {
        return Err(Reject);
    }
    if ad.flags & FLAG_BE == 0 && ad.flags & FLAG_BS != 0 {
        return Err(Reject);
    }
    Ok(())
}

/// Checks the attestation object and returns `(credential id, SEC1 key)`.
fn verify_registration(state: &AppState, body: &RegisterFinish) -> V<(Vec<u8>, [u8; 65])> {
    let client_data = b64(&body.client_data_json)?;
    check_client_data(state, &client_data, "webauthn.create", Issued::Registration)?;

    let att = b64(&body.attestation_object)?;
    let (att, rest) = cbor_item(&att)?;
    if !rest.is_empty() {
        return Err(Reject);
    }
    let Value::Map(entries) = att else {
        return Err(Reject);
    };
    let mut fmt = None;
    let mut att_stmt = None;
    let mut auth_data = None;
    for (k, v) in &entries {
        match k.as_text() {
            Some("fmt") if fmt.is_none() => fmt = v.as_text(),
            Some("attStmt") if att_stmt.is_none() => att_stmt = Some(v),
            Some("authData") if auth_data.is_none() => auth_data = v.as_bytes(),
            _ => return Err(Reject),
        }
    }
    let (Some(fmt), Some(att_stmt), Some(auth_data)) = (fmt, att_stmt, auth_data) else {
        return Err(Reject);
    };
    // "none" attestation must carry an empty statement; other formats are accepted
    // but their statements are not trusted (we asked for attestation: none).
    if fmt == "none" && !matches!(att_stmt, Value::Map(m) if m.is_empty()) {
        return Err(Reject);
    }

    let ad = parse_auth_data(auth_data, true)?;
    check_auth_data_common(state, &ad)?;
    let (cred_id, key) = ad.attested.ok_or(Reject)?;
    if b64(&body.id)? != cred_id {
        return Err(Reject);
    }
    Ok((cred_id, key))
}

/// Verifies an assertion and advances the stored counter. Returns the passkey row id
/// and whether the authenticator verified the user (fingerprint, face, screen lock).
fn verify_signin(state: &AppState, body: &SigninFinish, cookie: Option<&str>) -> V<(i64, bool)> {
    let client_data = b64(&body.client_data_json)?;
    check_client_data(state, &client_data, "webauthn.get", Issued::Signin(cookie))?;

    let cred_id = b64(&body.id)?;
    if cred_id.is_empty() || cred_id.len() > MAX_CREDENTIAL_ID_LEN {
        return Err(Reject);
    }
    if let Some(h) = body.user_handle.as_deref().filter(|h| !h.is_empty()) {
        let h = b64(h)?;
        if h != USER_HANDLE && h != PHONE_USER_HANDLE {
            return Err(Reject);
        }
    }
    let row: Option<(i64, Vec<u8>, i64)> = state
        .db
        .with(|conn| {
            conn.query_row(
                "SELECT id, public_key, sign_count FROM passkeys WHERE credential_id = ?1",
                [&cred_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
        })
        .map_err(|_| Reject)?;
    let (id, public_key, stored) = row.ok_or(Reject)?;

    let auth_data = b64(&body.authenticator_data)?;
    let ad = parse_auth_data(&auth_data, false)?;
    check_auth_data_common(state, &ad)?;

    let vk = VerifyingKey::from_sec1_bytes(&public_key).map_err(|_| Reject)?;
    let sig = Signature::from_der(&b64(&body.signature)?).map_err(|_| Reject)?;
    let mut signed = auth_data.clone();
    signed.extend_from_slice(&Sha256::digest(&client_data));
    vk.verify(&signed, &sig).map_err(|_| Reject)?;

    let new = i64::from(ad.sign_count);
    if (new != 0 || stored != 0) && new <= stored {
        return Err(Reject);
    }
    // Compare-and-set so two racing assertions cannot both pass the counter check.
    let updated = state
        .db
        .with(|conn| {
            conn.execute(
                "UPDATE passkeys SET sign_count = ?1, last_used_at = ?2
                 WHERE id = ?3 AND sign_count = ?4",
                (new, time::now_utc(), id, stored),
            )
        })
        .map_err(|_| Reject)?;
    if updated != 1 {
        return Err(Reject);
    }
    Ok((id, ad.flags & FLAG_UV != 0))
}

// ------------------------------------------------------------------ data

/// One passkey as Settings lists it.
#[derive(Debug, Clone)]
pub struct PasskeyRow {
    pub id: i64,
    pub label: String,
    /// The Android app's own passkey (at most one).
    pub phone: bool,
    /// `MM-DD-YY` (local).
    pub created: String,
    /// `MM-DD-YY` (local), if ever used.
    pub last_used: Option<String>,
}

fn local_day(utc: &str) -> String {
    match time::parse_utc(utc) {
        Some(t) => t
            .with_timezone(&chrono::Local)
            .format("%m-%d-%y")
            .to_string(),
        None => utc.to_string(),
    }
}

/// Passkeys the owner may register (issue #85: the settings list is bounded).
pub const MAX_PASSKEYS: i64 = 50;

/// Every passkey, oldest first.
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<PasskeyRow>> {
    let mut st = conn.prepare(&format!(
        "SELECT id, label, created_at, last_used_at, phone FROM passkeys ORDER BY created_at, id
         LIMIT {MAX_PASSKEYS}"
    ))?;
    let rows = st
        .query_map([], |r| {
            Ok(PasskeyRow {
                id: r.get(0)?,
                label: r.get(1)?,
                created: local_day(&r.get::<_, String>(2)?),
                last_used: r.get::<_, Option<String>>(3)?.map(|s| local_day(&s)),
                phone: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

// ------------------------------------------------------------------ routes

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/auth/passkeys/register/start", post(register_start))
        .route("/api/auth/passkeys/register/finish", post(register_finish))
        .route("/api/auth/passkeys/signin/start", post(signin_start))
        .route("/api/auth/passkeys/signin/finish", post(signin_finish))
        .route("/api/auth/passkeys/{id}", delete(remove))
}

fn no_store(mut res: Response) -> Response {
    res.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    res
}

#[derive(Deserialize)]
struct RegisterQuery {
    /// `?phone=1`: options for the phone's passkey.
    #[serde(default)]
    phone: Option<String>,
}

/// `POST /api/auth/passkeys/register/start` (owner): creation options. For the phone's
/// passkey (`?phone=1`) the user handle is the phone's and nothing is excluded: making
/// a new one replaces the old one, on the phone and here.
async fn register_start(
    _: Owner,
    State(state): State<AppState>,
    Query(q): Query<RegisterQuery>,
) -> ApiResult<Response> {
    let phone = q.phone.is_some();
    let existing: Vec<Vec<u8>> = state.db.with(|conn| -> rusqlite::Result<_> {
        let mut st = conn.prepare(&format!(
            "SELECT credential_id FROM passkeys WHERE phone = 0 AND ?1 = 0
             ORDER BY id LIMIT {MAX_PASSKEYS}"
        ))?;
        let ids = st
            .query_map([phone], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids)
    })?;
    let challenge = state
        .auth
        .issue_challenge(Ceremony::Register, CHALLENGE_TTL);
    let (handle, name, display) = if phone {
        (PHONE_USER_HANDLE, "owner (phone)", "Owner (phone)")
    } else {
        (USER_HANDLE, "owner", "Owner")
    };
    let exclude: Vec<_> = existing
        .iter()
        .map(|id| json!({ "type": "public-key", "id": B64.encode(id) }))
        .collect();
    let mut selection = json!({
        "residentKey": "required",
        "requireResidentKey": true,
        "userVerification": "preferred",
    });
    if phone {
        // The phone's own passkey lives in the phone, not on a security key or another
        // device: without this Android offers only those.
        selection["authenticatorAttachment"] = json!("platform");
    }
    let body = json!({
        "publicKey": {
            "rp": { "id": state.config.public_host(), "name": RP_NAME },
            "user": {
                "id": B64.encode(handle),
                "name": name,
                "displayName": display,
            },
            "challenge": B64.encode(challenge),
            "pubKeyCredParams": [{ "type": "public-key", "alg": COSE_ES256 as i64 }],
            "timeout": CHALLENGE_TTL.as_millis() as u64,
            "excludeCredentials": exclude,
            "authenticatorSelection": selection,
            "attestation": "none",
        }
    });
    Ok(no_store(Json(body).into_response()))
}

#[derive(Deserialize)]
struct RegisterFinish {
    #[serde(default)]
    label: String,
    /// The Android app's passkey. There is one: it replaces any earlier one.
    #[serde(default)]
    phone: bool,
    id: String,
    #[serde(rename = "clientDataJSON")]
    client_data_json: String,
    #[serde(rename = "attestationObject")]
    attestation_object: String,
}

/// `POST /api/auth/passkeys/register/finish` (owner): verifies and stores a passkey.
async fn register_finish(
    _: Owner,
    State(state): State<AppState>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let body: RegisterFinish =
        serde_json::from_slice(&body).map_err(|_| ApiError::bad_request(BAD_REGISTRATION))?;
    let label = body.label.trim().to_string();
    limits::required("Label", &label, limits::LABEL)?;
    let (cred_id, key) =
        verify_registration(&state, &body).map_err(|_| ApiError::bad_request(BAD_REGISTRATION))?;
    let phone = body.phone;
    let id = state.db.with(|conn| -> ApiResult<i64> {
        let conn = conn.transaction()?;
        if phone {
            if !credentials::is_set(&conn, Kind::Pin)? {
                return Err(ApiError::invalid("Set a PIN first."));
            }
            conn.execute("DELETE FROM passkeys WHERE phone = 1", [])?;
        }
        let exists: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM passkeys WHERE credential_id = ?1)",
            [&cred_id],
            |r| r.get(0),
        )?;
        if exists {
            return Err(ApiError::conflict("That passkey is already added."));
        }
        let n: i64 = conn.query_row("SELECT count(*) FROM passkeys", [], |r| r.get(0))?;
        if n >= MAX_PASSKEYS {
            return Err(ApiError::invalid(format!(
                "There can be at most {MAX_PASSKEYS} passkeys. Remove one first."
            )));
        }
        conn.execute(
            "INSERT INTO passkeys (credential_id, public_key, sign_count, label, created_at, phone)
             VALUES (?1, ?2, 0, ?3, ?4, ?5)",
            (&cred_id, &key[..], &label, time::now_utc(), phone),
        )?;
        let id = conn.last_insert_rowid();
        conn.commit()?;
        Ok(id)
    })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "label": label })),
    ))
}

/// `POST /api/auth/passkeys/signin/start` (public): request options for a
/// discoverable credential.
async fn signin_start(
    _: Public,
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let client = rate_client(&headers, peer, &state.config);
    if let Some(wait) = state.auth.gate(client) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            wait_message(wait),
        ));
    }
    let (challenge, cookie) = state.auth.issue_signin_challenge(CHALLENGE_TTL);
    // The Android app names its own passkey so the phone offers that one directly.
    // Everywhere else the list is empty (any discoverable passkey of this site).
    let allow: Vec<serde_json::Value> = if credentials::is_app(&headers) {
        state.db.with(|conn| -> rusqlite::Result<_> {
            let mut st =
                conn.prepare("SELECT credential_id FROM passkeys WHERE phone = 1 LIMIT 1")?;
            let ids = st
                .query_map([], |r| r.get::<_, Vec<u8>>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids
                .iter()
                .map(|id| json!({ "type": "public-key", "id": B64.encode(id) }))
                .collect())
        })?
    } else {
        Vec::new()
    };
    let body = json!({
        "publicKey": {
            "challenge": B64.encode(challenge),
            "rpId": state.config.public_host(),
            "timeout": CHALLENGE_TTL.as_millis() as u64,
            "userVerification": "preferred",
            "allowCredentials": allow,
        }
    });
    let jar = CookieJar::new().add(challenge_cookie(&state, cookie));
    Ok(no_store((jar, Json(body)).into_response()))
}

#[derive(Deserialize)]
struct SigninFinish {
    id: String,
    #[serde(rename = "clientDataJSON")]
    client_data_json: String,
    #[serde(rename = "authenticatorData")]
    authenticator_data: String,
    signature: String,
    #[serde(rename = "userHandle", default)]
    user_handle: Option<String>,
}

/// `POST /api/auth/passkeys/signin/finish` (public): verifies an assertion and
/// starts an owner session, or a pending one that goes on to the PIN.
async fn signin_finish(
    _: Public,
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    jar: CookieJar,
    body: Bytes,
) -> ApiResult<Response> {
    let client = rate_client(&headers, peer, &state.config);
    if let Some(wait) = state.auth.gate(client) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            wait_message(wait),
        ));
    }
    let verified = serde_json::from_slice::<SigninFinish>(&body)
        .map_err(|_| Reject)
        .and_then(|b| {
            let cookie = jar.get(CHALLENGE_COOKIE).map(|c| c.value());
            verify_signin(&state, &b, cookie)
        });
    let Ok((id, user_verified)) = verified else {
        return Err(match state.auth.fail(client) {
            Some(wait) => ApiError::new(StatusCode::TOO_MANY_REQUESTS, wait_message(wait)),
            None => ApiError::new(StatusCode::UNAUTHORIZED, BAD_PASSKEY),
        });
    };
    state.auth.succeed(client);
    drop_current_session(&state, &jar)?;
    // A passkey is the first half: the session stays pending until the PIN is in. The
    // PIN is not asked again on a device where it was typed after this passkey within
    // the day, and then only when the passkey itself verified the user.
    let (token, to) = state.db.with(|conn| {
        let by = credentials::ByPasskey {
            id,
            pin_typed_lately: user_verified && credentials::pin_typed_lately(conn, &jar, id)?,
        };
        credentials::begin_owner_session(conn, &headers, credentials::First::Passkey(by))
    })?;
    Ok(no_store(
        (
            jar.add(session_cookie(&state, token))
                .remove(clear_challenge_cookie()),
            Json(json!({ "redirect": to })),
        )
            .into_response(),
    ))
}

/// `DELETE /api/auth/passkeys/{id}` (owner).
async fn remove(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let n = state
        .db
        .with(|conn| conn.execute("DELETE FROM passkeys WHERE id = ?1", [id]))?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}
