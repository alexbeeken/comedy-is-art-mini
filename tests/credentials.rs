//! The owner's PIN and backup password: the lock after a wrong one (an hour, then an
//! hour more each time), the steps a sign-in can owe (the PIN after a passkey, finishing
//! setup), the Settings pages that change them, and the Android asset links. Passkey
//! sign-in itself, up to the PIN, is in `tests/passkeys.rs`.

use std::time::Duration;

use axum::http::StatusCode;
use comedy_is_art::app::{Config, ANDROID_PACKAGE};
use comedy_is_art::core::auth;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::{Client, TestApp, TestResponse, TEST_PASSWORD, TEST_PIN};
use comedy_is_art::core::time;
use comedy_is_art::features::auth::credentials::{wait_text, PENDING_MINUTES};
use comedy_is_art::features::auth::reset_long_code;

const PIN: &str = TEST_PIN;

// ------------------------------------------------------------------ helpers

async fn sign_in(c: &Client, code: &str) -> TestResponse {
    c.post_form("/signin", &[("code", code)]).await
}

fn session_token(res: &TestResponse) -> String {
    res.headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("cia_session="))
        .expect("session cookie")
        .trim_start_matches("cia_session=")
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

fn with_cookie(c: &Client, res: &TestResponse) -> Client {
    let mut c = c.clone();
    c.cookie = Some(session_token(res));
    c
}

/// `(failures, minutes until the lock ends)` for the password or the PIN.
fn lock(app: &TestApp, kind: &str) -> (i64, Option<i64>) {
    app.db().with(|c| {
        c.query_row(
            "SELECT failures, locked_until FROM auth_secrets WHERE kind = ?1",
            [kind],
            |r| {
                let until: Option<String> = r.get(1)?;
                Ok((
                    r.get(0)?,
                    until
                        .map(|u| (time::parse_utc(&u).unwrap() - chrono::Utc::now()).num_minutes()),
                ))
            },
        )
        .unwrap()
    })
}

/// Lets the lock run out, as if the time had passed. The failure count stays.
fn lock_runs_out(app: &TestApp, kind: &str) {
    let past = time::fmt_utc(chrono::Utc::now() - chrono::Duration::seconds(1));
    app.db().with(|c| {
        c.execute(
            "UPDATE auth_secrets SET locked_until = ?1 WHERE kind = ?2",
            (past, kind),
        )
        .unwrap()
    });
}

/// A client whose passkey was accepted and who still owes the PIN: the pending session
/// a passkey sign-in starts (`tests/passkeys.rs` gets here with a real assertion).
fn owes_pin(app: &TestApp) -> Client {
    let token = auth::new_session_token();
    let now = chrono::Utc::now();
    app.db().with(|c| {
        c.execute(
            "INSERT INTO sessions (token_hash, role, created_at, expires_at, last_seen_at, pending)
             VALUES (?1, 'owner', ?2, ?3, ?2, 'pin')",
            (
                auth::hash_token(&token),
                time::fmt_utc(now),
                time::fmt_utc(now + chrono::Duration::minutes(PENDING_MINUTES)),
            ),
        )
        .unwrap()
    });
    let mut c = app.anon();
    c.cookie = Some(token);
    c
}

// ------------------------------------------------------------------ password lock

#[tokio::test]
async fn a_wrong_password_locks_for_an_hour_then_an_hour_more_each_time() {
    let app = TestApp::new();
    let anon = app.anon();

    let res = sign_in(&anon, "not-the-password").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.body.contains("locked for 1 hour"), "{}", res.body);
    assert!(res.header("set-cookie").is_none());
    let (failures, minutes) = lock(&app, "password");
    assert_eq!(failures, 1);
    assert!((58..=60).contains(&minutes.unwrap()), "{minutes:?}");

    // Locked: even the right password is refused, unchecked and uncounted.
    for attempt in [TEST_PASSWORD, "another-wrong-one"] {
        let res = sign_in(&anon, attempt).await;
        assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS, "{attempt}");
        assert!(res.body.contains("Password sign-in is locked"));
        assert!(res.header("set-cookie").is_none());
    }
    assert_eq!(lock(&app, "password").0, 1, "locked attempts do not count");
    assert!(
        app.state
            .auth
            .blocked_for("127.0.0.1".parse().unwrap())
            .is_none(),
        "nor do they slow the address down"
    );

    // The hour passes. The next wrong one locks for two, the one after for three.
    for (n, text) in [(2, "locked for 2 hours"), (3, "locked for 3 hours")] {
        lock_runs_out(&app, "password");
        let res = sign_in(&anon, "still-not-it").await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
        assert!(res.body.contains(text), "{}", res.body);
        let (failures, minutes) = lock(&app, "password");
        assert_eq!(failures, n);
        let m = minutes.unwrap();
        assert!((n * 60 - 2..=n * 60).contains(&m), "{m}");
    }

    // Once it has run out, the right password gets on (to the PIN) and wipes the count.
    lock_runs_out(&app, "password");
    assert!(sign_in(&anon, TEST_PASSWORD)
        .await
        .redirects_to("/signin/pin"));
    assert_eq!(lock(&app, "password"), (0, None));
    lock_runs_out(&app, "password");
    let res = sign_in(&anon, "wrong-again").await;
    assert!(res.body.contains("locked for 1 hour"), "back to one hour");
}

#[tokio::test]
async fn codes_and_empty_input_never_touch_the_password_lock() {
    let app = TestApp::new();
    let (_, guest) = app.guest_code(
        GuestKind::Cast,
        None,
        &[],
        &time::fmt_utc(chrono::Utc::now() + chrono::Duration::days(2)),
    );
    // A mistyped guest code, an old long code, nothing at all, and far too much.
    let mistyped = format!("{}x", &guest[..guest.len() - 1]);
    let huge = "x".repeat(5000);
    for (i, input) in ["cg_nope", &mistyped, "cia_test", "", &huge]
        .iter()
        .enumerate()
    {
        let res = sign_in(&app.anon(), input).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{i}");
        assert!(res.body.contains("That code did not work."), "{i}");
    }
    assert_eq!(lock(&app, "password"), (0, None));

    // (Five wrong codes slowed this address down; that is the other limiter. Clear it.)
    app.state.auth.record_success("127.0.0.1".parse().unwrap());

    // While the password is locked, guests still get in with their codes.
    sign_in(&app.anon(), "a-wrong-password").await;
    assert_eq!(lock(&app, "password").0, 1);
    assert!(sign_in(&app.anon(), &guest).await.redirects_to("/g"));
    assert_eq!(lock(&app, "password").0, 1);
}

#[tokio::test]
async fn reset_code_lifts_the_locks() {
    let app = TestApp::new();
    sign_in(&app.anon(), "a-wrong-password").await;
    let c = owes_pin(&app);
    c.post_form("/signin/pin", &[("pin", "0000")]).await;
    assert_eq!(lock(&app, "pin").0, 1);

    let code = app.db().with(|c| reset_long_code(c)).unwrap().unwrap();
    assert_eq!(lock(&app, "pin"), (0, None), "the PIN stays, unlocked");
    let passwords: i64 = app
        .db()
        .with(|c| {
            c.query_row(
                "SELECT count(*) FROM auth_secrets WHERE kind = 'password'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(passwords, 0);
    // The recovery code leads to choosing a password; the PIN is not asked for again.
    let res = sign_in(&app.anon(), &code).await;
    assert!(res.redirects_to("/signin/finish"));
    let page = with_cookie(&app.anon(), &res).get("/signin/finish").await;
    assert!(page.body.contains("name=\"password\""));
    assert!(!page.body.contains("name=\"pin\""));
}

#[test]
fn waits_read_in_hours_and_minutes() {
    for (secs, text) in [
        (1, "1 minute"),
        (60, "1 minute"),
        (61, "2 minutes"),
        (3599, "1 hour"),
        (3600, "1 hour"),
        (3601, "1 hour 1 minute"),
        (2 * 3600 + 5 * 60, "2 hours 5 minutes"),
        (3 * 3600, "3 hours"),
    ] {
        assert_eq!(wait_text(Duration::from_secs(secs)), text, "{secs}");
    }
}

// ------------------------------------------------------------------ PIN step

#[tokio::test]
async fn the_backup_password_goes_on_to_the_pin() {
    let app = TestApp::new();
    // In a browser: the password alone opens nothing but the PIN page.
    let res = sign_in(&app.anon(), TEST_PASSWORD).await;
    assert!(res.redirects_to("/signin/pin"), "{:?}", res.location());
    let c = with_cookie(&app.anon(), &res);
    assert!(c.get("/").await.redirects_to("/signin"));
    assert_eq!(
        c.api(axum::http::Method::GET, "/api/sets", None)
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(c.get("/signin/pin").await.status, StatusCode::OK);
    // The right PIN finishes it. No day without the PIN starts: there is no passkey.
    let res = c.post_form("/signin/pin", &[("pin", PIN)]).await;
    assert!(res.redirects_to("/"), "{:?}", res.location());
    assert!(res.header("set-cookie").is_none(), "no cia_pin grant");
    assert_eq!(c.get("/").await.status, StatusCode::OK);

    // The owner's phone today: the Android app, no passkey of its own yet. Password,
    // then PIN, and it lands on its setup in Settings.
    let phone = app.anon().in_app();
    let res = sign_in(&phone, TEST_PASSWORD).await;
    assert!(res.redirects_to("/signin/pin"), "{:?}", res.location());
    let phone = with_cookie(&phone, &res);
    let res = phone.post_form("/signin/pin", &[("pin", PIN)]).await;
    assert!(res.redirects_to("/settings#phone"), "{:?}", res.location());
    assert_eq!(phone.get("/settings").await.status, StatusCode::OK);

    // A wrong PIN after the password locks the PIN like any wrong PIN, and the
    // password does not get round that lock.
    let res = sign_in(&app.anon(), TEST_PASSWORD).await;
    let c = with_cookie(&app.anon(), &res);
    let res = c.post_form("/signin/pin", &[("pin", "0000")]).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(lock(&app, "pin").0, 1);
    let res = sign_in(&app.anon(), TEST_PASSWORD).await;
    assert!(res.redirects_to("/signin/pin"));
    let c = with_cookie(&app.anon(), &res);
    let res = c.post_form("/signin/pin", &[("pin", PIN)]).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(c.get("/").await.redirects_to("/signin"));
}

#[tokio::test]
async fn reset_code_is_the_way_back_in_without_the_pin() {
    let app = TestApp::new();
    let code = app.db().with(|c| reset_long_code(c)).unwrap().unwrap();
    // The recovery code owes no PIN: it goes straight to choosing a new password.
    let res = sign_in(&app.anon(), &code).await;
    assert!(res.redirects_to("/signin/finish"), "{:?}", res.location());
    let c = with_cookie(&app.anon(), &res);
    let res = c
        .post_form(
            "/signin/finish",
            &[
                ("password", "a new long password"),
                ("confirm", "a new long password"),
            ],
        )
        .await;
    assert!(res.redirects_to("/"), "{:?}", res.location());
    // Signed in, the forgotten PIN is replaced with the new password.
    let res = c
        .post_form(
            "/settings/pin",
            &[
                ("current", "a new long password"),
                ("pin", "9753"),
                ("confirm", "9753"),
            ],
        )
        .await;
    assert!(res.redirects_to("/settings#pin"), "{:?}", res.location());
}

#[tokio::test]
async fn a_password_chosen_when_eight_was_enough_still_signs_in() {
    let app = TestApp::new();
    app.set_password("old8char");
    let res = sign_in(&app.anon(), "old8char").await;
    assert!(res.redirects_to("/signin/pin"), "{:?}", res.location());
    // ...but it cannot be chosen again.
    let res = app
        .owner()
        .post_form(
            "/settings/password",
            &[
                ("current", "old8char"),
                ("password", "new8char"),
                ("confirm", "new8char"),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("at least 12"));
}

#[tokio::test]
async fn a_right_entry_is_hashed_again_at_todays_cost() {
    use comedy_is_art::features::auth::credentials::{MEM_KIB, PASSES};
    let app = TestApp::new();
    let cost = |kind: &str| -> (u32, u32, Vec<u8>) {
        app.db().with(|c| {
            c.query_row(
                "SELECT mem_kib, passes, hash FROM auth_secrets WHERE kind = ?1",
                [kind],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        })
    };
    let before = cost("password");
    assert_eq!((before.0, before.1), (16, 1), "the test owner's cheap hash");
    // A wrong one changes nothing.
    sign_in(&app.anon(), "not-the-password").await;
    assert_eq!(cost("password"), before);
    lock_runs_out(&app, "password");
    // The right one is stored again at the current cost, and still works.
    let res = sign_in(&app.anon(), TEST_PASSWORD).await;
    assert!(res.redirects_to("/signin/pin"));
    let after = cost("password");
    assert_eq!((after.0, after.1), (MEM_KIB, PASSES));
    assert_ne!(after.2, before.2);
    assert!(sign_in(&app.anon(), TEST_PASSWORD)
        .await
        .redirects_to("/signin/pin"));
    // The PIN likewise.
    let c = with_cookie(&app.anon(), &res);
    assert!(c
        .post_form("/signin/pin", &[("pin", PIN)])
        .await
        .redirects_to("/"));
    let pin = cost("pin");
    assert_eq!((pin.0, pin.1), (MEM_KIB, PASSES));
}

// ------------------------------------------------------------------ known devices

fn device_cookie(res: &TestResponse) -> Option<String> {
    res.headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|v| v.strip_prefix("cia_device="))
        .map(|v| v.to_string())
}

/// `c` plus a `cia_device` cookie (`Client` sends its cookie as `cia_session=<this>`).
fn on_device(c: &Client, device: &str) -> Client {
    let mut c = c.clone();
    c.cookie = Some(format!(
        "{}; cia_device={device}",
        c.cookie.as_deref().unwrap_or("none")
    ));
    c
}

#[tokio::test]
async fn a_strangers_wrong_passwords_do_not_lock_the_owners_own_devices() {
    let app = TestApp::new();
    // A device becomes known when the signed-in owner opens Home or Settings on it.
    let owner = app.owner();
    assert!(device_cookie(&owner.get("/settings/password").await).is_none());
    let res = owner.get("/").await;
    let set = device_cookie(&res).expect("Home sets cia_device");
    for attr in ["HttpOnly", "SameSite=Strict", "Path=/", "Max-Age=34560000"] {
        assert!(set.contains(attr), "{attr}: {set}");
    }
    let device = set.split(';').next().unwrap().to_string();
    // Kept only as a hash, and not set again once known.
    let stored: Vec<u8> = app.db().with(|c| {
        c.query_row("SELECT token_hash FROM auth_devices", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(stored, auth::hash_token(&device));
    assert!(device_cookie(&on_device(&owner, &device).get("/").await).is_none());
    // Nobody else gets one: not a visitor, not a session that still owes its PIN.
    assert!(device_cookie(&app.anon().get("/").await).is_none());
    assert!(device_cookie(&owes_pin(&app).get("/").await).is_none());

    // A stranger starts the shared lock...
    let res = sign_in(&app.anon(), "a-strangers-guess").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(lock(&app, "password").0, 1);
    assert_eq!(
        sign_in(&app.anon(), TEST_PASSWORD).await.status,
        StatusCode::TOO_MANY_REQUESTS,
        "anyone without a known device meets it, right password or not"
    );
    // ...and the owner's own device still signs in with the password (then the PIN).
    let mine = on_device(&app.anon(), &device);
    let res = sign_in(&mine, TEST_PASSWORD).await;
    assert!(res.redirects_to("/signin/pin"), "{}", res.status);
    assert_eq!(lock(&app, "password").0, 1, "the stranger's lock stands");
    // So does changing the password or the PIN in Settings from it.
    let res = on_device(&owner, &device)
        .post_form(
            "/settings/pin",
            &[
                ("current", TEST_PASSWORD),
                ("pin", "1379"),
                ("confirm", "1379"),
            ],
        )
        .await;
    assert!(res.redirects_to("/settings#pin"), "{}", res.status);

    // The device has its own lock, by the same rule: a wrong password from it locks
    // it for an hour, and only it.
    let res = sign_in(&mine, "fat-fingered-it").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.body.contains("locked for 1 hour"), "{}", res.body);
    assert_eq!(
        sign_in(&mine, TEST_PASSWORD).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(lock(&app, "password").0, 1, "the shared count did not move");

    // A made-up device cookie is nobody's: it meets the shared lock.
    let forged = on_device(&app.anon(), "bm90LWEtcmVhbC1kZXZpY2U");
    assert_eq!(
        sign_in(&forged, TEST_PASSWORD).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );

    // Signing out everywhere forgets every device.
    let res = on_device(&owner, &device)
        .post_form("/settings/sign-out-everywhere", &[])
        .await;
    assert!(res.redirects_to("/signin"));
    let n: i64 = app.db().with(|c| {
        c.query_row("SELECT count(*) FROM auth_devices", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(n, 0);
    assert_eq!(
        sign_in(&mine, TEST_PASSWORD).await.status,
        StatusCode::TOO_MANY_REQUESTS,
        "a forgotten device meets the shared lock again"
    );
}

#[tokio::test]
async fn a_pending_session_opens_only_the_pin_page_until_the_pin_is_in() {
    let app = TestApp::new();
    let c = owes_pin(&app);
    assert!(c.get("/").await.redirects_to("/signin"));
    assert!(c.get("/settings").await.redirects_to("/signin"));
    assert_eq!(
        c.api(
            axum::http::Method::PUT,
            "/api/scripts/1",
            Some(serde_json::json!({}))
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
    let page = c.get("/signin/pin").await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.header("cache-control"), Some("no-store"));
    assert!(page.body.contains("name=\"pin\""));
    assert!(page.body.contains("inputmode=\"numeric\""));

    let res = c.post_form("/signin/pin", &[("pin", PIN)]).await;
    assert!(res.redirects_to("/"), "{:?}", res.location());
    assert_eq!(c.get("/").await.status, StatusCode::OK);
    assert_eq!(c.get("/settings").await.status, StatusCode::OK);
    // Now a full 30-day session.
    let (pending, expires): (Option<String>, String) = app.db().with(|c| {
        c.query_row(
            "SELECT pending, expires_at FROM sessions ORDER BY created_at DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    });
    assert_eq!(pending, None);
    let days = (time::parse_utc(&expires).unwrap() - chrono::Utc::now()).num_days();
    assert!((29..=30).contains(&days), "{days}");
    // The step is done: its page has nothing more to offer.
    assert!(c.get("/signin/pin").await.redirects_to("/signin"));
}

#[tokio::test]
async fn a_wrong_pin_locks_for_an_hour_then_an_hour_more_each_time() {
    let app = TestApp::new();
    let phone = owes_pin(&app);

    let res = phone.post_form("/signin/pin", &[("pin", "0000")]).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.body.contains("locked for 1 hour"), "{}", res.body);
    let (failures, minutes) = lock(&app, "pin");
    assert_eq!(failures, 1);
    assert!((58..=60).contains(&minutes.unwrap()));
    assert!(phone.get("/").await.redirects_to("/signin"));

    // Locked: the right PIN is refused unchecked, and the page offers no field.
    let res = phone.post_form("/signin/pin", &[("pin", PIN)]).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(res.body.contains("The PIN is locked"));
    assert!(!res.body.contains("name=\"pin\""));
    assert_eq!(lock(&app, "pin").0, 1);
    assert!(phone.get("/").await.redirects_to("/signin"));
    let page = phone.get("/signin/pin").await;
    assert!(page.body.contains("The PIN is locked"));

    // A second wrong one, after the hour, locks for two.
    lock_runs_out(&app, "pin");
    let res = phone.post_form("/signin/pin", &[("pin", "1111")]).await;
    assert!(res.body.contains("locked for 2 hours"), "{}", res.body);
    let (failures, minutes) = lock(&app, "pin");
    assert_eq!(failures, 2);
    assert!((118..=120).contains(&minutes.unwrap()));

    // Then the right one gets in and clears the count.
    lock_runs_out(&app, "pin");
    let res = phone.post_form("/signin/pin", &[("pin", PIN)]).await;
    assert!(res.status.is_redirection(), "{}", res.status);
    assert_eq!(lock(&app, "pin"), (0, None));
    assert_eq!(phone.get("/").await.status, StatusCode::OK);
    // The password was never involved.
    assert_eq!(lock(&app, "password"), (0, None));
}

#[tokio::test]
async fn something_that_is_not_a_pin_costs_no_attempt() {
    let app = TestApp::new();
    let phone = owes_pin(&app);
    for not_a_pin in ["", "12", "abcd", "123456789", "12 34"] {
        let res = phone.post_form("/signin/pin", &[("pin", not_a_pin)]).await;
        assert_eq!(
            res.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{not_a_pin:?}"
        );
        assert!(res.body.contains("4 to 8 digits"));
    }
    assert_eq!(lock(&app, "pin"), (0, None));
    assert!(phone
        .post_form("/signin/pin", &[("pin", PIN)])
        .await
        .status
        .is_redirection());
}

#[tokio::test]
async fn the_pin_step_needs_its_own_unexpired_pending_session() {
    let app = TestApp::new();
    // Nobody, a signed-in owner and a guest have no PIN step.
    let guest = app.guest(GuestKind::Tech, None, &[]);
    for c in [app.anon(), app.owner(), guest] {
        assert!(c.get("/signin/pin").await.redirects_to("/signin"));
        assert!(c
            .post_form("/signin/pin", &[("pin", PIN)])
            .await
            .redirects_to("/signin"));
        assert!(c.get("/signin/finish").await.redirects_to("/signin"));
    }
    assert_eq!(lock(&app, "pin"), (0, None));

    // A pending session waits ten minutes, no longer.
    let phone = owes_pin(&app);
    let minutes: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT expires_at FROM sessions WHERE pending = 'pin'",
            [],
            |r| r.get::<_, String>(0),
        )
        .map(|e| (time::parse_utc(&e).unwrap() - chrono::Utc::now()).num_minutes())
        .unwrap()
    });
    assert!((PENDING_MINUTES - 1..=PENDING_MINUTES).contains(&minutes));
    app.db().with(|c| {
        c.execute(
            "UPDATE sessions SET expires_at = ?1 WHERE pending = 'pin'",
            [time::fmt_utc(
                chrono::Utc::now() - chrono::Duration::seconds(1),
            )],
        )
        .unwrap()
    });
    assert!(phone
        .post_form("/signin/pin", &[("pin", PIN)])
        .await
        .redirects_to("/signin"));
    assert!(phone.get("/").await.redirects_to("/signin"));

    // Cancel signs a pending session out.
    let phone = owes_pin(&app);
    assert!(phone
        .post_form("/signout", &[])
        .await
        .redirects_to("/signin"));
    assert!(phone.get("/signin/pin").await.redirects_to("/signin"));
}

// ------------------------------------------------------------------ finishing setup

#[tokio::test]
async fn an_owner_without_a_password_or_pin_must_choose_them() {
    // An install from before passwords: the long code still gets in, but only this far.
    let app = TestApp::legacy();
    let res = sign_in(&app.anon(), "cia_test").await;
    assert!(res.redirects_to("/signin/finish"));
    let c = with_cookie(&app.anon(), &res);
    assert!(c.get("/").await.redirects_to("/signin"));
    assert!(c.get("/signin/pin").await.redirects_to("/signin/finish"));
    let page = c.get("/signin/finish").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("name=\"password\""));
    assert!(page.body.contains("name=\"pin\""));

    let good = "my new password";
    for (password, confirm, pin, pin_confirm, why) in [
        ("short", "short", "2468", "2468", "at least 12"),
        (
            "aaaaaaaaaaaaaa",
            "aaaaaaaaaaaaaa",
            "2468",
            "2468",
            "harder to guess",
        ),
        (
            "long enough one",
            "a different one",
            "2468",
            "2468",
            "not the same",
        ),
        (
            "cg_looks-like-a-code",
            "cg_looks-like-a-code",
            "2468",
            "2468",
            "cannot start with",
        ),
        (good, good, "12", "12", "4 to 8 digits"),
        (good, good, "2468", "8642", "two PINs are not the same"),
    ] {
        let res = c
            .post_form(
                "/signin/finish",
                &[
                    ("password", password),
                    ("confirm", confirm),
                    ("pin", pin),
                    ("pin_confirm", pin_confirm),
                ],
            )
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{why}");
        assert!(res.body.contains(why), "{why}");
        assert!(c.get("/").await.redirects_to("/signin"));
    }

    let res = c
        .post_form(
            "/signin/finish",
            &[
                ("password", good),
                ("confirm", good),
                ("pin", "2468"),
                ("pin_confirm", "2468"),
            ],
        )
        .await;
    assert!(res.redirects_to("/"));
    assert_eq!(c.get("/").await.status, StatusCode::OK);

    // The long code is finished; the password is the backup, the PIN is set.
    assert_eq!(
        sign_in(&app.anon(), "cia_test").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert!(sign_in(&app.anon(), good).await.redirects_to("/signin/pin"));
    let pending = owes_pin(&app);
    assert!(pending
        .post_form("/signin/pin", &[("pin", "2468")])
        .await
        .redirects_to("/"));
}

#[tokio::test]
async fn finishing_setup_never_replaces_what_already_exists() {
    // A password but no PIN: only the PIN is asked for, and a password sent along
    // anyway is ignored.
    let app = TestApp::legacy();
    app.set_password(TEST_PASSWORD);
    let res = sign_in(&app.anon(), TEST_PASSWORD).await;
    assert!(res.redirects_to("/signin/finish"));
    let c = with_cookie(&app.anon(), &res);
    let page = c.get("/signin/finish").await;
    assert!(!page.body.contains("name=\"password\""));
    assert!(page.body.contains("name=\"pin\""));
    let res = c
        .post_form(
            "/signin/finish",
            &[
                ("password", "sneaked-in-password"),
                ("confirm", "sneaked-in-password"),
                ("pin", "1357"),
                ("pin_confirm", "1357"),
            ],
        )
        .await;
    assert!(res.redirects_to("/"));
    assert!(sign_in(&app.anon(), TEST_PASSWORD)
        .await
        .redirects_to("/signin/pin"));
}

// ------------------------------------------------------------------ settings

#[tokio::test]
async fn settings_changes_the_password_with_the_current_one() {
    let app = TestApp::new();
    let owner = app.owner();
    let elsewhere = app.owner();
    let page = owner.get("/settings/password").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("name=\"current\""));
    assert!(owner
        .get("/settings")
        .await
        .body
        .contains("Change the password"));

    let change = |current: &'static str, new: &'static str| {
        let owner = owner.clone();
        async move {
            owner
                .post_form(
                    "/settings/password",
                    &[("current", current), ("password", new), ("confirm", new)],
                )
                .await
        }
    };
    // A new password that will not do is refused before the current one is checked.
    let res = change("whatever", "short").await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(lock(&app, "password"), (0, None));

    // A wrong current password locks, like a wrong sign-in.
    let res = change("not-the-current-one", "the next password").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.body.contains("locked for 1 hour"), "{}", res.body);
    let res = change(TEST_PASSWORD, "the next password").await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(owner
        .get("/settings")
        .await
        .body
        .contains("Password sign-in is locked"));

    lock_runs_out(&app, "password");
    let res = change(TEST_PASSWORD, "the next password").await;
    assert!(res.redirects_to("/settings"), "{}", res.status);
    assert_eq!(lock(&app, "password"), (0, None));
    // This browser stays signed in; every other one is signed out.
    assert_eq!(owner.get("/").await.status, StatusCode::OK);
    assert!(elsewhere.get("/").await.redirects_to("/signin"));
    assert!(sign_in(&app.anon(), "the next password")
        .await
        .redirects_to("/signin/pin"));
    lock_runs_out(&app, "password");
    assert_eq!(
        sign_in(&app.anon(), TEST_PASSWORD).await.status,
        StatusCode::UNAUTHORIZED,
        "the old password is gone"
    );
}

#[tokio::test]
async fn settings_sets_the_pin_and_changing_it_needs_the_password() {
    // An owner signed in from before PINs: Settings says so and sets the first one
    // without asking for the password.
    let app = TestApp::legacy();
    app.set_password(TEST_PASSWORD);
    let owner = app.owner();
    let settings = owner.get("/settings").await;
    assert!(settings.body.contains("No PIN yet"));
    let page = owner.get("/settings/pin").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        !page.body.contains("name=\"current\""),
        "first PIN: no password"
    );

    for (pin, confirm, why) in [
        ("123", "123", "4 to 8 digits"),
        ("12345678901", "12345678901", "4 to 8 digits"),
        ("12ab", "12ab", "4 to 8 digits"),
        ("1234", "4321", "not the same"),
    ] {
        let res = owner
            .post_form("/settings/pin", &[("pin", pin), ("confirm", confirm)])
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{pin}");
        assert!(res.body.contains(why), "{pin}");
    }
    let res = owner
        .post_form("/settings/pin", &[("pin", PIN), ("confirm", PIN)])
        .await;
    assert!(res.redirects_to("/settings#pin"));
    assert!(owner.get("/settings").await.body.contains("Change the PIN"));
    assert!(owner
        .get("/settings/pin")
        .await
        .body
        .contains("name=\"current\""));

    // Lock the PIN with a wrong try, then replace it: that takes the password, and
    // it lifts the lock.
    let pending = owes_pin(&app);
    pending.post_form("/signin/pin", &[("pin", "0000")]).await;
    assert_eq!(lock(&app, "pin").0, 1);
    assert!(owner
        .get("/settings")
        .await
        .body
        .contains("The PIN is locked"));

    let res = owner
        .post_form("/settings/pin", &[("pin", "9753"), ("confirm", "9753")])
        .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "no password given"
    );
    let res = owner
        .post_form(
            "/settings/pin",
            &[
                ("current", TEST_PASSWORD),
                ("pin", "9753"),
                ("confirm", "9753"),
            ],
        )
        .await;
    assert!(res.redirects_to("/settings#pin"), "{}", res.status);
    assert_eq!(lock(&app, "pin"), (0, None));
    let res = pending.post_form("/signin/pin", &[("pin", "9753")]).await;
    assert!(res.redirects_to("/"), "the new PIN works at once");
    assert_eq!(pending.get("/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn settings_pages_are_owner_only() {
    let app = TestApp::new();
    let guest = app.guest(GuestKind::Cowriter, None, &[]);
    for path in ["/settings/password", "/settings/pin"] {
        assert!(app.anon().get(path).await.redirects_to("/signin"), "{path}");
        assert!(guest.get(path).await.redirects_to("/g"), "{path}");
        assert!(guest
            .post_form(path, &[("pin", "1111"), ("confirm", "1111")])
            .await
            .redirects_to("/g"));
    }
    assert_eq!(
        app.db()
            .with(
                |c| c.query_row("SELECT count(*) FROM auth_secrets", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        2,
        "the password and the PIN, untouched"
    );
}

// ------------------------------------------------------------------ pages in the app

#[tokio::test]
async fn the_app_sign_in_page_is_passkey_first_once_the_phone_is_set_up() {
    let app = TestApp::new();
    let phone = app.anon().in_app();
    // Not set up yet: the password is how the phone gets in the first time.
    let page = phone.get("/signin").await;
    assert!(page.body.contains("Sign in with a passkey"));
    assert!(page.body.contains("name=\"code\""));

    app.db().with(|c| {
        c.execute(
            "INSERT INTO passkeys (credential_id, public_key, label, created_at, phone)
             VALUES (x'01', x'02', 'Phone', ?1, 1)",
            [time::now_utc()],
        )
        .unwrap()
    });
    let page = phone.get("/signin").await;
    assert!(page.body.contains("Sign in with a passkey"));
    assert!(!page.body.contains("name=\"code\""), "passkey, then PIN");
    assert!(page.body.contains("Your passkey, then your PIN."));
    assert!(page.body.contains("/signin?password=1"));
    assert!(phone
        .get("/signin?password=1")
        .await
        .body
        .contains("name=\"code\""));
    // A browser always has the password field.
    assert!(app
        .anon()
        .get("/signin")
        .await
        .body
        .contains("name=\"code\""));
}

#[tokio::test]
async fn only_the_app_offers_to_create_the_phone_passkey() {
    let app = TestApp::new();
    let body = app.owner().get("/settings").await.body;
    assert!(body.contains("id=\"phone\""));
    assert!(body.contains("id=\"pin\""));
    assert!(!body.contains("data-phone"));
    assert!(body.contains("inside the app"));
    let body = app.owner().in_app().get("/settings").await.body;
    assert!(body.contains("data-passkey-register data-phone"));
    assert!(body.contains("Create this phone’s passkey"));

    // Without a PIN (an owner from before PINs), the PIN comes first.
    let old = TestApp::legacy();
    old.set_password(TEST_PASSWORD);
    let body = old.owner().in_app().get("/settings").await.body;
    assert!(!body.contains("data-phone"));
    assert!(body.contains("Set the PIN first"));
}

// ------------------------------------------------------------------ asset links

#[tokio::test]
async fn asset_links_are_served_only_with_a_certificate_configured() {
    let app = TestApp::new();
    let res = app.anon().get("/.well-known/assetlinks.json").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    let fingerprint = ["AB"; 32].join(":");
    let cfg = |certs: Vec<String>| Config {
        data_dir: std::env::temp_dir(),
        bind: "127.0.0.1:0".into(),
        public_url: "https://example.org".into(),
        android_certs: certs,
    };
    let good = cfg(vec![fingerprint.clone()]);
    assert!(good.validate().is_ok());
    let links = good.asset_links().unwrap();
    assert_eq!(links[0]["target"]["package_name"], ANDROID_PACKAGE);
    assert_eq!(
        links[0]["target"]["sha256_cert_fingerprints"][0],
        fingerprint
    );
    let relations = links[0]["relation"].as_array().unwrap();
    assert!(relations.contains(&"delegate_permission/common.get_login_creds".into()));
    assert!(relations.contains(&"delegate_permission/common.handle_all_urls".into()));

    // A passkey made through the app carries the app's certificate as its origin.
    let hash = "q6urq6urq6urq6urq6urq6urq6urq6urq6urq6urq6s";
    assert!(good.accepts_origin("https://example.org"));
    assert!(good.accepts_origin(&format!("android:apk-key-hash:{hash}")));
    assert!(good.accepts_origin(&format!("android:apk-key-hash:{hash}=")));
    assert!(!good.accepts_origin("android:apk-key-hash:"));
    assert!(!good.accepts_origin(&format!("android:apk-key-hash:{}", "A".repeat(43))));
    assert!(!good.accepts_origin("https://evil.example"));
    assert!(!cfg(vec![]).accepts_origin(&format!("android:apk-key-hash:{hash}")));
    assert!(!cfg(vec![]).accepts_origin("android:apk-key-hash:"));

    assert!(cfg(vec![]).asset_links().is_none());
    for bad in ["AB:CD", "not a fingerprint", &["ZZ"; 32].join(":")] {
        assert!(cfg(vec![bad.to_string()]).validate().is_err(), "{bad}");
    }
}
