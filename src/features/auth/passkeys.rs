//! Passkeys: WebAuthn registration and discoverable-credential sign-in, ES256 only.
//! SPEC section 7 ("Passkeys").
//!
//! Built directly on `p256`, `ciborium` and `sha2` (no OpenSSL, no C crypto).
//!
//! What is verified:
//! - Registration (owner only): `clientDataJSON` type `webauthn.create`, a live
//!   single-use registration challenge, the exact public origin, not cross-origin; the
//!   authenticator data's rpIdHash, UP flag, attested credential data (credential id
//!   matching the one the browser reported), no trailing bytes; a COSE EC2 key that is
//!   P-256 with alg -7 and a valid curve point. Anything else is refused.
//! - Sign-in (public): `clientDataJSON` type `webauthn.get`, a live single-use sign-in
//!   challenge, origin, not cross-origin; rpIdHash, UP flag; the ES256 signature over
//!   `authenticatorData || SHA-256(clientDataJSON)` with the stored key; the user handle
//!   (when sent) is ours; and the sign counter (if either the stored or the new count is
//!   non-zero, the new one must be larger). Failures feed the same per-IP rate limiter
//!   as code sign-in and all look the same to the client.
//!
//! Attestation is `none`: the attestation statement is not trusted or verified, as no
//! authenticator make is required. The stored public key is the 65-byte uncompressed
//! SEC1 point.

use std::collections::HashMap;
use std::io::Cursor;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use base64::Engine;
use ciborium::value::Value;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::{drop_current_session, lock, wait_message, AuthState};
use crate::app::AppState;
use crate::core::auth::{self, rate_client, session_cookie, Owner, Public, Viewer};
use crate::core::error::{ApiError, ApiResult};
use crate::core::{limits, time};

/// How long a challenge stays valid.
pub const CHALLENGE_TTL: Duration = Duration::from_secs(5 * 60);
/// Relying party name shown by the authenticator.
pub const RP_NAME: &str = "Comedy is Art";
/// The single owner's WebAuthn user handle (fixed; holds no personal data).
pub const USER_HANDLE: &[u8] = b"comedy-is-art-owner";
/// COSE algorithm id for ES256.
pub const COSE_ES256: i128 = -7;
/// Outstanding challenges kept at most per ceremony; the oldest of that ceremony is
/// dropped beyond this. Counted per ceremony so that anonymous sign-in starts can never
/// push out the owner's registration challenge.
pub const MAX_CHALLENGES: usize = 64;
/// WebAuthn caps credential ids at 1023 bytes.
const MAX_CREDENTIAL_ID_LEN: usize = 1023;

const FLAG_UP: u8 = 0x01;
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

/// Parses `clientDataJSON`, consumes its challenge, then checks type and origin.
/// The challenge is consumed before any other check so a failed attempt burns it.
fn check_client_data(state: &AppState, raw: &[u8], ty: &str, ceremony: Ceremony) -> V<()> {
    let cd: ClientData = serde_json::from_slice(raw).map_err(|_| Reject)?;
    let challenge = b64(&cd.challenge)?;
    if !state.auth.take_challenge(&challenge, ceremony) {
        return Err(Reject);
    }
    if cd.ty != ty || cd.origin != state.config.public_origin() || cd.cross_origin == Some(true) {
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
    check_client_data(state, &client_data, "webauthn.create", Ceremony::Register)?;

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

/// Verifies an assertion and advances the stored counter. Returns the passkey row id.
fn verify_signin(state: &AppState, body: &SigninFinish) -> V<i64> {
    let client_data = b64(&body.client_data_json)?;
    check_client_data(state, &client_data, "webauthn.get", Ceremony::Signin)?;

    let cred_id = b64(&body.id)?;
    if cred_id.is_empty() || cred_id.len() > MAX_CREDENTIAL_ID_LEN {
        return Err(Reject);
    }
    if let Some(h) = body.user_handle.as_deref().filter(|h| !h.is_empty()) {
        if b64(h)? != USER_HANDLE {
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
    Ok(id)
}

// ------------------------------------------------------------------ data

/// One passkey as Settings lists it.
#[derive(Debug, Clone)]
pub struct PasskeyRow {
    pub id: i64,
    pub label: String,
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
        "SELECT id, label, created_at, last_used_at FROM passkeys ORDER BY created_at, id
         LIMIT {MAX_PASSKEYS}"
    ))?;
    let rows = st
        .query_map([], |r| {
            Ok(PasskeyRow {
                id: r.get(0)?,
                label: r.get(1)?,
                created: local_day(&r.get::<_, String>(2)?),
                last_used: r.get::<_, Option<String>>(3)?.map(|s| local_day(&s)),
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

/// `POST /api/auth/passkeys/register/start` (owner): creation options.
async fn register_start(_: Owner, State(state): State<AppState>) -> ApiResult<Response> {
    let existing: Vec<Vec<u8>> = state.db.with(|conn| -> rusqlite::Result<_> {
        let mut st = conn.prepare(&format!(
            "SELECT credential_id FROM passkeys ORDER BY id LIMIT {MAX_PASSKEYS}"
        ))?;
        let ids = st
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids)
    })?;
    let challenge = state
        .auth
        .issue_challenge(Ceremony::Register, CHALLENGE_TTL);
    let exclude: Vec<_> = existing
        .iter()
        .map(|id| json!({ "type": "public-key", "id": B64.encode(id) }))
        .collect();
    let body = json!({
        "publicKey": {
            "rp": { "id": state.config.public_host(), "name": RP_NAME },
            "user": {
                "id": B64.encode(USER_HANDLE),
                "name": "owner",
                "displayName": "Owner",
            },
            "challenge": B64.encode(challenge),
            "pubKeyCredParams": [{ "type": "public-key", "alg": COSE_ES256 as i64 }],
            "timeout": CHALLENGE_TTL.as_millis() as u64,
            "excludeCredentials": exclude,
            "authenticatorSelection": {
                "residentKey": "required",
                "requireResidentKey": true,
                "userVerification": "preferred",
            },
            "attestation": "none",
        }
    });
    Ok(no_store(Json(body).into_response()))
}

#[derive(Deserialize)]
struct RegisterFinish {
    #[serde(default)]
    label: String,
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
    let id = state.db.with(|conn| -> ApiResult<i64> {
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
            "INSERT INTO passkeys (credential_id, public_key, sign_count, label, created_at)
             VALUES (?1, ?2, 0, ?3, ?4)",
            (&cred_id, &key[..], &label, time::now_utc()),
        )?;
        Ok(conn.last_insert_rowid())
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
    let challenge = state.auth.issue_challenge(Ceremony::Signin, CHALLENGE_TTL);
    let body = json!({
        "publicKey": {
            "challenge": B64.encode(challenge),
            "rpId": state.config.public_host(),
            "timeout": CHALLENGE_TTL.as_millis() as u64,
            "userVerification": "preferred",
            "allowCredentials": [],
        }
    });
    Ok(no_store(Json(body).into_response()))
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
/// starts an owner session.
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
        .and_then(|b| verify_signin(&state, &b));
    if verified.is_err() {
        return Err(match state.auth.fail(client) {
            Some(wait) => ApiError::new(StatusCode::TOO_MANY_REQUESTS, wait_message(wait)),
            None => ApiError::new(StatusCode::UNAUTHORIZED, BAD_PASSKEY),
        });
    }
    state.auth.succeed(client);
    drop_current_session(&state, &jar)?;
    let token = state
        .db
        .with(|conn| auth::create_session(conn, Viewer::Owner))?;
    Ok(no_store(
        (
            jar.add(session_cookie(&state, token)),
            Json(json!({ "redirect": "/" })),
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
