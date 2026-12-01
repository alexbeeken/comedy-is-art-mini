//! Comments: submit, limits, access, owner list/resolve/delete, changed quote, auth.

use axum::http::Method;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::TestApp;
use serde_json::{json, Value};

const BODY: &str = "INT. ROOM - DAY\n\nDANA\nHello there.\n";

fn count(app: &TestApp, sql: &str) -> i64 {
    app.db()
        .with(|c| c.query_row(sql, [], |r| r.get(0)).unwrap())
}

fn item(script_id: i64, text: &str) -> Value {
    json!({"script_id": script_id, "quote": "Hello", "start_offset": 22, "end_offset": 27, "text": text})
}

async fn submit(app: &TestApp, who: &comedy_is_art::core::testing::Client, body: Value) -> u16 {
    let _ = app;
    who.api(Method::POST, "/api/g/comments", Some(body))
        .await
        .status
        .as_u16()
}

#[tokio::test]
async fn submit_creates_one_session_per_batch() {
    let app = TestApp::new();
    let s = app.add_script("A", "first", BODY);
    let g = app.guest(GuestKind::Cowriter, None, &[s]);
    let body = json!({"author": "Sam", "comments": [item(s, "one"), item(s, "two")]});
    assert_eq!(submit(&app, &g, body.clone()).await, 200);
    assert_eq!(submit(&app, &g, body).await, 200);
    assert_eq!(count(&app, "SELECT count(*) FROM comment_sessions"), 2);
    assert_eq!(count(&app, "SELECT count(*) FROM comments"), 4);
    let anon = json!({"author": "  ", "comments": [item(s, "x")]});
    assert_eq!(submit(&app, &g, anon).await, 200);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM comment_sessions WHERE author IS NULL"
        ),
        1
    );
}

#[tokio::test]
async fn submit_limits() {
    let app = TestApp::new();
    let s = app.add_script("A", "first", BODY);
    let g = app.guest(GuestKind::Cowriter, None, &[s]);
    let long = "x".repeat(256);
    assert_eq!(
        submit(&app, &g, json!({"comments": [item(s, &long)]})).await,
        422
    );
    assert_eq!(
        submit(&app, &g, json!({"comments": [item(s, "  ")]})).await,
        422
    );
    assert_eq!(submit(&app, &g, json!({"comments": []})).await, 422);
    let name = "n".repeat(61);
    assert_eq!(
        submit(
            &app,
            &g,
            json!({"author": name, "comments": [item(s, "a")]})
        )
        .await,
        422
    );
    let mut bad = item(s, "a");
    bad["end_offset"] = json!(22);
    assert_eq!(submit(&app, &g, json!({"comments": [bad]})).await, 422);
    let mut big = item(s, "a");
    big["quote"] = json!("q".repeat(1001));
    assert_eq!(submit(&app, &g, json!({"comments": [big]})).await, 422);
    let ok = "y".repeat(255);
    let name_ok = "n".repeat(60);
    assert_eq!(
        submit(
            &app,
            &g,
            json!({"author": name_ok, "comments": [item(s, &ok)]})
        )
        .await,
        200
    );
    assert_eq!(count(&app, "SELECT count(*) FROM comment_sessions"), 1);
}

#[tokio::test]
async fn script_access_is_enforced_per_comment() {
    let app = TestApp::new();
    let a = app.add_script("A", "first", BODY);
    let b = app.add_script("B", "first", BODY);
    let g = app.guest(GuestKind::Cowriter, None, &[a]);
    let body = json!({"comments": [item(a, "ok"), item(b, "not mine")]});
    assert_eq!(submit(&app, &g, body).await, 403);
    assert_eq!(count(&app, "SELECT count(*) FROM comment_sessions"), 0);
    assert_eq!(count(&app, "SELECT count(*) FROM comments"), 0);
    // An archived script is hidden from guests.
    app.db().with(|c| {
        c.execute(
            "UPDATE scripts SET archived_at = '2026-01-01T00:00:00Z' WHERE id = ?1",
            [a],
        )
        .unwrap()
    });
    assert_eq!(
        submit(&app, &g, json!({"comments": [item(a, "x")]})).await,
        403
    );
}

#[tokio::test]
async fn other_roles_and_expired_codes_are_rejected() {
    let app = TestApp::new();
    let s = app.add_script("A", "final", BODY);
    let show = app.add_show("S", &[s]);
    let body = json!({"comments": [item(s, "x")]});
    for kind in [GuestKind::Tech, GuestKind::Cast] {
        let g = app.guest(kind, Some(show), &[]);
        assert_eq!(submit(&app, &g, body.clone()).await, 403);
        assert!(g.get(&format!("/g/scripts/{s}/comment")).await.is_denied());
    }
    let owner = app.owner();
    assert_eq!(submit(&app, &owner, body.clone()).await, 403);
    assert_eq!(submit(&app, &app.anon(), body.clone()).await, 401);

    let (id, _) = app.guest_code(GuestKind::Cowriter, None, &[s], "2020-01-01T00:00:00Z");
    let expired = app.guest_client(comedy_is_art::core::auth::GuestCtx {
        code_id: id,
        kind: GuestKind::Cowriter,
    });
    assert_eq!(submit(&app, &expired, body).await, 401);
    assert!(expired
        .get(&format!("/g/scripts/{s}/comment"))
        .await
        .is_denied());
    assert_eq!(count(&app, "SELECT count(*) FROM comments"), 0);
}

#[tokio::test]
async fn cowriter_page_has_banner_and_no_existing_comments() {
    let app = TestApp::new();
    let a = app.add_script("Alpha", "first", BODY);
    let b = app.add_script("Beta", "first", "A line.\n");
    let c = app.add_script("Gamma", "first", BODY);
    let g = app.guest(GuestKind::Cowriter, None, &[a, b]);
    assert_eq!(
        submit(&app, &g, json!({"comments": [item(a, "SECRETNOTE")]})).await,
        200
    );
    let r = g.get(&format!("/g/scripts/{b}/comment")).await;
    assert_eq!(r.status, 200);
    let html = r.body.clone();
    assert!(html.contains(
        "Comments will be lost forever if you close the page without submitting. Refreshing is ok."
    ));
    assert!(html.contains("Script 2 of 2"));
    assert!(html.contains("A line."));
    assert!(!html.contains("cue"));
    let r = g.get(&format!("/g/scripts/{a}/comment")).await;
    let html = r.body.clone();
    assert!(!html.contains("SECRETNOTE"));
    // A script outside the code is not there.
    assert_eq!(g.get(&format!("/g/scripts/{c}/comment")).await.status, 404);
    // No comment-returning endpoint for guests.
    for path in [
        format!("/sketch/scripts/{a}/comments"),
        format!("/api/scripts/{a}/comments/count"),
    ] {
        assert!(g.get(&path).await.is_denied(), "{path}");
    }
    assert!(
        g.api(Method::GET, "/api/g/comments", None)
            .await
            .status
            .as_u16()
            >= 400
    );
}

#[tokio::test]
async fn owner_lists_resolves_and_deletes() {
    let app = TestApp::new();
    let s = app.add_script("Alpha", "first", BODY);
    let g = app.guest(GuestKind::Cowriter, None, &[s]);
    let mut changed = item(s, "stale one");
    changed["quote"] = json!("gone words");
    assert_eq!(
        submit(
            &app,
            &g,
            json!({"author": "Sam", "comments": [item(s, "fresh one"), changed]})
        )
        .await,
        200
    );
    assert_eq!(
        submit(&app, &g, json!({"comments": [item(s, "anon one")]})).await,
        200
    );
    let o = app.owner();
    let page = o.get(&format!("/sketch/scripts/{s}/comments")).await;
    assert_eq!(page.status, 200);
    let html = page.body.clone();
    assert!(html.contains("Sam · "));
    assert!(html.contains("(anonymous) · "));
    assert!(html.contains("2 comments"));
    assert!(html.contains("1 comment<"));
    assert!(html.contains("fresh one"));
    assert_eq!(html.matches("text has changed").count(), 1);
    assert!(html.contains("<details class=\"day\">"));
    assert!(!html.contains("<details class=\"day\" open"));

    let n = o
        .api(
            Method::GET,
            &format!("/api/scripts/{s}/comments/count"),
            None,
        )
        .await;
    assert_eq!(n.json()["count"], 3);
    let id = count(&app, "SELECT min(id) FROM comments");
    let r = o
        .api(Method::POST, &format!("/api/comments/{id}/resolve"), None)
        .await;
    assert_eq!(r.status, 200);
    let n = o
        .api(
            Method::GET,
            &format!("/api/scripts/{s}/comments/count"),
            None,
        )
        .await;
    assert_eq!(n.json()["count"], 2);
    let r = o
        .api(Method::DELETE, &format!("/api/comments/{id}"), None)
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(count(&app, "SELECT count(*) FROM comments"), 2);
    // Deleting the last comment of a session removes the session.
    let anon_id = count(&app, "SELECT max(id) FROM comments");
    o.api(Method::DELETE, &format!("/api/comments/{anon_id}"), None)
        .await;
    assert_eq!(count(&app, "SELECT count(*) FROM comment_sessions"), 1);
    assert_eq!(
        o.api(Method::DELETE, "/api/comments/99999", None)
            .await
            .status,
        404
    );
    assert_eq!(o.get("/sketch/scripts/99999/comments").await.status, 404);
}

#[tokio::test]
async fn owner_routes_reject_unauthenticated_and_guests() {
    let app = TestApp::new();
    let s = app.add_script("A", "first", BODY);
    let g = app.guest(GuestKind::Cowriter, None, &[s]);
    let page = format!("/sketch/scripts/{s}/comments");
    assert!(app.anon().get(&page).await.redirects_to("/signin"));
    assert!(g.get(&page).await.redirects_to("/g"));
    assert!(app
        .anon()
        .get(&format!("/g/scripts/{s}/comment"))
        .await
        .redirects_to("/signin"));
    let apis = [
        (Method::GET, format!("/api/scripts/{s}/comments/count")),
        (Method::POST, "/api/comments/1/resolve".to_string()),
        (Method::DELETE, "/api/comments/1".to_string()),
    ];
    for (m, p) in apis {
        assert_eq!(app.anon().api(m.clone(), &p, None).await.status, 401, "{p}");
        assert_eq!(g.api(m, &p, None).await.status, 403, "{p}");
    }
}
