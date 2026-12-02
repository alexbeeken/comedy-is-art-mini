//! Google Calendar push. Everything talks to a local fake of Google's OAuth and Calendar
//! endpoints; the real Google API is never called.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode};
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::TestApp;
use comedy_is_art::features::google::{client, secrets, sync};
use serde_json::{json, Value};

const SECRET: &str = "s3cret-client-value";
const REFRESH: &str = "rt-refresh-token-1";
const CAL: &str = "cal-1@group.calendar.google.com";

// ------------------------------------------------------------------ fake Google

#[derive(Clone, Debug)]
struct Req {
    method: String,
    path: String,
    body: String,
    auth: Option<String>,
}

#[derive(Default)]
struct Fake {
    reqs: Vec<Req>,
    events: HashMap<String, Value>,
    calendars: u32,
    /// Answer the next N event writes with a 500.
    fail_events: u32,
}

struct Server {
    base: String,
    fake: Arc<Mutex<Fake>>,
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let fake = Arc::new(Mutex::new(Fake::default()));
        let f = fake.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let f = f.clone();
                std::thread::spawn(move || handle(conn, f));
            }
        });
        Server { base, fake }
    }

    fn reqs(&self) -> Vec<Req> {
        self.fake.lock().unwrap().reqs.clone()
    }

    fn events(&self) -> HashMap<String, Value> {
        self.fake.lock().unwrap().events.clone()
    }

    /// Event writes so far (create, update, delete).
    fn writes(&self) -> usize {
        self.reqs()
            .iter()
            .filter(|r| r.path.contains("/events") && r.method != "GET")
            .count()
    }

    fn count(&self, method: &str, needle: &str) -> usize {
        self.reqs()
            .iter()
            .filter(|r| r.method == method && r.path.contains(needle))
            .count()
    }

    fn summaries(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .events()
            .values()
            .map(|e| e["summary"].as_str().unwrap_or("").to_string())
            .collect();
        v.sort();
        v
    }
}

fn handle(mut conn: std::net::TcpStream, fake: Arc<Mutex<Fake>>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let n = conn.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or("").split_whitespace();
    let method = first.next().unwrap_or("").to_string();
    let path = first.next().unwrap_or("").to_string();
    let mut len = 0usize;
    let mut auth = None;
    for l in lines {
        let l = l.to_ascii_lowercase();
        if let Some(v) = l.strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
        if let Some(v) = l.strip_prefix("authorization:") {
            auth = Some(v.trim().to_string());
        }
    }
    while buf.len() < head_end + len {
        let n = conn.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&buf[head_end..]).to_string();

    let (status, reply) = {
        let mut f = fake.lock().unwrap();
        f.reqs.push(Req {
            method: method.clone(),
            path: path.clone(),
            body: body.clone(),
            auth: auth.clone(),
        });
        route(&mut f, &method, &path, &body, auth.as_deref())
    };
    let text = match status {
        200 => "OK",
        204 => "No Content",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Error",
    };
    let payload = if status == 204 {
        String::new()
    } else {
        reply.to_string()
    };
    let _ = write!(
        conn,
        "HTTP/1.1 {status} {text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
}

fn route(f: &mut Fake, method: &str, path: &str, body: &str, auth: Option<&str>) -> (u16, Value) {
    let path = path.split('?').next().unwrap_or("");
    match (method, path) {
        ("POST", "/token") => {
            if body.contains("grant_type=authorization_code") {
                if body.contains("code=good-code") && body.contains("code_verifier=") {
                    return (
                        200,
                        json!({"access_token": "at-1", "refresh_token": REFRESH}),
                    );
                }
                return (400, json!({"error": "invalid_grant"}));
            }
            if body.contains(&format!("refresh_token={REFRESH}")) {
                return (200, json!({"access_token": "at-2"}));
            }
            return (400, json!({"error": "invalid_grant"}));
        }
        ("POST", "/revoke") => return (200, json!({})),
        _ => {}
    }
    let Some(rest) = path.strip_prefix("/calendar/v3/calendars") else {
        return (404, json!({}));
    };
    if auth.is_none_or(|a| a != "bearer at-2" && a != "bearer at-1") {
        return (401, json!({"error": {"message": "no token"}}));
    }
    let segs: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    match (method, segs.as_slice()) {
        ("POST", []) => {
            f.calendars += 1;
            (200, json!({"id": CAL}))
        }
        (m, [_cal, "events", tail @ ..]) => {
            if f.fail_events > 0 {
                f.fail_events -= 1;
                return (500, json!({"error": {"message": "backend error"}}));
            }
            let id = tail.first().map(|s| s.to_string());
            let b: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            match (m, id) {
                ("POST", None) => {
                    let id = b["id"].as_str().unwrap_or("").to_string();
                    if f.events.contains_key(&id) {
                        return (409, json!({"error": {"message": "exists"}}));
                    }
                    f.events.insert(id, b.clone());
                    (200, b)
                }
                ("PUT", Some(id)) => {
                    if !f.events.contains_key(&id) {
                        return (404, json!({"error": {"message": "missing"}}));
                    }
                    f.events.insert(id, b.clone());
                    (200, b)
                }
                ("DELETE", Some(id)) => match f.events.remove(&id) {
                    Some(_) => (204, json!({})),
                    None => (404, json!({})),
                },
                _ => (404, json!({})),
            }
        }
        _ => (404, json!({})),
    }
}

// ------------------------------------------------------------------ helpers

fn point_at(app: &TestApp, s: &Server) {
    app.db().with(|c| {
        for (k, v) in [
            ("google_auth_url", format!("{}/auth", s.base)),
            ("google_token_url", format!("{}/token", s.base)),
            ("google_revoke_url", format!("{}/revoke", s.base)),
            ("google_api_url", format!("{}/calendar/v3", s.base)),
        ] {
            sync::set_setting(c, k, &v).unwrap();
        }
    });
}

fn q(url: &str, key: &str) -> String {
    let query = url.split_once('?').map(|x| x.1).unwrap_or("");
    query
        .split('&')
        .find_map(|p| p.strip_prefix(&format!("{key}=")))
        .unwrap_or("")
        .to_string()
}

/// Saves credentials, starts the flow and plays Google's redirect back. Returns the
/// authorization URL the app sent the browser to.
async fn connect(app: &TestApp) -> String {
    let owner = app.owner();
    let res = owner
        .post_form(
            "/settings/google/credentials",
            &[("client_id", "my-client.apps"), ("client_secret", SECRET)],
        )
        .await;
    assert!(res.redirects_to("/settings/google"));
    let res = owner.get("/settings/google/connect").await;
    let url = res.location().expect("redirect to Google").to_string();
    let state = q(&url, "state");
    let res = owner
        .get(&format!(
            "/settings/google/callback?code=good-code&state={state}"
        ))
        .await;
    assert!(res.redirects_to("/settings/google"), "{}", res.status);
    url
}

fn cycle(app: &TestApp, force: bool) -> Result<(), String> {
    sync::run_cycle(&app.state.db, &app.state.config, force)
}

fn sql(app: &TestApp, q: &str) {
    app.db().with(|c| c.execute_batch(q)).unwrap();
}

fn count(app: &TestApp, q: &str) -> i64 {
    app.db().with(|c| c.query_row(q, [], |r| r.get(0))).unwrap()
}

fn db_text(app: &TestApp, q: &str) -> String {
    app.db()
        .with(|c| c.query_row(q, [], |r| r.get(0)))
        .unwrap_or_default()
}

// ------------------------------------------------------------------ secrets

#[test]
fn seal_and_open_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let key = secrets::load_key(&dir.path().join("secret.key")).unwrap();
    let (n1, c1) = secrets::seal(&key, "x", b"hello");
    let (n2, c2) = secrets::seal(&key, "x", b"hello");
    assert_ne!(n1, n2, "random nonce each time");
    assert_ne!(c1, c2);
    assert!(!c1.windows(5).any(|w| w == b"hello"));
    assert_eq!(secrets::open(&key, "x", &n1, &c1).unwrap(), b"hello");
}

#[test]
fn tampering_wrong_name_and_wrong_key_are_detected() {
    let dir = tempfile::tempdir().unwrap();
    let key = secrets::load_key(&dir.path().join("secret.key")).unwrap();
    let (n, c) = secrets::seal(&key, "a", b"value");
    let mut bad = c.clone();
    bad[0] ^= 1;
    assert!(secrets::open(&key, "a", &n, &bad).is_none(), "flipped bit");
    let mut bad_nonce = n.clone();
    bad_nonce[0] ^= 1;
    assert!(secrets::open(&key, "a", &bad_nonce, &c).is_none());
    assert!(
        secrets::open(&key, "b", &n, &c).is_none(),
        "name is bound in"
    );
    assert!(secrets::open(&key, "a", &n[..5], &c).is_none());
    let mut other = key;
    other[0] ^= 1;
    assert!(secrets::open(&other, "a", &n, &c).is_none());
    assert!(secrets::open(&key, "a", &n, &c[..c.len() - 1]).is_none());
}

#[test]
fn secret_key_file_is_32_bytes_mode_0600_and_stable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secret.key");
    let a = secrets::load_key(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap().len(), 32);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert_eq!(secrets::load_key(&path).unwrap(), a, "second use reads it");
}

#[test]
fn tampered_row_in_the_database_does_not_open() {
    let app = TestApp::new();
    let key = secrets::load_key(&app.state.config.secret_key_path()).unwrap();
    app.db().with(|c| {
        secrets::put(c, &key, "one", "alpha").unwrap();
        assert_eq!(secrets::get(c, &key, "one").as_deref(), Some("alpha"));
        c.execute(
            "UPDATE secrets SET ciphertext = X'00112233445566778899AABBCCDDEEFF00' WHERE name = 'one'",
            [],
        )
        .unwrap();
        assert_eq!(secrets::get(c, &key, "one"), None);
    });
}

// ------------------------------------------------------------------ routes and page

#[tokio::test]
async fn every_route_needs_the_owner() {
    let app = TestApp::new();
    let guest = app.guest(GuestKind::Tech, None, &[]);
    let routes = [
        (Method::GET, "/settings/google"),
        (Method::GET, "/settings/google/connect"),
        (Method::GET, "/settings/google/callback?code=x&state=y"),
        (Method::POST, "/settings/google/credentials"),
        (Method::POST, "/settings/google/sync"),
        (Method::POST, "/settings/google/disconnect"),
    ];
    for (m, path) in routes {
        for who in [app.anon(), guest.clone()] {
            let res = if m == Method::GET {
                who.get(path).await
            } else {
                who.post_form(path, &[("client_id", "x")]).await
            };
            assert!(res.is_denied(), "{m} {path}: {}", res.status);
        }
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM secrets"), 0);
}

#[tokio::test]
async fn page_has_instructions_and_no_secret() {
    let app = TestApp::new();
    let res = app.owner().get("/settings/google").await;
    assert_eq!(res.status, StatusCode::OK);
    for needle in [
        "Google Calendar API",
        "Web application",
        "In production",
        "http://localhost:8087/settings/google/callback",
        "name=\"client_id\"",
        "name=\"client_secret\"",
        "Not connected",
    ] {
        assert!(res.body.contains(needle), "missing {needle}");
    }
    assert!(!res.body.contains("style="), "no inline styles");
    assert!(!res.body.contains("<script>"), "no inline scripts");
    assert!(!res.body.contains("Sync now"), "not shown until connected");
}

#[tokio::test]
async fn credentials_are_validated() {
    let app = TestApp::new();
    let owner = app.owner();
    let r = owner
        .post_form("/settings/google/credentials", &[("client_id", "  ")])
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let long = "x".repeat(256);
    let r = owner
        .post_form("/settings/google/credentials", &[("client_id", &long)])
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = owner.get("/settings/google/connect").await;
    assert_eq!(r.status, StatusCode::CONFLICT, "connect needs saved creds");
    let r = owner.post_form("/settings/google/sync", &[]).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "sync needs a connection");
}

#[tokio::test]
async fn callback_rejects_bad_state_and_replay() {
    let app = TestApp::new();
    let s = Server::start();
    point_at(&app, &s);
    let owner = app.owner();
    owner
        .post_form(
            "/settings/google/credentials",
            &[("client_id", "c"), ("client_secret", SECRET)],
        )
        .await;
    let url = owner
        .get("/settings/google/connect")
        .await
        .location()
        .unwrap()
        .to_string();
    let r = owner
        .get("/settings/google/callback?code=good-code&state=wrong")
        .await;
    assert!(r.redirects_to("/settings/google"));
    assert_eq!(s.count("POST", "/token"), 0, "no exchange on a bad state");
    assert!(db_text(
        &app,
        "SELECT value FROM settings WHERE key='google_last_error'"
    )
    .contains("did not match"));
    // Unmatched callbacks, with or without `error`, leave the pending sign-in alone.
    for bad in [
        "/settings/google/callback?error=access_denied&state=wrong",
        "/settings/google/callback?error=access_denied",
        "/settings/google/callback?code=x",
    ] {
        owner.get(bad).await;
    }
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM secrets"),
        2,
        "client secret and the still-pending sign-in"
    );
    // So the right state still completes it.
    let state = q(&url, "state");
    owner
        .get(&format!(
            "/settings/google/callback?code=good-code&state={state}"
        ))
        .await;
    assert_eq!(s.count("POST", "/token"), 1);
    let page = owner.get("/settings/google").await;
    assert!(page.body.contains("Connected"), "{}", page.body);
    // The pending sign-in was single use: replaying the answer does nothing.
    owner
        .get(&format!(
            "/settings/google/callback?code=good-code&state={state}"
        ))
        .await;
    assert_eq!(s.count("POST", "/token"), 1);
    let page = owner.get("/settings/google").await;
    assert!(page.body.contains("did not match"));
}

#[tokio::test]
async fn google_error_text_is_never_shown() {
    let app = TestApp::new();
    let s = Server::start();
    point_at(&app, &s);
    let owner = app.owner();
    owner
        .post_form(
            "/settings/google/credentials",
            &[("client_id", "c"), ("client_secret", SECRET)],
        )
        .await;
    let url = owner
        .get("/settings/google/connect")
        .await
        .location()
        .unwrap()
        .to_string();
    let evil = "Your+account+is+locked.+Call+555-0100";
    // Not matching the pending sign-in: ignored, a fixed message, sign-in kept.
    let r = owner
        .get(&format!(
            "/settings/google/callback?error={evil}&state=forged"
        ))
        .await;
    assert!(r.redirects_to("/settings/google"));
    let page = owner.get("/settings/google").await;
    assert!(!page.body.contains("locked"), "{}", page.body);
    assert!(page.body.contains("did not match"));
    assert_eq!(count(&app, "SELECT COUNT(*) FROM secrets"), 2);
    // Matching: the sign-in ends with a fixed message, never Google's text.
    let state = q(&url, "state");
    owner
        .get(&format!(
            "/settings/google/callback?error={evil}&state={state}"
        ))
        .await;
    let page = owner.get("/settings/google").await;
    assert!(!page.body.contains("locked"));
    assert!(page.body.contains("Google did not grant access"));
    assert_eq!(count(&app, "SELECT COUNT(*) FROM secrets"), 1, "consumed");
    assert_eq!(s.count("POST", "/token"), 0);
}

// ------------------------------------------------------------------ the flow

#[tokio::test]
async fn connect_sends_pkce_and_creates_the_calendar() {
    let app = TestApp::new();
    let s = Server::start();
    point_at(&app, &s);
    let url = connect(&app).await;

    assert!(url.starts_with(&format!("{}/auth?", s.base)));
    assert_eq!(q(&url, "response_type"), "code");
    assert_eq!(q(&url, "access_type"), "offline");
    assert_eq!(q(&url, "prompt"), "consent");
    assert_eq!(q(&url, "code_challenge_method"), "S256");
    assert_eq!(
        q(&url, "scope"),
        "https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fcalendar.app.created"
    );
    assert_eq!(
        q(&url, "redirect_uri"),
        "http%3A%2F%2Flocalhost%3A8087%2Fsettings%2Fgoogle%2Fcallback"
    );
    assert_eq!(q(&url, "client_id"), "my-client.apps");

    let token_req = s
        .reqs()
        .into_iter()
        .find(|r| r.path == "/token")
        .expect("token exchange");
    assert!(token_req.body.contains("grant_type=authorization_code"));
    assert!(token_req.body.contains("code=good-code"));
    assert!(token_req.body.contains(&format!("client_secret={SECRET}")));
    let verifier = q(&format!("?{}", token_req.body), "code_verifier");
    assert_eq!(client::pkce_challenge(&verifier), q(&url, "code_challenge"));

    assert_eq!(s.fake.lock().unwrap().calendars, 1);
    assert_eq!(
        db_text(
            &app,
            "SELECT value FROM settings WHERE key='google_calendar_id'"
        ),
        CAL
    );
    let create = s
        .reqs()
        .into_iter()
        .find(|r| r.path == "/calendar/v3/calendars")
        .unwrap();
    assert!(create.body.contains("Comedy is Art"));

    let page = app.owner().get("/settings/google").await;
    assert!(page
        .body
        .contains("<strong data-ui=\"strong\" data-ui-kind=\"shared\">Connected</strong>"));
    assert!(page.body.contains("Sync now"));
    assert!(page.body.contains("Disconnect"));
    assert!(page.body.contains("my-client.apps"));
    assert!(!page.body.contains(SECRET));
    assert!(!page.body.contains(REFRESH));
}

#[tokio::test]
async fn database_holds_no_plaintext_secret() {
    let app = TestApp::new();
    let s = Server::start();
    point_at(&app, &s);
    connect(&app).await;
    assert_eq!(count(&app, "SELECT COUNT(*) FROM secrets"), 2);
    let tables: Vec<String> = app.db().with(|c| {
        let mut st = c
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE '%fts%'")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    });
    for t in tables {
        let dump: String = app.db().with(|c| {
            let mut st = c.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
            let n = st.column_count();
            let mut out = String::new();
            let mut rows = st.query([]).unwrap();
            while let Some(r) = rows.next().unwrap() {
                for i in 0..n {
                    match r.get_ref(i).unwrap() {
                        rusqlite::types::ValueRef::Text(b) | rusqlite::types::ValueRef::Blob(b) => {
                            out.push_str(&String::from_utf8_lossy(b))
                        }
                        _ => {}
                    }
                }
            }
            out
        });
        assert!(!dump.contains(SECRET), "client secret in {t}");
        assert!(!dump.contains(REFRESH), "refresh token in {t}");
    }
    // The raw ciphertext bytes do not contain them either.
    let blobs: Vec<Vec<u8>> = app.db().with(|c| {
        let mut st = c.prepare("SELECT ciphertext FROM secrets").unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    });
    for b in blobs {
        assert!(!b
            .windows(REFRESH.len())
            .any(|w| w == REFRESH.as_bytes() || w == SECRET.as_bytes()));
    }
}

#[tokio::test]
async fn pushes_every_kind_and_resync_is_idempotent() {
    let app = TestApp::new();
    let s = Server::start();
    point_at(&app, &s);
    sql(
        &app,
        "INSERT INTO events (day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
           VALUES ('2031-05-04', 'practice', 'Tight five', 45, 'standup', 'bring notebook', 1, '19:00', '2030-01-01T00:00:00Z', '2030-01-01T00:00:00Z');
         INSERT INTO events (day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
           VALUES ('2030-02-03', 'performance', 'Open mic', NULL, 'standup', '', 0, NULL, '2030-01-01T00:00:00Z', '2030-01-01T00:00:00Z');
         INSERT INTO events (day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
           VALUES ('2030-02-03', 'practice', 'Not pushed', 10, 'none', '', 0, NULL, '2030-01-01T00:00:00Z', '2030-01-01T00:00:00Z');
         INSERT INTO routine (weekday, start_time, title, minutes, focus, created_at)
           VALUES (2, '09:00', 'Morning pages', 30, 'sketch', '2030-01-01T10:00:00Z');
         INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds) VALUES
           ('2020-01-02', '2020-01-02T10:00:00Z', '2020-01-02T10:22:00Z', '2020-01-02T10:22:00Z', 'standup', 1320),
           ('2020-01-02', '2020-01-02T11:00:00Z', '2020-01-02T11:20:00Z', '2020-01-02T11:20:00Z', 'sketch', 1200),
           ('2020-01-03', '2020-01-03T11:00:00Z', NULL, '2020-01-03T11:20:00Z', 'sketch', NULL);",
    );
    connect(&app).await;
    cycle(&app, false).unwrap();

    assert_eq!(
        s.summaries(),
        vec![
            "Morning pages",
            "Performance: Open mic",
            "Tight five",
            "Wrote 42 min: 22 stand-up, 20 sketch",
        ]
    );
    let events = s.events();
    let by = |name: &str| {
        events
            .values()
            .find(|e| e["summary"] == name)
            .unwrap_or_else(|| panic!("no {name}"))
            .clone()
    };
    let timed = by("Tight five");
    assert_eq!(timed["start"]["dateTime"], "2031-05-04T19:00:00");
    assert_eq!(timed["end"]["dateTime"], "2031-05-04T19:45:00");
    assert!(timed["start"]["timeZone"].is_string());
    assert!(timed["description"]
        .as_str()
        .unwrap()
        .contains("bring notebook"));
    let perf = by("Performance: Open mic");
    assert_eq!(perf["start"]["date"], "2030-02-03");
    assert_eq!(perf["end"]["date"], "2030-02-04");
    let routine = by("Morning pages");
    assert_eq!(routine["recurrence"][0], "RRULE:FREQ=WEEKLY;BYDAY=TU");
    assert_eq!(
        routine["start"]["dateTime"], "2030-01-01T09:00:00",
        "a Tuesday"
    );
    let day = by("Wrote 42 min: 22 stand-up, 20 sketch");
    assert_eq!(day["start"]["date"], "2020-01-02");
    assert_eq!(day["transparency"], "transparent");

    assert!(s
        .reqs()
        .iter()
        .any(|r| r.path == "/token" && r.body.contains("grant_type=refresh_token")));
    assert!(s
        .reqs()
        .iter()
        .filter(|r| r.path.contains("/events"))
        .all(|r| r.auth.as_deref() == Some("bearer at-2")));
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM google_sync WHERE state='synced'"
        ),
        4
    );
    assert!(!db_text(
        &app,
        "SELECT value FROM settings WHERE key='google_last_sync'"
    )
    .is_empty());

    // Same data again: nothing is sent.
    let writes = s.writes();
    cycle(&app, false).unwrap();
    cycle(&app, true).unwrap();
    assert_eq!(s.writes(), writes, "idempotent");
    assert_eq!(s.events().len(), 4);
}

#[tokio::test]
async fn changes_and_deletions_are_pushed() {
    let app = TestApp::new();
    let s = Server::start();
    point_at(&app, &s);
    sql(
        &app,
        "INSERT INTO events (id, day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
           VALUES (7, '2031-05-04', 'practice', 'Tight five', 45, 'standup', '', 1, '19:00', '2030-01-01T00:00:00Z', '2030-01-01T00:00:00Z');
         INSERT INTO routine (id, weekday, start_time, title, minutes, focus, created_at)
           VALUES (3, 5, NULL, 'Friday write', 30, 'sketch', '2030-01-01T10:00:00Z');
         INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds) VALUES
           ('2020-01-02', '2020-01-02T10:00:00Z', '2020-01-02T10:22:00Z', '2020-01-02T10:22:00Z', 'standup', 1320);",
    );
    connect(&app).await;
    cycle(&app, false).unwrap();
    assert_eq!(s.events().len(), 3);
    let routine = s
        .events()
        .values()
        .find(|e| e["summary"] == "Friday write")
        .unwrap()
        .clone();
    assert_eq!(routine["start"]["date"], "2030-01-04", "a Friday, all-day");
    assert_eq!(routine["recurrence"][0], "RRULE:FREQ=WEEKLY;BYDAY=FR");

    // Edit an item and add timer minutes to the same past day.
    sql(
        &app,
        "UPDATE events SET title = 'Tighter five', start_time = '20:30' WHERE id = 7;
         INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds) VALUES
           ('2020-01-02', '2020-01-02T12:00:00Z', '2020-01-02T12:10:00Z', '2020-01-02T12:10:00Z', 'improv', 600);",
    );
    let writes = s.writes();
    cycle(&app, false).unwrap();
    assert_eq!(s.writes(), writes + 2);
    assert_eq!(s.count("PUT", "/events/"), 2, "updates, not new events");
    assert_eq!(s.events().len(), 3, "no duplicates");
    assert_eq!(
        s.summaries(),
        vec![
            "Friday write",
            "Tighter five",
            "Wrote 32 min: 22 stand-up, 10 improv"
        ]
    );
    let moved = s
        .events()
        .values()
        .find(|e| e["summary"] == "Tighter five")
        .unwrap()
        .clone();
    assert_eq!(moved["start"]["dateTime"], "2031-05-04T20:30:00");

    // Deleted rows delete their Google event; the day summary goes if its minutes go.
    sql(
        &app,
        "DELETE FROM events WHERE id = 7; DELETE FROM routine WHERE id = 3;
         DELETE FROM timer_sessions;",
    );
    cycle(&app, false).unwrap();
    assert_eq!(s.count("DELETE", "/events/"), 3);
    assert!(s.events().is_empty());
    assert_eq!(count(&app, "SELECT COUNT(*) FROM google_sync"), 0);

    // An unplanned practice and a planned item turned into a logged practice drop out.
    sql(
        &app,
        "INSERT INTO events (id, day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
           VALUES (9, '2031-05-04', 'practice', 'Planned', 20, 'none', '', 1, NULL, '2030-01-01T00:00:00Z', '2030-01-01T00:00:00Z')",
    );
    cycle(&app, false).unwrap();
    assert_eq!(s.events().len(), 1);
    sql(&app, "UPDATE events SET planned = 0 WHERE id = 9");
    cycle(&app, false).unwrap();
    assert!(s.events().is_empty(), "no longer planned, no longer pushed");
}

#[tokio::test]
async fn retries_after_a_500_without_duplicating() {
    let app = TestApp::new();
    let s = Server::start();
    point_at(&app, &s);
    connect(&app).await;
    sql(
        &app,
        "INSERT INTO events (id, day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
           VALUES (1, '2031-05-04', 'practice', 'Flaky', 20, 'none', '', 1, NULL, '2030-01-01T00:00:00Z', '2030-01-01T00:00:00Z')",
    );
    s.fake.lock().unwrap().fail_events = 1;
    let err = cycle(&app, false).unwrap_err();
    assert!(err.contains("500"), "{err}");
    assert!(s.events().is_empty());
    assert_eq!(count(&app, "SELECT attempts FROM google_sync"), 1);
    assert_eq!(count(&app, "SELECT remote FROM google_sync"), 0);
    let page = app.owner().get("/settings/google").await;
    assert!(page.body.contains("Last error"), "error is visible");
    assert!(page.body.contains("Waiting to send: 1"));

    // Backed off: an ordinary pass does not retry yet.
    let writes = s.writes();
    cycle(&app, false).unwrap();
    assert_eq!(s.writes(), writes);

    // Once the backoff has passed (here: force), it goes through, exactly once.
    cycle(&app, true).unwrap();
    assert_eq!(s.writes(), writes + 1);
    assert_eq!(s.events().len(), 1);
    assert_eq!(count(&app, "SELECT attempts FROM google_sync"), 0);
    assert_eq!(db_text(&app, "SELECT state FROM google_sync"), "synced");
    assert_eq!(
        db_text(
            &app,
            "SELECT value FROM settings WHERE key='google_last_error'"
        ),
        ""
    );

    // Backoff grows with each failure.
    sql(&app, "UPDATE events SET title = 'Flaky 2' WHERE id = 1");
    s.fake.lock().unwrap().fail_events = 2;
    cycle(&app, false).unwrap_err();
    let first = db_text(&app, "SELECT next_attempt_at FROM google_sync");
    sql(
        &app,
        "UPDATE google_sync SET next_attempt_at = '2000-01-01T00:00:00Z'",
    );
    cycle(&app, false).unwrap_err();
    let second = db_text(&app, "SELECT next_attempt_at FROM google_sync");
    assert_eq!(count(&app, "SELECT attempts FROM google_sync"), 2);
    assert!(second > first, "{second} should be later than {first}");
}

#[tokio::test]
async fn a_lost_save_after_create_updates_instead_of_duplicating() {
    let app = TestApp::new();
    let s = Server::start();
    point_at(&app, &s);
    connect(&app).await;
    sql(
        &app,
        "INSERT INTO events (id, day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
           VALUES (1, '2031-05-04', 'practice', 'Once', 20, 'none', '', 1, NULL, '2030-01-01T00:00:00Z', '2030-01-01T00:00:00Z')",
    );
    cycle(&app, false).unwrap();
    // Pretend the process died after Google accepted the create but before we noted it.
    sql(
        &app,
        "UPDATE google_sync SET remote = 0, state = 'pending', attempts = 1",
    );
    cycle(&app, true).unwrap();
    assert_eq!(s.events().len(), 1);
    assert_eq!(db_text(&app, "SELECT state FROM google_sync"), "synced");

    // An event someone deleted inside Google is created again.
    s.fake.lock().unwrap().events.clear();
    sql(&app, "UPDATE events SET title = 'Twice' WHERE id = 1");
    cycle(&app, false).unwrap();
    assert_eq!(s.summaries(), vec!["Twice"]);
}

#[tokio::test]
async fn sync_now_clears_backoff_and_disconnect_removes_everything() {
    let app = TestApp::new();
    let s = Server::start();
    point_at(&app, &s);
    connect(&app).await;
    let owner = app.owner();
    let r = owner.post_form("/settings/google/sync", &[]).await;
    assert!(r.redirects_to("/settings/google"));

    sql(
        &app,
        "INSERT INTO events (id, day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
           VALUES (1, '2031-05-04', 'practice', 'Keep', 20, 'none', '', 1, NULL, '2030-01-01T00:00:00Z', '2030-01-01T00:00:00Z')",
    );
    cycle(&app, false).unwrap();
    assert_eq!(s.events().len(), 1);

    let r = owner.post_form("/settings/google/disconnect", &[]).await;
    assert!(r.redirects_to("/settings/google"));
    let revoke = s.reqs().into_iter().find(|r| r.path == "/revoke").unwrap();
    assert_eq!(revoke.body, format!("token={REFRESH}"));
    assert_eq!(count(&app, "SELECT COUNT(*) FROM secrets"), 0);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM google_sync"), 0);
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM settings WHERE key IN ('google_calendar_id','google_last_sync','google_last_error')"
        ),
        0
    );
    let page = owner.get("/settings/google").await;
    assert!(page.body.contains("Not connected"));
    assert!(!page.body.contains("Sync now"));

    // Nothing runs once disconnected.
    let before = s.reqs().len();
    sql(&app, "UPDATE events SET title = 'Changed' WHERE id = 1");
    cycle(&app, true).unwrap();
    assert_eq!(s.reqs().len(), before);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM google_sync"), 0);
}

#[tokio::test]
async fn failed_token_exchange_is_reported_not_stored() {
    let app = TestApp::new();
    let s = Server::start();
    point_at(&app, &s);
    let owner = app.owner();
    owner
        .post_form(
            "/settings/google/credentials",
            &[("client_id", "c"), ("client_secret", SECRET)],
        )
        .await;
    let url = owner
        .get("/settings/google/connect")
        .await
        .location()
        .unwrap()
        .to_string();
    let state = q(&url, "state");
    owner
        .get(&format!("/settings/google/callback?code=bad&state={state}"))
        .await;
    let page = owner.get("/settings/google").await;
    assert!(page.body.contains("invalid_grant"));
    assert!(page.body.contains("Not connected"));
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM secrets"),
        1,
        "only the client secret"
    );
    assert_eq!(s.fake.lock().unwrap().calendars, 0);

    let r = owner
        .get("/settings/google/callback?error=access_denied&state=x")
        .await;
    assert!(r.redirects_to("/settings/google"));
    let page = owner.get("/settings/google").await;
    assert!(
        !page.body.contains("access_denied"),
        "Google's text is not shown"
    );
}
