//! Passkeys (WebAuthn, ES256): registration, sign-in, every rejection path, removal,
//! access rules and the shared rate limiter. A software authenticator with a freshly
//! generated P-256 key stands in for a real device.

use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use base64::Engine;
use ciborium::value::Value;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::{Client, TestApp, TestResponse, TEST_ORIGIN};
use comedy_is_art::features::auth::passkeys::{Ceremony, USER_HANDLE};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;
const RP_ID: &str = "localhost";

const UP: u8 = 0x01;
const UV: u8 = 0x04;
const AT: u8 = 0x40;

// ------------------------------------------------------------------ authenticator

/// A software authenticator holding one ES256 credential.
struct Authenticator {
    key: SigningKey,
    cred_id: Vec<u8>,
    counter: u32,
    /// COSE algorithm advertised in the credential public key.
    alg: i64,
    /// COSE curve advertised in the credential public key.
    crv: i64,
}

impl Authenticator {
    fn new() -> Authenticator {
        let mut seed = [0u8; 32];
        rand::fill(&mut seed);
        let mut cred_id = vec![0u8; 16];
        rand::fill(&mut cred_id[..]);
        Authenticator {
            key: SigningKey::from_slice(&seed).expect("key"),
            cred_id,
            counter: 0,
            alg: -7,
            crv: 1,
        }
    }

    fn cose_key(&self) -> Vec<u8> {
        let point = self.key.verifying_key().to_sec1_point(false);
        let b = point.as_bytes();
        let map = Value::Map(vec![
            (Value::Integer(1.into()), Value::Integer(2.into())),
            (Value::Integer(3.into()), Value::Integer(self.alg.into())),
            (Value::Integer((-1).into()), Value::Integer(self.crv.into())),
            (Value::Integer((-2).into()), Value::Bytes(b[1..33].to_vec())),
            (
                Value::Integer((-3).into()),
                Value::Bytes(b[33..65].to_vec()),
            ),
        ]);
        cbor(&map)
    }

    fn sign(&self, auth_data: &[u8], client_data: &[u8]) -> Vec<u8> {
        let mut msg = auth_data.to_vec();
        msg.extend_from_slice(&Sha256::digest(client_data));
        let sig: Signature = self.key.sign(&msg);
        sig.to_der().as_bytes().to_vec()
    }
}

fn cbor(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::ser::into_writer(v, &mut out).expect("cbor");
    out
}

fn client_data(ty: &str, challenge: &str, origin: &str) -> Vec<u8> {
    json!({ "type": ty, "challenge": challenge, "origin": origin, "crossOrigin": false })
        .to_string()
        .into_bytes()
}

fn auth_data(rp_id: &str, flags: u8, counter: u32, attested: Option<(&[u8], &[u8])>) -> Vec<u8> {
    let mut d = Sha256::digest(rp_id.as_bytes()).to_vec();
    d.push(flags);
    d.extend_from_slice(&counter.to_be_bytes());
    if let Some((id, key)) = attested {
        d.extend_from_slice(&[0u8; 16]);
        d.extend_from_slice(&(id.len() as u16).to_be_bytes());
        d.extend_from_slice(id);
        d.extend_from_slice(key);
    }
    d
}

fn attestation_object(auth_data: &[u8]) -> Vec<u8> {
    cbor(&Value::Map(vec![
        (Value::Text("fmt".into()), Value::Text("none".into())),
        (Value::Text("attStmt".into()), Value::Map(vec![])),
        (
            Value::Text("authData".into()),
            Value::Bytes(auth_data.to_vec()),
        ),
    ]))
}

// ------------------------------------------------------------------ HTTP helpers

/// POSTs JSON like `CIA.api`, optionally from another client IP (via the loopback
/// proxy's `X-Forwarded-For`).
async fn post(c: &Client, path: &str, body: Option<Json>, ip: Option<&str>) -> TestResponse {
    let mut b = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::ORIGIN, TEST_ORIGIN)
        .header("x-cia", "1")
        .header(header::ACCEPT, "application/json");
    if body.is_some() {
        b = b.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(ip) = ip {
        b = b.header("x-forwarded-for", ip);
    }
    let body = body.map(|v| v.to_string()).unwrap_or_default();
    c.request(b.body(Body::from(body)).unwrap()).await
}

async fn start_challenge(c: &Client, path: &str) -> String {
    let res = post(c, path, None, None).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    res.json()["publicKey"]["challenge"]
        .as_str()
        .expect("challenge")
        .to_string()
}

/// Knobs for building a registration response.
struct RegOpts {
    origin: String,
    rp_id: String,
    ty: String,
    flags: u8,
    label: String,
}

impl Default for RegOpts {
    fn default() -> Self {
        RegOpts {
            origin: TEST_ORIGIN.into(),
            rp_id: RP_ID.into(),
            ty: "webauthn.create".into(),
            flags: UP | UV | AT,
            label: "Laptop".into(),
        }
    }
}

fn reg_body(a: &Authenticator, challenge: &str, o: &RegOpts) -> Json {
    let cd = client_data(&o.ty, challenge, &o.origin);
    let key = a.cose_key();
    let ad = auth_data(&o.rp_id, o.flags, 0, Some((&a.cred_id, &key)));
    json!({
        "label": o.label,
        "id": B64.encode(&a.cred_id),
        "clientDataJSON": B64.encode(&cd),
        "attestationObject": B64.encode(attestation_object(&ad)),
    })
}

async fn register_with(owner: &Client, a: &Authenticator, o: &RegOpts) -> TestResponse {
    let ch = start_challenge(owner, "/api/auth/passkeys/register/start").await;
    post(
        owner,
        "/api/auth/passkeys/register/finish",
        Some(reg_body(a, &ch, o)),
        None,
    )
    .await
}

async fn register(owner: &Client, a: &Authenticator) {
    let res = register_with(owner, a, &RegOpts::default()).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
}

/// Knobs for building an assertion.
struct SignOpts {
    origin: String,
    rp_id: String,
    ty: String,
    flags: u8,
    user_handle: Option<Vec<u8>>,
}

impl Default for SignOpts {
    fn default() -> Self {
        SignOpts {
            origin: TEST_ORIGIN.into(),
            rp_id: RP_ID.into(),
            ty: "webauthn.get".into(),
            flags: UP | UV,
            user_handle: Some(USER_HANDLE.to_vec()),
        }
    }
}

fn sign_body(a: &Authenticator, challenge: &str, o: &SignOpts) -> Json {
    let cd = client_data(&o.ty, challenge, &o.origin);
    let ad = auth_data(&o.rp_id, o.flags, a.counter, None);
    let sig = a.sign(&ad, &cd);
    json!({
        "id": B64.encode(&a.cred_id),
        "clientDataJSON": B64.encode(&cd),
        "authenticatorData": B64.encode(&ad),
        "signature": B64.encode(sig),
        "userHandle": o.user_handle.as_ref().map(|h| B64.encode(h)),
    })
}

async fn signin_with(
    app: &TestApp,
    a: &Authenticator,
    o: &SignOpts,
    ip: Option<&str>,
) -> TestResponse {
    let c = app.anon();
    let ch = start_challenge(&c, "/api/auth/passkeys/signin/start").await;
    post(
        &c,
        "/api/auth/passkeys/signin/finish",
        Some(sign_body(a, &ch, o)),
        ip,
    )
    .await
}

async fn signin(app: &TestApp, a: &Authenticator) -> TestResponse {
    signin_with(app, a, &SignOpts::default(), None).await
}

fn session_token(res: &TestResponse) -> Option<String> {
    res.headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("cia_session="))
        .map(|c| {
            c.trim_start_matches("cia_session=")
                .split(';')
                .next()
                .unwrap()
                .to_string()
        })
}

fn assert_rejected(res: &TestResponse) {
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.body);
    assert_eq!(res.json()["error"], "That passkey did not work.");
    assert!(session_token(res).is_none(), "no session on failure");
}

fn passkey_count(app: &TestApp) -> i64 {
    app.db()
        .with(|c| c.query_row("SELECT COUNT(*) FROM passkeys", [], |r| r.get(0)))
        .unwrap()
}

fn stored_counter(app: &TestApp) -> i64 {
    app.db()
        .with(|c| c.query_row("SELECT sign_count FROM passkeys", [], |r| r.get(0)))
        .unwrap()
}

// ------------------------------------------------------------------ happy path

#[tokio::test]
async fn registration_options_follow_the_spec() {
    let app = TestApp::new();
    let res = post(
        &app.owner(),
        "/api/auth/passkeys/register/start",
        None,
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.header("cache-control"), Some("no-store"));
    let pk = &res.json()["publicKey"];
    assert_eq!(pk["rp"]["id"], RP_ID);
    assert_eq!(pk["rp"]["name"], "Comedy is Art");
    assert_eq!(pk["user"]["id"], B64.encode(USER_HANDLE));
    assert_eq!(
        pk["pubKeyCredParams"],
        json!([{ "type": "public-key", "alg": -7 }])
    );
    assert_eq!(pk["authenticatorSelection"]["residentKey"], "required");
    assert_eq!(
        pk["authenticatorSelection"]["userVerification"],
        "preferred"
    );
    assert_eq!(pk["attestation"], "none");
    assert_eq!(pk["excludeCredentials"], json!([]));
    let challenge = B64.decode(pk["challenge"].as_str().unwrap()).unwrap();
    assert_eq!(challenge.len(), 32);

    let a = Authenticator::new();
    register(&app.owner(), &a).await;
    let res = post(
        &app.owner(),
        "/api/auth/passkeys/register/start",
        None,
        None,
    )
    .await;
    assert_eq!(
        res.json()["publicKey"]["excludeCredentials"],
        json!([{ "type": "public-key", "id": B64.encode(&a.cred_id) }])
    );
}

#[tokio::test]
async fn signin_options_are_discoverable() {
    let app = TestApp::new();
    let res = post(&app.anon(), "/api/auth/passkeys/signin/start", None, None).await;
    assert_eq!(res.status, StatusCode::OK);
    let pk = &res.json()["publicKey"];
    assert_eq!(pk["allowCredentials"], json!([]));
    assert_eq!(pk["rpId"], RP_ID);
    assert_eq!(pk["userVerification"], "preferred");
    assert_eq!(
        B64.decode(pk["challenge"].as_str().unwrap()).unwrap().len(),
        32
    );
}

#[tokio::test]
async fn register_then_sign_in() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    assert_eq!(passkey_count(&app), 1);
    let (label, key_len, last_used): (String, i64, Option<String>) = app
        .db()
        .with(|c| {
            c.query_row(
                "SELECT label, length(public_key), last_used_at FROM passkeys",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
        })
        .unwrap();
    assert_eq!(label, "Laptop");
    assert_eq!(key_len, 65);
    assert!(last_used.is_none());

    a.counter = 1;
    let res = signin(&app, &a).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(res.json()["redirect"], "/");
    let token = session_token(&res).expect("session cookie");
    let mut c = app.anon();
    c.cookie = Some(token);
    assert_eq!(c.get("/settings").await.status, StatusCode::OK);
    assert_eq!(stored_counter(&app), 1);
    let last_used: Option<String> = app
        .db()
        .with(|c| c.query_row("SELECT last_used_at FROM passkeys", [], |r| r.get(0)))
        .unwrap();
    assert!(last_used.is_some());

    // Counter advances again.
    a.counter = 7;
    assert_eq!(signin(&app, &a).await.status, StatusCode::OK);
    assert_eq!(stored_counter(&app), 7);
}

#[tokio::test]
async fn zero_counter_authenticators_keep_working() {
    let app = TestApp::new();
    let a = Authenticator::new();
    register(&app.owner(), &a).await;
    for _ in 0..3 {
        assert_eq!(signin(&app, &a).await.status, StatusCode::OK);
    }
    assert_eq!(stored_counter(&app), 0);
}

#[tokio::test]
async fn signin_without_user_handle_works_and_wrong_handle_fails() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 1;
    let o = SignOpts {
        user_handle: None,
        ..SignOpts::default()
    };
    assert_eq!(signin_with(&app, &a, &o, None).await.status, StatusCode::OK);
    a.counter = 2;
    let o = SignOpts {
        user_handle: Some(b"someone-else".to_vec()),
        ..SignOpts::default()
    };
    assert_rejected(&signin_with(&app, &a, &o, None).await);
}

#[tokio::test]
async fn long_code_still_works_with_passkeys() {
    let app = TestApp::new();
    register(&app.owner(), &Authenticator::new()).await;
    let res = app
        .anon()
        .post_form("/signin", &[("code", "cia_test")])
        .await;
    assert!(res.redirects_to("/"), "{:?}", res.status);
}

// ------------------------------------------------------------------ sign-in rejections

#[tokio::test]
async fn signin_wrong_origin_is_rejected() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 1;
    for origin in [
        "https://evil.example",
        "http://localhost:8088",
        "http://localhost",
    ] {
        let o = SignOpts {
            origin: origin.into(),
            ..SignOpts::default()
        };
        assert_rejected(&signin_with(&app, &a, &o, Some("10.0.0.1")).await);
    }
    assert_eq!(stored_counter(&app), 0);
}

#[tokio::test]
async fn signin_wrong_rp_id_hash_is_rejected() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 1;
    let o = SignOpts {
        rp_id: "evil.example".into(),
        ..SignOpts::default()
    };
    assert_rejected(&signin_with(&app, &a, &o, None).await);
}

#[tokio::test]
async fn signin_wrong_type_is_rejected() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 1;
    let o = SignOpts {
        ty: "webauthn.create".into(),
        ..SignOpts::default()
    };
    assert_rejected(&signin_with(&app, &a, &o, None).await);
}

#[tokio::test]
async fn signin_without_user_presence_is_rejected() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 1;
    let o = SignOpts {
        flags: UV,
        ..SignOpts::default()
    };
    assert_rejected(&signin_with(&app, &a, &o, None).await);
}

#[tokio::test]
async fn cross_origin_client_data_is_rejected() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 1;
    let c = app.anon();
    let ch = start_challenge(&c, "/api/auth/passkeys/signin/start").await;
    let cd = json!({ "type": "webauthn.get", "challenge": ch, "origin": TEST_ORIGIN, "crossOrigin": true })
        .to_string()
        .into_bytes();
    let ad = auth_data(RP_ID, UP, 1, None);
    let body = json!({
        "id": B64.encode(&a.cred_id),
        "clientDataJSON": B64.encode(&cd),
        "authenticatorData": B64.encode(&ad),
        "signature": B64.encode(a.sign(&ad, &cd)),
    });
    assert_rejected(&post(&c, "/api/auth/passkeys/signin/finish", Some(body), None).await);
}

#[tokio::test]
async fn reused_challenge_is_rejected() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    let c = app.anon();
    let ch = start_challenge(&c, "/api/auth/passkeys/signin/start").await;
    a.counter = 1;
    let res = post(
        &c,
        "/api/auth/passkeys/signin/finish",
        Some(sign_body(&a, &ch, &SignOpts::default())),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    // Same challenge, freshly signed with a higher counter: still refused.
    a.counter = 2;
    let res = post(
        &c,
        "/api/auth/passkeys/signin/finish",
        Some(sign_body(&a, &ch, &SignOpts::default())),
        None,
    )
    .await;
    assert_rejected(&res);
}

#[tokio::test]
async fn failed_attempt_burns_the_challenge() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    let c = app.anon();
    let ch = start_challenge(&c, "/api/auth/passkeys/signin/start").await;
    a.counter = 1;
    let mut bad = sign_body(&a, &ch, &SignOpts::default());
    bad["signature"] = json!(B64.encode(a.sign(b"other", b"data")));
    assert_rejected(&post(&c, "/api/auth/passkeys/signin/finish", Some(bad), None).await);
    let good = sign_body(&a, &ch, &SignOpts::default());
    assert_rejected(&post(&c, "/api/auth/passkeys/signin/finish", Some(good), None).await);
}

#[tokio::test]
async fn expired_challenge_is_rejected() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 1;
    let ch = app
        .state
        .auth
        .issue_challenge(Ceremony::Signin, Duration::ZERO);
    let body = sign_body(&a, &B64.encode(ch), &SignOpts::default());
    assert_rejected(
        &post(
            &app.anon(),
            "/api/auth/passkeys/signin/finish",
            Some(body),
            None,
        )
        .await,
    );
}

#[tokio::test]
async fn made_up_challenge_is_rejected() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 1;
    let body = sign_body(&a, &B64.encode([7u8; 32]), &SignOpts::default());
    assert_rejected(
        &post(
            &app.anon(),
            "/api/auth/passkeys/signin/finish",
            Some(body),
            None,
        )
        .await,
    );
}

#[tokio::test]
async fn registration_challenge_does_not_sign_in() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 1;
    let ch = start_challenge(&app.owner(), "/api/auth/passkeys/register/start").await;
    let body = sign_body(&a, &ch, &SignOpts::default());
    assert_rejected(
        &post(
            &app.anon(),
            "/api/auth/passkeys/signin/finish",
            Some(body),
            None,
        )
        .await,
    );
}

#[tokio::test]
async fn tampered_signature_is_rejected() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 1;

    // Flip a bit in the signature.
    let c = app.anon();
    let ch = start_challenge(&c, "/api/auth/passkeys/signin/start").await;
    let mut body = sign_body(&a, &ch, &SignOpts::default());
    let mut sig = B64.decode(body["signature"].as_str().unwrap()).unwrap();
    let last = sig.len() - 1;
    sig[last] ^= 0x01;
    body["signature"] = json!(B64.encode(&sig));
    assert_rejected(&post(&c, "/api/auth/passkeys/signin/finish", Some(body), None).await);

    // Change the signed authenticator data after signing (raise the counter).
    let ch = start_challenge(&c, "/api/auth/passkeys/signin/start").await;
    let mut body = sign_body(&a, &ch, &SignOpts::default());
    let mut ad = B64
        .decode(body["authenticatorData"].as_str().unwrap())
        .unwrap();
    ad[36] = 9;
    body["authenticatorData"] = json!(B64.encode(&ad));
    assert_rejected(&post(&c, "/api/auth/passkeys/signin/finish", Some(body), None).await);

    // A different key signing for this credential id.
    let ch = start_challenge(&c, "/api/auth/passkeys/signin/start").await;
    let mut imposter = Authenticator::new();
    imposter.cred_id = a.cred_id.clone();
    imposter.counter = 1;
    let body = sign_body(&imposter, &ch, &SignOpts::default());
    assert_rejected(&post(&c, "/api/auth/passkeys/signin/finish", Some(body), None).await);

    // Garbage signature.
    let ch = start_challenge(&c, "/api/auth/passkeys/signin/start").await;
    let mut body = sign_body(&a, &ch, &SignOpts::default());
    body["signature"] = json!(B64.encode([0u8; 8]));
    assert_rejected(&post(&c, "/api/auth/passkeys/signin/finish", Some(body), None).await);

    assert_eq!(stored_counter(&app), 0);
}

#[tokio::test]
async fn unknown_credential_is_rejected() {
    let app = TestApp::new();
    register(&app.owner(), &Authenticator::new()).await;
    let mut stranger = Authenticator::new();
    stranger.counter = 1;
    assert_rejected(&signin(&app, &stranger).await);
}

#[tokio::test]
async fn counter_rollback_is_rejected() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    a.counter = 5;
    assert_eq!(signin(&app, &a).await.status, StatusCode::OK);
    for c in [5, 4, 0] {
        a.counter = c;
        assert_rejected(&signin(&app, &a).await);
    }
    assert_eq!(stored_counter(&app), 5);
    a.counter = 6;
    assert_eq!(signin(&app, &a).await.status, StatusCode::OK);
}

#[tokio::test]
async fn malformed_bodies_are_rejected() {
    let app = TestApp::new();
    let c = app.anon();
    for body in [
        json!({}),
        json!({ "id": "!!", "clientDataJSON": "", "authenticatorData": "", "signature": "" }),
        json!("nope"),
    ] {
        assert_rejected(
            &post(
                &c,
                "/api/auth/passkeys/signin/finish",
                Some(body),
                Some("10.1.1.1"),
            )
            .await,
        );
    }
}

#[tokio::test]
async fn passkey_failures_share_the_code_rate_limiter() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    let ip = Some("203.0.113.9");
    let o = SignOpts {
        origin: "https://evil.example".into(),
        ..SignOpts::default()
    };
    a.counter = 1;
    for _ in 0..5 {
        assert_rejected(&signin_with(&app, &a, &o, ip).await);
    }
    // Now blocked: even a correct passkey gets 429.
    let c = app.anon();
    let res = post(&c, "/api/auth/passkeys/signin/start", None, ip).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    let ch = start_challenge(&c, "/api/auth/passkeys/signin/start").await;
    let res = post(
        &c,
        "/api/auth/passkeys/signin/finish",
        Some(sign_body(&a, &ch, &SignOpts::default())),
        ip,
    )
    .await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(session_token(&res).is_none());

    // And the code form from that IP is blocked too.
    let req = Request::builder()
        .method(Method::POST)
        .uri("/signin")
        .header(header::ORIGIN, TEST_ORIGIN)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "203.0.113.9")
        .body(Body::from("code=cia_test"))
        .unwrap();
    assert_eq!(c.request(req).await.status, StatusCode::TOO_MANY_REQUESTS);

    // Another IP is unaffected.
    assert_eq!(signin(&app, &a).await.status, StatusCode::OK);
}

// ------------------------------------------------------------------ registration rejections

async fn assert_reg_refused(app: &TestApp, a: &Authenticator, o: &RegOpts) {
    let res = register_with(&app.owner(), a, o).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.body);
    assert_eq!(passkey_count(app), 0);
}

#[tokio::test]
async fn non_es256_keys_are_rejected() {
    let app = TestApp::new();
    for (alg, crv) in [(-257, 1), (-8, 1), (-35, 1), (-7, 2), (-7, 3)] {
        let mut a = Authenticator::new();
        a.alg = alg;
        a.crv = crv;
        assert_reg_refused(&app, &a, &RegOpts::default()).await;
    }
}

#[tokio::test]
async fn invalid_curve_point_is_rejected() {
    let app = TestApp::new();
    let a = Authenticator::new();
    let ch = start_challenge(&app.owner(), "/api/auth/passkeys/register/start").await;
    let cd = client_data("webauthn.create", &ch, TEST_ORIGIN);
    let key = cbor(&Value::Map(vec![
        (Value::Integer(1.into()), Value::Integer(2.into())),
        (Value::Integer(3.into()), Value::Integer((-7).into())),
        (Value::Integer((-1).into()), Value::Integer(1.into())),
        (Value::Integer((-2).into()), Value::Bytes(vec![1; 32])),
        (Value::Integer((-3).into()), Value::Bytes(vec![2; 32])),
    ]));
    let ad = auth_data(RP_ID, UP | AT, 0, Some((&a.cred_id, &key)));
    let body = json!({
        "label": "x",
        "id": B64.encode(&a.cred_id),
        "clientDataJSON": B64.encode(&cd),
        "attestationObject": B64.encode(attestation_object(&ad)),
    });
    let res = post(
        &app.owner(),
        "/api/auth/passkeys/register/finish",
        Some(body),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(passkey_count(&app), 0);
}

#[tokio::test]
async fn registration_checks_client_data_and_auth_data() {
    let app = TestApp::new();
    let a = Authenticator::new();
    for o in [
        RegOpts {
            origin: "https://evil.example".into(),
            ..RegOpts::default()
        },
        RegOpts {
            rp_id: "evil.example".into(),
            ..RegOpts::default()
        },
        RegOpts {
            ty: "webauthn.get".into(),
            ..RegOpts::default()
        },
        RegOpts {
            flags: UV | AT,
            ..RegOpts::default()
        },
        RegOpts {
            flags: UP | UV,
            ..RegOpts::default()
        },
    ] {
        assert_reg_refused(&app, &a, &o).await;
    }
}

#[tokio::test]
async fn registration_challenge_is_single_use_and_expires() {
    let app = TestApp::new();
    let owner = app.owner();
    let a = Authenticator::new();
    let ch = start_challenge(&owner, "/api/auth/passkeys/register/start").await;
    let body = reg_body(&a, &ch, &RegOpts::default());
    let res = post(
        &owner,
        "/api/auth/passkeys/register/finish",
        Some(body),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED);
    let b = Authenticator::new();
    let body = reg_body(&b, &ch, &RegOpts::default());
    let res = post(
        &owner,
        "/api/auth/passkeys/register/finish",
        Some(body),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);

    let ch = app
        .state
        .auth
        .issue_challenge(Ceremony::Register, Duration::ZERO);
    let body = reg_body(&b, &B64.encode(ch), &RegOpts::default());
    let res = post(
        &owner,
        "/api/auth/passkeys/register/finish",
        Some(body),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);

    // A sign-in challenge cannot register.
    let ch = start_challenge(&app.anon(), "/api/auth/passkeys/signin/start").await;
    let body = reg_body(&b, &ch, &RegOpts::default());
    let res = post(
        &owner,
        "/api/auth/passkeys/register/finish",
        Some(body),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(passkey_count(&app), 1);
}

#[tokio::test]
async fn registration_id_must_match_auth_data() {
    let app = TestApp::new();
    let a = Authenticator::new();
    let ch = start_challenge(&app.owner(), "/api/auth/passkeys/register/start").await;
    let mut body = reg_body(&a, &ch, &RegOpts::default());
    body["id"] = json!(B64.encode([9u8; 16]));
    let res = post(
        &app.owner(),
        "/api/auth/passkeys/register/finish",
        Some(body),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(passkey_count(&app), 0);
}

#[tokio::test]
async fn trailing_bytes_in_auth_data_are_rejected() {
    let app = TestApp::new();
    let a = Authenticator::new();
    let ch = start_challenge(&app.owner(), "/api/auth/passkeys/register/start").await;
    let cd = client_data("webauthn.create", &ch, TEST_ORIGIN);
    let mut ad = auth_data(RP_ID, UP | AT, 0, Some((&a.cred_id, &a.cose_key())));
    ad.push(0);
    let body = json!({
        "label": "x",
        "id": B64.encode(&a.cred_id),
        "clientDataJSON": B64.encode(&cd),
        "attestationObject": B64.encode(attestation_object(&ad)),
    });
    let res = post(
        &app.owner(),
        "/api/auth/passkeys/register/finish",
        Some(body),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn same_credential_twice_conflicts() {
    let app = TestApp::new();
    let a = Authenticator::new();
    register(&app.owner(), &a).await;
    let res = register_with(&app.owner(), &a, &RegOpts::default()).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(passkey_count(&app), 1);
}

#[tokio::test]
async fn label_is_required_and_at_most_60() {
    let app = TestApp::new();
    for label in ["", "   ", &"x".repeat(61)] {
        let o = RegOpts {
            label: label.to_string(),
            ..RegOpts::default()
        };
        let res = register_with(&app.owner(), &Authenticator::new(), &o).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{label:?}");
    }
    let o = RegOpts {
        label: "é".repeat(60),
        ..RegOpts::default()
    };
    let res = register_with(&app.owner(), &Authenticator::new(), &o).await;
    assert_eq!(res.status, StatusCode::CREATED);
}

// ------------------------------------------------------------------ removal and access

#[tokio::test]
async fn removal_works() {
    let app = TestApp::new();
    let mut a = Authenticator::new();
    register(&app.owner(), &a).await;
    let id: i64 = app
        .db()
        .with(|c| c.query_row("SELECT id FROM passkeys", [], |r| r.get(0)))
        .unwrap();
    let path = format!("/api/auth/passkeys/{id}");
    let res = app.owner().api(Method::DELETE, &path, None).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(passkey_count(&app), 0);
    let res = app.owner().api(Method::DELETE, &path, None).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    a.counter = 1;
    assert_rejected(&signin(&app, &a).await);
}

#[tokio::test]
async fn owner_routes_refuse_anonymous_and_guests() {
    let app = TestApp::new();
    register(&app.owner(), &Authenticator::new()).await;
    let a = Authenticator::new();
    let ch = start_challenge(&app.owner(), "/api/auth/passkeys/register/start").await;
    let body = reg_body(&a, &ch, &RegOpts::default());
    for (name, c) in [
        ("anon", app.anon()),
        ("tech", app.guest(GuestKind::Tech, None, &[])),
        ("cowriter", app.guest(GuestKind::Cowriter, None, &[])),
        ("cast", app.guest(GuestKind::Cast, None, &[])),
    ] {
        let want = if name == "anon" {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::FORBIDDEN
        };
        let res = post(&c, "/api/auth/passkeys/register/start", None, None).await;
        assert_eq!(res.status, want, "{name} start");
        let res = post(
            &c,
            "/api/auth/passkeys/register/finish",
            Some(body.clone()),
            None,
        )
        .await;
        assert_eq!(res.status, want, "{name} finish");
        let res = c.api(Method::DELETE, "/api/auth/passkeys/1", None).await;
        assert_eq!(res.status, want, "{name} delete");
    }
    assert_eq!(passkey_count(&app), 1);
}

#[tokio::test]
async fn passkey_apis_need_the_csrf_marker() {
    let app = TestApp::new();
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/passkeys/signin/start")
        .header(header::ORIGIN, "https://evil.example")
        .header("x-cia", "1")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.anon().request(req).await.status, StatusCode::FORBIDDEN);
}

// ------------------------------------------------------------------ pages

#[tokio::test]
async fn signin_page_offers_a_passkey() {
    let app = TestApp::new();
    let res = app.anon().get("/signin").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("Sign in with a passkey"));
    assert!(res.body.contains("data-passkey-signin hidden"));
    assert!(res.body.contains("js/auth.js"));
    assert!(res.body.contains("Sign in with code"));
    assert!(!res.body.contains("style="));
    assert!(!res.body.contains("<script>"));
}

#[tokio::test]
async fn settings_lists_passkeys() {
    let app = TestApp::new();
    let res = app.owner().get("/settings").await;
    assert!(res.body.contains("No passkeys yet"));
    assert!(res.body.contains("Add a passkey"));

    let mut a = Authenticator::new();
    let o = RegOpts {
        label: "Phone <b>".into(),
        ..RegOpts::default()
    };
    assert_eq!(
        register_with(&app.owner(), &a, &o).await.status,
        StatusCode::CREATED
    );
    let res = app.owner().get("/settings").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("Phone &#60;b&#62;") || res.body.contains("Phone &lt;b&gt;"));
    assert!(!res.body.contains("Phone <b>"));
    assert!(res.body.contains("never used"));
    assert!(res.body.contains("data-passkey-remove="));
    assert!(res.body.contains("js/settings.js"));
    assert!(!res.body.contains("style="));
    assert!(!res.body.contains("<script>"));

    a.counter = 1;
    assert_eq!(signin(&app, &a).await.status, StatusCode::OK);
    let res = app.owner().get("/settings").await;
    assert!(res.body.contains("last used"));
}

#[tokio::test]
async fn setup_offers_a_passkey() {
    let app = TestApp::empty();
    let code = app.state.auth.issue_setup_code(Duration::from_secs(60));
    let res = app.anon().post_form("/setup", &[("code", &code)]).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("data-passkey-register"));
    assert!(res.body.contains("Add a passkey"));
}
