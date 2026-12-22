//! Scaffold tests: migrations, auth gates, CSRF, headers, guest access rules.

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use comedy_is_art::core::auth::{access, GuestCtx, GuestKind, Viewer};
use comedy_is_art::core::db::{is_comment_only, migrate, Db};
use comedy_is_art::core::page::all_nav_routes;
use comedy_is_art::core::testing::{Client, TestApp, TestResponse, TEST_ORIGIN};
use comedy_is_art::core::{activity, time};

fn count(db: &Db, sql: &str) -> i64 {
    db.with(|c| c.query_row(sql, [], |r| r.get(0)).unwrap())
}

#[test]
fn migrations_apply_and_are_idempotent() {
    let db = Db::open_in_memory().unwrap();
    let applied = count(&db, "SELECT count(*) FROM schema_migrations");
    assert!(
        applied >= 1,
        "001_core applies; comment-only reserved files are skipped"
    );
    db.with(migrate).unwrap();
    db.with(migrate).unwrap();
    assert_eq!(
        count(&db, "SELECT count(*) FROM schema_migrations"),
        applied
    );
    for t in [
        "settings",
        "sessions",
        "guest_codes",
        "stickies",
        "scripts",
        "tape_notes",
        "activity",
    ] {
        let n = count(
            &db,
            &format!("SELECT count(*) FROM sqlite_master WHERE name = '{t}'"),
        );
        assert_eq!(n, 1, "missing table {t}");
    }
    assert_eq!(count(&db, "PRAGMA foreign_keys"), 1);
}

#[test]
fn file_db_is_private_and_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("comedy.db");
    let first = count(
        &Db::open(&path).unwrap(),
        "SELECT count(*) FROM schema_migrations",
    );
    let db = Db::open(&path).unwrap();
    assert_eq!(count(&db, "SELECT count(*) FROM schema_migrations"), first);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn a_database_from_a_newer_build_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("comedy.db");
    drop(Db::open(&path).unwrap());
    // A newer build applied a migration this one has never heard of.
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO schema_migrations (name, applied_at) VALUES ('999_from_the_future.sql', 'x')",
        [],
    )
    .unwrap();
    drop(conn);
    let err = Db::open(&path)
        .err()
        .expect("must refuse to start")
        .to_string();
    assert!(err.contains("newer build"), "{err}");
    assert!(err.contains("999_from_the_future.sql"), "{err}");
    // Nothing was changed by the refusal, and without that row it opens again.
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute("DELETE FROM schema_migrations WHERE name LIKE '999%'", [])
        .unwrap();
    drop(conn);
    assert!(Db::open(&path).is_ok());
}

#[test]
fn comment_only_detection() {
    assert!(is_comment_only("-- reserved\n\n  -- more\n"));
    assert!(!is_comment_only("-- x\nCREATE TABLE t (a INTEGER) STRICT;"));
}

#[test]
fn schema_enforces_limits() {
    let db = Db::open_in_memory().unwrap();
    db.with(|c| {
        let now = time::now_utc();
        let long = "x".repeat(256);
        let err = c.execute(
            "INSERT INTO pitches (text, col, day, created_at, updated_at) VALUES (?1, 'ideas', '2026-12-01', ?2, ?2)",
            (&long, &now),
        );
        assert!(err.is_err(), "pitch over 255 must fail");
    });
}

const NOTES_OBJECTS: [&str; 5] = ["notes", "notes_fts", "note_tags", "tags", "folders"];

#[test]
fn fresh_db_has_no_notes_tables() {
    let db = Db::open_in_memory().unwrap();
    for t in NOTES_OBJECTS {
        let n = count(
            &db,
            &format!(
                "SELECT count(*) FROM sqlite_master WHERE name = '{t}' OR name LIKE '{t}_fts_%'"
            ),
        );
        assert_eq!(n, 0, "{t} should not exist");
    }
}

#[test]
fn old_database_loses_notes_tables_on_next_start() {
    let db = Db::open_in_memory().unwrap();
    db.with(|c| {
        // Recreate what a database made before the Notes page was removed looked like.
        c.execute_batch(
            "DELETE FROM schema_migrations WHERE name = '120_notes.sql';
             DROP TABLE activity;
             CREATE TABLE activity (id INTEGER PRIMARY KEY, day TEXT NOT NULL, at TEXT NOT NULL,
               kind TEXT NOT NULL, ref_id INTEGER);
             INSERT INTO activity (day, at, kind, ref_id) VALUES ('2026-10-14', 'x', 'note_added', 1);
             INSERT INTO activity (day, at, kind, ref_id) VALUES ('2026-10-14', 'x', 'memorized', 1);
             CREATE TABLE folders (id INTEGER PRIMARY KEY, name TEXT NOT NULL,
               parent_id INTEGER REFERENCES folders(id) ON DELETE CASCADE) STRICT;
             CREATE INDEX folders_parent ON folders(parent_id);
             CREATE TABLE notes (id INTEGER PRIMARY KEY, day TEXT NOT NULL, title TEXT,
               body TEXT NOT NULL, folder_id INTEGER REFERENCES folders(id) ON DELETE SET NULL,
               created_at TEXT NOT NULL, updated_at TEXT NOT NULL) STRICT;
             CREATE INDEX notes_day ON notes(day);
             CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE) STRICT;
             CREATE TABLE note_tags (note_id INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
               tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
               PRIMARY KEY (note_id, tag_id)) STRICT;
             CREATE VIRTUAL TABLE notes_fts USING fts5(title, body, content = 'notes', content_rowid = 'id');
             CREATE TRIGGER notes_fts_insert AFTER INSERT ON notes BEGIN
               INSERT INTO notes_fts(rowid, title, body) VALUES (new.id, new.title, new.body);
             END;
             CREATE TRIGGER notes_fts_delete AFTER DELETE ON notes BEGIN
               INSERT INTO notes_fts(notes_fts, rowid, title, body) VALUES ('delete', old.id, old.title, old.body);
             END;
             CREATE TRIGGER notes_fts_update AFTER UPDATE ON notes BEGIN
               INSERT INTO notes_fts(notes_fts, rowid, title, body) VALUES ('delete', old.id, old.title, old.body);
               INSERT INTO notes_fts(rowid, title, body) VALUES (new.id, new.title, new.body);
             END;
             INSERT INTO notes (day, body, created_at, updated_at) VALUES ('2026-10-14', 'hi', 'x', 'x');",
        )
        .unwrap();
    });
    assert_eq!(count(&db, "SELECT count(*) FROM notes"), 1);
    db.with(migrate).unwrap();
    for t in NOTES_OBJECTS {
        let n = count(
            &db,
            &format!("SELECT count(*) FROM sqlite_master WHERE name = '{t}'"),
        );
        assert_eq!(n, 0, "{t} should be dropped");
    }
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM sqlite_master WHERE name LIKE 'notes%'"
        ),
        0
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM activity WHERE kind = 'note_added'"
        ),
        0
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM activity WHERE kind = 'memorized'"
        ),
        1
    );
}

#[test]
fn activity_log_is_idempotent() {
    let db = Db::open_in_memory().unwrap();
    db.with(|c| {
        activity::log(c, activity::Kind::Memorized, Some(1)).unwrap();
        activity::log(c, activity::Kind::Memorized, Some(1)).unwrap();
        activity::log(c, activity::Kind::Memorized, None).unwrap();
        activity::log(c, activity::Kind::Memorized, None).unwrap();
    });
    assert_eq!(count(&db, "SELECT count(*) FROM activity"), 2);
}

#[tokio::test]
async fn no_owner_redirects_everything_to_setup() {
    let app = TestApp::empty();
    let anon = app.anon();
    for path in ["/", "/signin", "/api/timer"] {
        assert!(anon.get(path).await.redirects_to("/setup"), "{path}");
    }
    assert_eq!(anon.get("/setup").await.status, StatusCode::OK);
    assert_eq!(anon.get("/healthz").await.status, StatusCode::OK);
    assert_eq!(
        anon.get("/static/css/base.css").await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn anonymous_is_sent_to_signin() {
    let app = TestApp::new();
    let anon = app.anon();
    for path in all_nav_routes() {
        let res = anon.get(path).await;
        assert!(res.redirects_to("/signin"), "{path}: {:?}", res.status);
    }
    for path in ["/api/shows/1/versions"] {
        let res = anon.get(path).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{path}");
        assert!(res.json()["error"].is_string());
    }
    let res = anon
        .api(Method::PUT, "/api/scripts/1", Some(serde_json::json!({})))
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anon.get("/signin").await.status, StatusCode::OK);
    assert!(anon.get("/g").await.redirects_to("/signin"));
}

#[tokio::test]
async fn owner_gets_every_nav_route() {
    let app = TestApp::new();
    let owner = app.owner();
    for path in all_nav_routes() {
        let mut res = owner.get(path).await;
        if path == "/inspiration" {
            // The nav entry redirects to the last-used mode.
            assert!(res.status.is_redirection(), "{path}");
            let to = res.location().unwrap().to_string();
            res = owner.get(&to).await;
        }
        assert_eq!(res.status, StatusCode::OK, "{path}");
        assert!(res.body.contains("id=\"nav-list\""), "{path} lacks the nav");
        assert!(
            res.body.contains(&format!("href=\"{path}\" class=\"on\"")) || path == "/settings",
            "{path} not active"
        );
    }
    let id = app.add_script("Modal", "first", "");
    let res = owner.get(&format!("/sketch/scripts/{id}/modal")).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(!res.body.contains("<html"));
}

#[tokio::test]
async fn guests_never_get_owner_routes() {
    let app = TestApp::new();
    let s = app.add_script("Waving back", "final", "");
    let show = app.add_show("Winter showcase", &[s]);
    let tech = app.guest(GuestKind::Tech, Some(show), &[]);
    for path in all_nav_routes() {
        assert!(tech.get(path).await.redirects_to("/g"), "{path}");
    }
    assert_eq!(
        tech.api(Method::PUT, "/api/scripts/1", Some(serde_json::json!({})))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(tech.get("/g").await.status, StatusCode::OK);
}

/// GET `path` as the owner with extra cookies (`name=value; ...`).
async fn get_with_cookies(owner: &Client, path: &str, cookies: &str) -> TestResponse {
    let req = Request::builder()
        .uri(path)
        .header(header::COOKIE, cookies)
        .body(Body::empty())
        .unwrap();
    owner.request(req).await
}

/// The `<details ...>` opening tag of a nav folder.
fn folder_tag<'a>(body: &'a str, mode: &str) -> &'a str {
    let start = body
        .find(&format!("<details class=\"folder\" data-folder=\"{mode}\""))
        .unwrap_or_else(|| panic!("no {mode} folder"));
    let end = start + body[start..].find('>').unwrap();
    &body[start..end]
}

fn timer_mode(body: &str) -> &str {
    let at = body.find("class=\"app\" data-mode=\"").unwrap() + 23;
    &body[at..at + body[at..].find('"').unwrap()]
}

#[tokio::test]
async fn nav_is_one_list_with_three_folders_and_no_mode_switch() {
    let app = TestApp::new();
    let body = app.owner().get("/calendar").await.body;
    assert!(!body.contains("mode-picker") && !body.contains("href=\"/mode/"));
    assert!(!body.contains("Every mode"));
    // Order: Home, Ideas, Inspiration, Calendar, Tape, rule, Stand-up, Sketch, Improv, Settings.
    let order = [
        "href=\"/\"",
        "href=\"/ideas\"",
        "href=\"/inspiration\"",
        "href=\"/calendar\"",
        "href=\"/tape\"",
        "data-ui=\"nav-rule\"",
        "data-folder=\"standup\"",
        "href=\"/standup/board\"",
        "data-folder=\"sketch\"",
        "href=\"/sketch/guests\"",
        "data-folder=\"improv\"",
        "href=\"/improv/suggestions\"",
        "href=\"/settings\"",
    ];
    let at: Vec<usize> = order
        .iter()
        .map(|s| body.find(s).unwrap_or_else(|| panic!("missing {s}")))
        .collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "nav order: {at:?}");
    assert!(body
        .contains("href=\"/\" data-ui=\"nav-link\" data-ui-kind=\"region\" data-variant=\"home\""));
    assert!(body.contains("href=\"/calendar\" class=\"on\" aria-current=\"page\""));
    // Folders are real disclosure controls; no folder is "current" on a shared page.
    assert_eq!(
        body.matches("<summary data-ui=\"nav-folder-toggle\"")
            .count(),
        3
    );
    assert!(!body.contains("data-ui=\"nav-here\""));
    // Phone: Menu works without JS through #nav-list.
    assert!(body.contains("href=\"#nav-list\" class=\"navmenu\""));
    assert!(body.contains("id=\"nav-list\""));
    assert!(body.contains("/static/js/nav.js"));
}

#[tokio::test]
async fn current_folder_is_open_and_marked() {
    let app = TestApp::new();
    let owner = app.owner();
    // Even when this browser closed every folder, the one holding the page is open.
    let body = get_with_cookies(&owner, "/sketch/shows", "cia_nav=none")
        .await
        .body;
    let sketch = folder_tag(&body, "sketch");
    assert!(sketch.contains(" open"), "{sketch}");
    assert!(sketch.contains("data-state=\"current\""), "{sketch}");
    assert!(!folder_tag(&body, "standup").contains(" open"));
    assert!(!folder_tag(&body, "improv").contains(" open"));
    assert_eq!(body.matches("data-ui=\"nav-here\"").count(), 1);
    let here = body.find("data-ui=\"nav-here\"").unwrap();
    assert!(here > body.find("data-folder=\"sketch\"").unwrap());
    assert!(here < body.find("data-folder=\"improv\"").unwrap());
    assert!(body.contains("href=\"/sketch/shows\" class=\"on\" aria-current=\"page\""));
}

#[tokio::test]
async fn other_folders_open_as_the_browser_left_them() {
    let app = TestApp::new();
    let owner = app.owner();
    let body = get_with_cookies(&owner, "/", "cia_nav=improv.standup")
        .await
        .body;
    assert!(folder_tag(&body, "standup").contains(" open"));
    assert!(!folder_tag(&body, "sketch").contains(" open"));
    assert!(folder_tag(&body, "improv").contains(" open"));
    // Junk in the cookie is ignored.
    let body = get_with_cookies(&owner, "/tape", "cia_nav=x.<b>.sketch")
        .await
        .body;
    assert!(folder_tag(&body, "sketch").contains(" open"));
    assert!(!folder_tag(&body, "standup").contains(" open"));
    // Never chosen: only the current mode's folder.
    let body = get_with_cookies(&owner, "/", "cia_mode=improv").await.body;
    assert!(folder_tag(&body, "improv").contains(" open"));
    assert!(!folder_tag(&body, "standup").contains(" open"));
}

#[tokio::test]
async fn mode_follows_the_last_mode_page_visited() {
    let app = TestApp::new();
    let owner = app.owner();
    // No cookie yet: stand-up.
    assert_eq!(timer_mode(&owner.get("/").await.body), "standup");
    // A mode page sets the mode and the timer counts toward it.
    let res = owner.get("/improv/games").await;
    assert!(res
        .header("set-cookie")
        .is_some_and(|c| c.starts_with("cia_mode=improv;")));
    assert_eq!(timer_mode(&res.body), "improv");
    // A shared page keeps the last mode and sets nothing.
    let res = get_with_cookies(&owner, "/calendar", "cia_mode=improv").await;
    assert!(res.header("set-cookie").is_none());
    assert_eq!(timer_mode(&res.body), "improv");
    // Same mode again: no new cookie. Another mode: switches.
    let res = get_with_cookies(&owner, "/improv/warmups", "cia_mode=improv").await;
    assert!(res.header("set-cookie").is_none());
    let res = get_with_cookies(&owner, "/sketch/board", "cia_mode=improv").await;
    assert!(res
        .header("set-cookie")
        .is_some_and(|c| c.starts_with("cia_mode=sketch;")));
    // Not for API answers, misses or signed-out visitors.
    assert!(owner.get("/api/timer").await.header("set-cookie").is_none());
    assert!(owner
        .get("/standup/nope")
        .await
        .header("set-cookie")
        .is_none());
    let anon = app.anon().get("/ideas").await;
    assert!(anon.redirects_to("/signin"));
    assert!(anon
        .headers
        .get_all("set-cookie")
        .iter()
        .all(|c| !c.to_str().unwrap().starts_with("cia_mode")));
    // Old bookmarks of the mode picker still work.
    let res = owner.get("/mode/sketch").await;
    assert!(res.redirects_to("/sketch/board"));
    assert!(res
        .header("set-cookie")
        .unwrap()
        .starts_with("cia_mode=sketch"));
    assert_eq!(owner.get("/mode/nope").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn guest_pages_get_no_nav_and_no_mode() {
    let app = TestApp::new();
    let s = app.add_script("Waving back", "final", "");
    let show = app.add_show("Winter showcase", &[s]);
    let tech = app.guest(GuestKind::Tech, Some(show), &[]);
    for path in ["/g".to_string(), format!("/g/scripts/{s}")] {
        let res = tech.get(&path).await;
        assert_eq!(res.status, StatusCode::OK, "{path}");
        for owner_bit in ["nav-folder", "nav-list", "id=\"nav-menu\"", "nav.js"] {
            assert!(!res.body.contains(owner_bit), "{path} has {owner_bit}");
        }
        assert!(res.header("set-cookie").is_none(), "{path}");
    }
    // A guest who tries an owner mode page is sent away without a mode cookie.
    let res = tech.get("/sketch/scripts").await;
    assert!(res.redirects_to("/g"));
    assert!(res.header("set-cookie").is_none());
}

#[tokio::test]
async fn security_headers_on_every_response() {
    let app = TestApp::new();
    for res in [
        app.anon().get("/signin").await,
        app.owner().get("/").await,
        app.anon().get("/nope").await,
        app.anon().get("/api/timer").await,
    ] {
        assert_eq!(
            res.header("content-security-policy"),
            Some("default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'")
        );
        assert_eq!(res.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(res.header("referrer-policy"), Some("same-origin"));
    }
}

#[tokio::test]
async fn csrf_rejects_cross_origin_writes() {
    let app = TestApp::new();
    let owner = app.owner();
    let post = |origin: Option<&str>, fetch_site: Option<&str>, cia: bool| {
        let mut b = Request::builder()
            .method(Method::PUT)
            .uri("/api/scripts/1")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(o) = origin {
            b = b.header(header::ORIGIN, o);
        }
        if let Some(s) = fetch_site {
            b = b.header("sec-fetch-site", s);
        }
        if cia {
            b = b.header("x-cia", "1");
        }
        b.body(Body::from("{}")).unwrap()
    };
    assert_eq!(
        owner
            .request(post(Some("https://evil.example"), None, true))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        owner
            .request(post(None, Some("cross-site"), true))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        owner.request(post(None, None, true)).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        owner
            .request(post(Some(TEST_ORIGIN), None, false))
            .await
            .status,
        StatusCode::FORBIDDEN,
        "X-CIA required on /api"
    );
    // Same origin passes CSRF and reaches the handler, which rejects the empty body.
    assert_eq!(
        owner
            .request(post(Some(TEST_ORIGIN), None, true))
            .await
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        owner
            .request(post(None, Some("same-origin"), true))
            .await
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    // Cross-origin form posts to pages are refused too.
    let form = Request::builder()
        .method(Method::POST)
        .uri("/tape")
        .header(header::ORIGIN, "https://evil.example")
        .body(Body::empty())
        .unwrap();
    assert_eq!(owner.request(form).await.status, StatusCode::FORBIDDEN);
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn dev_signin_creates_owner_session() {
    let app = TestApp::empty();
    let res = app.anon().get("/dev/signin").await;
    assert!(res.redirects_to("/"));
    let cookie = res.header("set-cookie").unwrap();
    assert!(cookie.starts_with("cia_session=") && cookie.contains("HttpOnly"));
    let token = cookie
        .trim_start_matches("cia_session=")
        .split(';')
        .next()
        .unwrap();
    let mut client = app.anon();
    client.cookie = Some(token.to_string());
    assert_eq!(client.get("/").await.status, StatusCode::OK);
}

/// `/dev/signin` is compiled only with debug assertions; release test runs check it is gone.
#[cfg(not(debug_assertions))]
#[tokio::test]
async fn dev_signin_absent_in_release() {
    let app = TestApp::empty();
    assert!(app.anon().get("/dev/signin").await.redirects_to("/setup"));
    let app = TestApp::new();
    assert_eq!(
        app.anon().get("/dev/signin").await.status,
        StatusCode::NOT_FOUND
    );
}

// ------------------------------------------------------------------ guest access rules

struct Fixture {
    app: TestApp,
    first: i64,
    final_a: i64,
    final_b: i64,
    other_final: i64,
    show: i64,
    other_show: i64,
}

fn fixture() -> Fixture {
    let app = TestApp::new();
    let first = app.add_script("Draft", "first", "");
    let final_a = app.add_script("A", "final", "");
    let final_b = app.add_script("B", "final", "");
    let other_final = app.add_script("Elsewhere", "final", "");
    let show = app.add_show("Winter", &[final_b, first, final_a]);
    let other_show = app.add_show("Spring", &[other_final]);
    Fixture {
        app,
        first,
        final_a,
        final_b,
        other_final,
        show,
        other_show,
    }
}

fn guest_ctx(
    f: &Fixture,
    kind: GuestKind,
    show: Option<i64>,
    scripts: &[i64],
    expires_days: i64,
) -> GuestCtx {
    let exp = time::fmt_utc(chrono::Utc::now() + chrono::Duration::days(expires_days));
    let (code_id, _) = f.app.guest_code(kind, show, scripts, &exp);
    GuestCtx { code_id, kind }
}

#[test]
fn tech_and_cast_see_only_finalized_scripts_of_their_show() {
    let f = fixture();
    for kind in [GuestKind::Tech, GuestKind::Cast] {
        let g = guest_ctx(&f, kind, Some(f.show), &[], 30);
        let v = Viewer::Guest(g);
        f.app.db().with(|c| {
            assert_eq!(
                access::scripts_for_guest(c, &g).unwrap(),
                vec![f.final_b, f.final_a],
                "show order"
            );
            assert!(access::can_read_script(c, &v, f.final_a).unwrap());
            assert!(
                !access::can_read_script(c, &v, f.first).unwrap(),
                "not finalized"
            );
            assert!(
                !access::can_read_script(c, &v, f.other_final).unwrap(),
                "other show"
            );
            assert!(access::can_read_show(c, &v, f.show).unwrap());
            assert!(!access::can_read_show(c, &v, f.other_show).unwrap());
        });
    }
}

#[test]
fn cowriter_sees_only_picked_scripts() {
    let f = fixture();
    let g = guest_ctx(&f, GuestKind::Cowriter, None, &[f.first, f.final_a], 1);
    let v = Viewer::Guest(g);
    f.app.db().with(|c| {
        assert_eq!(
            access::scripts_for_guest(c, &g).unwrap(),
            vec![f.first, f.final_a]
        );
        assert!(
            access::can_read_script(c, &v, f.first).unwrap(),
            "any stage"
        );
        assert!(!access::can_read_script(c, &v, f.final_b).unwrap());
        assert!(
            !access::can_read_show(c, &v, f.show).unwrap(),
            "cowriters get no show"
        );
    });
}

#[tokio::test]
async fn expired_or_revoked_codes_see_nothing() {
    let f = fixture();
    let expired = guest_ctx(&f, GuestKind::Tech, Some(f.show), &[], -1);
    let revoked = guest_ctx(&f, GuestKind::Cowriter, None, &[f.first], 1);
    f.app.db().with(|c| {
        c.execute(
            "UPDATE guest_codes SET revoked_at = ?1 WHERE id = ?2",
            (time::now_utc(), revoked.code_id),
        )
        .unwrap();
    });
    for g in [expired, revoked] {
        let v = Viewer::Guest(g);
        f.app.db().with(|c| {
            assert!(access::scripts_for_guest(c, &g).unwrap().is_empty());
            assert!(!access::can_read_script(c, &v, f.final_a).unwrap());
            assert!(!access::can_read_script(c, &v, f.first).unwrap());
            assert!(!access::can_read_show(c, &v, f.show).unwrap());
        });
        // Their sessions no longer authenticate either.
        assert!(f
            .app
            .guest_client(g)
            .get("/g")
            .await
            .redirects_to("/signin"));
    }
}

#[test]
fn owner_reads_everything() {
    let f = fixture();
    f.app.db().with(|c| {
        assert!(access::can_read_script(c, &Viewer::Owner, f.first).unwrap());
        assert!(access::can_read_show(c, &Viewer::Owner, f.other_show).unwrap());
    });
}

#[tokio::test]
async fn notes_routes_are_gone() {
    let app = TestApp::new();
    let owner = app.owner();
    for path in ["/notes", "/api/notes", "/static/js/notes.js"] {
        assert_eq!(
            owner.get(path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}
