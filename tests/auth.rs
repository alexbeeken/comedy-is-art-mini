//! Auth: first-run setup, sign-in with the password or a guest code, rate limiting,
//! sign-out, `reset-code`, and what may (not) be stored. The password and PIN lock and
//! the steps after a first factor are in `tests/credentials.rs`.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use comedy_is_art::app::{self, AppState, Config};
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::db::Db;
use comedy_is_art::core::testing::{Client, TestApp, TestResponse, TEST_ORIGIN, TEST_PASSWORD};
use comedy_is_art::core::time;
use comedy_is_art::features::auth::{
    format_setup_code, reset_long_code, AuthState, BACKOFF_MAX, SETUP_CODE_TTL,
};
use tower::ServiceExt;

// ------------------------------------------------------------------ helpers

/// POSTs `code=<code>` to `path`, optionally from another client IP (via the loopback
/// proxy's `X-Forwarded-For`).
async fn post_code(c: &Client, path: &str, code: &str, ip: Option<&str>) -> TestResponse {
    let body = format!("code={}", urlencode(code));
    let mut b = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::ORIGIN, TEST_ORIGIN)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if let Some(ip) = ip {
        b = b.header("x-forwarded-for", ip);
    }
    c.request(b.body(Body::from(body)).unwrap()).await
}

/// The password setup is given in these tests.
const SETUP_PASSWORD: &str = "a setup password";
/// And the PIN.
const SETUP_PIN: &str = "271828";

/// POSTs the setup form: the setup code and a new password, twice.
async fn post_setup(c: &Client, code: &str) -> TestResponse {
    c.post_form(
        "/setup",
        &[
            ("code", code),
            ("password", SETUP_PASSWORD),
            ("confirm", SETUP_PASSWORD),
            ("pin", SETUP_PIN),
            ("pin_confirm", SETUP_PIN),
        ],
    )
    .await
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The `cia_session` token a response sets.
fn session_token(res: &TestResponse) -> String {
    let c = res
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("cia_session="))
        .expect("session cookie");
    c.trim_start_matches("cia_session=")
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

fn with_cookie(app: &TestApp, token: &str) -> Client {
    let mut c = app.anon();
    c.cookie = Some(token.to_string());
    c
}

fn future(days: i64) -> String {
    time::fmt_utc(chrono::Utc::now() + chrono::Duration::days(days))
}

const OWNER_ROUTES: [&str; 4] = ["/", "/settings", "/sketch/board", "/calendar"];

// ------------------------------------------------------------------ first run

#[tokio::test]
async fn fresh_db_redirects_every_route_to_setup() {
    let app = TestApp::empty();
    let anon = app.anon();
    for path in ["/", "/signin", "/settings", "/g", "/api/timer"] {
        assert!(anon.get(path).await.redirects_to("/setup"), "{path}");
    }
    assert!(anon
        .post_form("/signin", &[("code", "cia_test")])
        .await
        .redirects_to("/setup"));
    let res = anon.get("/setup").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("name=\"code\""));
    assert!(res.body.contains("name=\"password\""));
    assert!(res.body.contains("name=\"confirm\""));
    assert!(res.body.contains("name=\"pin\""));
}

#[tokio::test]
async fn setup_code_creates_owner_once() {
    let app = TestApp::empty();
    let code = app.state.auth.issue_setup_code(SETUP_CODE_TTL);
    assert_eq!(code.len(), 12);
    assert!(code.bytes().all(|b| b.is_ascii_digit()));
    let anon = app.anon();

    let res = post_setup(&anon, "0000-0000-0000").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.body.contains("That setup code did not work."));
    assert!(res.header("set-cookie").is_none());

    // A password that will not do is refused before the setup code is looked at, so
    // the code is still good afterwards.
    let fine = "long enough one";
    for (password, confirm, pin, why) in [
        ("short", "short", SETUP_PIN, "at least 12"),
        (
            "11112222333344",
            "11112222333344",
            SETUP_PIN,
            "harder to guess",
        ),
        (fine, "another long one", SETUP_PIN, "not the same"),
        (
            "cia_looks-like-a-code",
            "cia_looks-like-a-code",
            SETUP_PIN,
            "cannot start with",
        ),
        (fine, fine, "12", "4 to 8 digits"),
        (fine, fine, "", "4 to 8 digits"),
    ] {
        let res = anon
            .post_form(
                "/setup",
                &[
                    ("code", &code),
                    ("password", password),
                    ("confirm", confirm),
                    ("pin", pin),
                    ("pin_confirm", pin),
                ],
            )
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{why}");
        assert!(res.body.contains(why), "{why}");
        assert!(res.header("set-cookie").is_none());
    }

    // Formatted as printed, with separators.
    let res = post_setup(&anon, &format_setup_code(&code)).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.header("cache-control"), Some("no-store"));
    assert!(res.body.contains("Your PIN and backup password are set"));
    assert!(!res.body.contains("cia_"), "no code is shown any more");
    let owner = with_cookie(&app, &session_token(&res));
    assert_eq!(owner.get("/").await.status, StatusCode::OK);

    // Gone for good, and the code cannot be reused.
    assert_eq!(anon.get("/setup").await.status, StatusCode::NOT_FOUND);
    assert_eq!(owner.get("/setup").await.status, StatusCode::NOT_FOUND);
    assert_eq!(post_setup(&anon, &code).await.status, StatusCode::NOT_FOUND);
    assert!(!app.state.auth.take_setup_code(&code));

    // The password signs in, as far as the PIN chosen with it.
    let res = post_code(&app.anon(), "/signin", SETUP_PASSWORD, None).await;
    assert!(res.redirects_to("/signin/pin"));
}

#[test]
fn setup_code_is_single_use_and_expires() {
    let auth = AuthState::default();
    assert!(!auth.take_setup_code(""), "no code issued");
    let code = auth.issue_setup_code(SETUP_CODE_TTL);
    assert!(!auth.take_setup_code("123412341234x"));
    assert!(auth.take_setup_code(&format!(" {} ", format_setup_code(&code))));
    assert!(!auth.take_setup_code(&code), "reused");

    let code = auth.issue_setup_code(Duration::ZERO);
    assert!(!auth.take_setup_code(&code), "expired");

    // A new code replaces the old one.
    let old = auth.issue_setup_code(SETUP_CODE_TTL);
    let new = auth.issue_setup_code(SETUP_CODE_TTL);
    if old != new {
        assert!(!auth.take_setup_code(&old));
    }
    assert!(auth.take_setup_code(&new));
}

#[tokio::test]
async fn expired_setup_code_fails() {
    let app = TestApp::empty();
    let code = app.state.auth.issue_setup_code(Duration::ZERO);
    let res = post_setup(&app.anon(), &code).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.body.contains("That setup code did not work."));
    assert!(app.anon().get("/").await.redirects_to("/setup"));
}

#[tokio::test]
async fn setup_is_rate_limited() {
    let app = TestApp::empty();
    let code = app.state.auth.issue_setup_code(SETUP_CODE_TTL);
    let anon = app.anon();
    for _ in 0..5 {
        let res = post_setup(&anon, "111111111111").await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    }
    let res = post_setup(&anon, &code).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(res.body.contains("Too many attempts"));
    assert!(app.anon().get("/").await.redirects_to("/setup"), "no owner");
}

// ------------------------------------------------------------------ sign-in

#[tokio::test]
async fn password_signs_in_and_wrong_code_does_not() {
    let app = TestApp::new(); // the owner's password is `TEST_PASSWORD`
    let anon = app.anon();
    assert_eq!(anon.get("/signin").await.status, StatusCode::OK);

    let res = post_code(&anon, "/signin", "cia_wrong", None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.body.contains("That code did not work."));
    assert!(res.header("set-cookie").is_none());

    // With a password, the old long code is dead.
    let res = post_code(&anon, "/signin", "cia_test", None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.header("set-cookie").is_none());

    // The password is the first half: the PIN follows it, as it follows a passkey.
    let res = post_code(&anon, "/signin", TEST_PASSWORD, None).await;
    assert!(res.redirects_to("/signin/pin"));
    let cookie = res.header("set-cookie").unwrap();
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");
    assert!(cookie.contains("Path=/"), "{cookie}");
    assert!(!cookie.contains("Secure"), "http public URL: {cookie}");
    let owner = with_cookie(&app, &session_token(&res));
    assert!(
        owner.get("/").await.redirects_to("/signin"),
        "PIN still owed"
    );
    let res = owner
        .post_form(
            "/signin/pin",
            &[("pin", comedy_is_art::core::testing::TEST_PIN)],
        )
        .await;
    assert!(res.redirects_to("/"), "{:?}", res.location());
    for path in OWNER_ROUTES {
        assert_eq!(owner.get(path).await.status, StatusCode::OK, "{path}");
    }
    // 30-day owner session.
    let expires: String = app.db().with(|c| {
        c.query_row(
            "SELECT expires_at FROM sessions WHERE role = 'owner' ORDER BY created_at DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    let days = (time::parse_utc(&expires).unwrap() - chrono::Utc::now()).num_days();
    assert!((29..=30).contains(&days), "{days}");
}

#[tokio::test]
async fn every_failure_looks_the_same() {
    let app = TestApp::new();
    let expired = app.guest_code(GuestKind::Tech, None, &[], &future(-1)).1;
    let revoked = {
        let (id, code) = app.guest_code(GuestKind::Cast, None, &[], &future(5));
        app.db().with(|c| {
            c.execute(
                "UPDATE guest_codes SET revoked_at = ?1 WHERE id = ?2",
                (time::now_utc(), id),
            )
            .unwrap()
        });
        code
    };
    let long_input = "x".repeat(5000);
    let mut bodies = Vec::new();
    for (i, code) in [
        "cia_nope",
        "",
        expired.as_str(),
        revoked.as_str(),
        long_input.as_str(),
    ]
    .iter()
    .enumerate()
    {
        let ip = format!("198.51.100.{i}");
        let res = post_code(&app.anon(), "/signin", code, Some(&ip)).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{i}");
        assert!(res.header("set-cookie").is_none());
        bodies.push(res.body);
    }
    assert!(bodies.windows(2).all(|w| w[0] == w[1]), "identical errors");
}

#[tokio::test]
async fn sixth_failure_is_blocked_per_ip() {
    let app = TestApp::new();
    let anon = app.anon();
    for i in 0..5 {
        let res = post_code(&anon, "/signin", "cia_wrong", Some("203.0.113.7")).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "attempt {}", i + 1);
    }
    // Blocked now, even with the right password.
    let res = post_code(&anon, "/signin", TEST_PASSWORD, Some("203.0.113.7")).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(res.body.contains("Too many attempts"));
    assert!(res.header("set-cookie").is_none());
    // Another client IP is unaffected.
    let res = post_code(&anon, "/signin", TEST_PASSWORD, Some("203.0.113.8")).await;
    assert!(res.redirects_to("/signin/pin"));
    // Behind the loopback proxy the limit applies to the forwarded client IP.
    assert!(app
        .state
        .auth
        .blocked_for("203.0.113.7".parse().unwrap())
        .is_some());
}

#[test]
fn backoff_grows_and_is_capped() {
    let auth = AuthState::default();
    let ip: IpAddr = "192.0.2.1".parse().unwrap();
    for _ in 0..4 {
        auth.record_failure(ip);
        assert!(auth.blocked_for(ip).is_none(), "free failures");
    }
    auth.record_failure(ip);
    let first = auth.blocked_for(ip).expect("blocked after 5");
    for _ in 0..4 {
        auth.record_failure(ip);
    }
    let later = auth.blocked_for(ip).unwrap();
    assert!(later > first * 8, "{first:?} -> {later:?}");
    for _ in 0..50 {
        auth.record_failure(ip);
    }
    let capped = auth.blocked_for(ip).unwrap();
    assert!(capped <= BACKOFF_MAX && capped > BACKOFF_MAX - Duration::from_secs(5));
    auth.record_success(ip);
    assert!(auth.blocked_for(ip).is_none());
}

#[tokio::test]
async fn guest_codes_sign_in_to_guest_view_only() {
    let app = TestApp::new();
    let s = app.add_script("Waving back", "final", "");
    let show = app.add_show("Winter", &[s]);
    for kind in [GuestKind::Tech, GuestKind::Cowriter, GuestKind::Cast] {
        let expires = future(3);
        let (id, code) = app.guest_code(kind, Some(show), &[s], &expires);
        let res = post_code(&app.anon(), "/signin", &code, None).await;
        assert!(res.redirects_to("/g"), "{kind:?}: {:?}", res.status);
        let token = session_token(&res);

        let (role, code_id, sess_exp, used): (String, i64, String, Option<String>) =
            app.db().with(|c| {
                c.query_row(
                    "SELECT s.role, s.guest_code_id, s.expires_at, g.last_used_at
                     FROM sessions s JOIN guest_codes g ON g.id = s.guest_code_id
                     WHERE g.id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap()
            });
        assert_eq!(role, kind.as_str());
        assert_eq!(code_id, id);
        assert_eq!(sess_exp, expires);
        assert!(used.is_some(), "last_used_at updated");

        let guest = with_cookie(&app, &token);
        assert_eq!(guest.get("/g").await.status, StatusCode::OK);
        for path in OWNER_ROUTES {
            assert!(guest.get(path).await.redirects_to("/g"), "{kind:?} {path}");
        }
        // The only owner-only API the scaffold has so far (other /api stubs take `Viewer`).
        assert_eq!(
            guest
                .api(Method::PUT, "/api/scripts/1", Some(serde_json::json!({})))
                .await
                .status,
            StatusCode::FORBIDDEN,
            "{kind:?}"
        );
        assert!(guest
            .post_form("/settings/theme", &[("theme", "notebook")])
            .await
            .redirects_to("/g"));
        assert!(guest
            .post_form("/settings/sign-out-everywhere", &[])
            .await
            .redirects_to("/g"));
    }
}

#[tokio::test]
async fn revoked_and_expired_guest_codes_fail() {
    let app = TestApp::new();
    let (_, expired) = app.guest_code(GuestKind::Tech, None, &[], &future(-1));
    let (id, revoked) = app.guest_code(GuestKind::Cowriter, None, &[], &future(1));
    app.db().with(|c| {
        c.execute(
            "UPDATE guest_codes SET revoked_at = ?1 WHERE id = ?2",
            (time::now_utc(), id),
        )
        .unwrap()
    });
    for code in [expired, revoked] {
        let res = post_code(&app.anon(), "/signin", &code, None).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
        assert!(res.header("set-cookie").is_none());
    }
}

// ------------------------------------------------------------------ sign-out, reset

#[tokio::test]
async fn signout_ends_only_this_session() {
    let app = TestApp::new();
    let a = app.owner();
    let b = app.owner();
    let res = a.post_form("/signout", &[]).await;
    assert!(res.redirects_to("/signin"));
    assert!(res
        .header("set-cookie")
        .unwrap()
        .starts_with("cia_session="));
    assert!(a.get("/").await.redirects_to("/signin"));
    assert_eq!(b.get("/").await.status, StatusCode::OK);
    // Signing out without a session is harmless.
    assert!(app
        .anon()
        .post_form("/signout", &[])
        .await
        .redirects_to("/signin"));
}

#[tokio::test]
async fn reset_code_removes_the_password_and_ends_owner_sessions() {
    let app = TestApp::new();
    let owner = app.owner();
    let guest = app.guest(GuestKind::Tech, None, &[]);
    let code = app.db().with(|c| reset_long_code(c)).unwrap().unwrap();
    assert!(code.starts_with("cia_") && code.len() == 47);
    assert!(owner.get("/").await.redirects_to("/signin"));
    assert_eq!(guest.get("/g").await.status, StatusCode::OK);
    // Neither the old password nor the old code gets in, and with no password left
    // a wrong one has nothing to lock.
    for old in [TEST_PASSWORD, "cia_test"] {
        let res = post_code(&app.anon(), "/signin", old, None).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{old}");
        assert!(res.body.contains("That code did not work."));
    }
    // The recovery code gets as far as choosing a new password, and no further.
    let res = post_code(&app.anon(), "/signin", &code, None).await;
    assert!(res.redirects_to("/signin/finish"));
    let pending = with_cookie(&app, &session_token(&res));
    assert!(pending.get("/").await.redirects_to("/signin"));
    let res = pending
        .post_form(
            "/signin/finish",
            &[
                ("password", "a brand new one"),
                ("confirm", "a brand new one"),
            ],
        )
        .await;
    assert!(res.redirects_to("/"));
    assert_eq!(pending.get("/").await.status, StatusCode::OK);
    // From then on the recovery code is spent and the new password works.
    let res = post_code(&app.anon(), "/signin", &code, None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(post_code(&app.anon(), "/signin", "a brand new one", None)
        .await
        .redirects_to("/signin/pin"));

    let empty = TestApp::empty();
    assert!(empty.db().with(|c| reset_long_code(c)).unwrap().is_none());
}

// ------------------------------------------------------------------ storage, cookies

/// Every TEXT and BLOB value in every table.
fn all_stored_values(db: &Db) -> Vec<Vec<u8>> {
    db.with(|c| {
        let tables: Vec<String> = c
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut out = Vec::new();
        for t in tables {
            let mut st = c.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
            let n = st.column_count();
            let mut rows = st.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                for i in 0..n {
                    match row.get_ref(i).unwrap() {
                        rusqlite::types::ValueRef::Text(b) | rusqlite::types::ValueRef::Blob(b) => {
                            out.push(b.to_vec())
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    })
}

#[tokio::test]
async fn database_never_holds_a_usable_secret() {
    let app = TestApp::empty();
    let setup = app.state.auth.issue_setup_code(SETUP_CODE_TTL);
    let res = post_setup(&app.anon(), &setup).await;
    assert_eq!(res.status, StatusCode::OK);
    let mut tokens = vec![session_token(&res)];

    let res = post_code(&app.anon(), "/signin", SETUP_PASSWORD, None).await;
    tokens.push(session_token(&res));
    let (_, guest) = app.guest_code(GuestKind::Cast, None, &[], &future(2));
    let res = post_code(&app.anon(), "/signin", &guest, None).await;
    tokens.push(session_token(&res));

    let mut secrets = vec![
        setup.clone(),
        format_setup_code(&setup),
        SETUP_PASSWORD.to_string(),
        "271828".to_string(),
        guest.clone(),
        guest[3..].to_string(),
    ];
    secrets.extend(tokens);
    let values = all_stored_values(app.db());
    assert!(!values.is_empty());
    for s in &secrets {
        let needle = s.as_bytes();
        for v in &values {
            assert!(
                !v.windows(needle.len()).any(|w| w == needle),
                "a secret is stored in the database"
            );
        }
    }
    let sessions: i64 = app
        .db()
        .with(|c| c.query_row("SELECT count(*) FROM sessions", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(sessions, 3);
}

#[tokio::test]
async fn cookies_are_secure_on_https() {
    let origin = "https://comedy.example";
    let state = AppState::new(
        Db::open_in_memory().unwrap(),
        Config {
            data_dir: std::env::temp_dir(),
            bind: "127.0.0.1:0".into(),
            public_url: origin.into(),
            android_certs: Vec::new(),
        },
    );
    app::startup(&state);
    let router = app::router(state.clone());
    let send = |path: &str, code: &str| {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(format!(
                "code={}&password=a+setup+password&confirm=a+setup+password&pin=271828&pin_confirm=271828",
                urlencode(code)
            )))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
        router.clone().oneshot(req)
    };
    let setup = state.auth.issue_setup_code(SETUP_CODE_TTL);
    let res = send("/setup", &setup).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let cookie = res.headers()[header::SET_COOKIE].to_str().unwrap();
    for attr in ["HttpOnly", "SameSite=Lax", "Secure", "Path=/"] {
        assert!(cookie.contains(attr), "{attr} missing: {cookie}");
    }
    let res = send("/signin", SETUP_PASSWORD).await.unwrap();
    assert!(res.status().is_redirection());
    let cookie = res.headers()[header::SET_COOKIE].to_str().unwrap();
    for attr in ["HttpOnly", "SameSite=Lax", "Secure"] {
        assert!(cookie.contains(attr), "{attr} missing: {cookie}");
    }
}
