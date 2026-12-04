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
    let long = "x".repeat(1001);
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
    assert!(html.contains("<details class=\"day\" data-ui=\"day-group\" data-ui-kind=\"shared\">"));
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

// ------------------------------------------------------------------ snapshots

async fn make_cowriter(
    app: &TestApp,
    scripts: &[i64],
) -> (i64, comedy_is_art::core::testing::Client) {
    let r = app
        .owner()
        .api(
            Method::POST,
            "/api/guests",
            Some(json!({"kind": "cowriter", "script_ids": scripts})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let id = r.json()["id"].as_i64().unwrap();
    let g = app.guest_client(comedy_is_art::core::auth::GuestCtx {
        code_id: id,
        kind: GuestKind::Cowriter,
    });
    (id, g)
}

fn bump(app: &TestApp, script: i64, body: &str) {
    app.db().with(|c| {
        c.execute(
            "UPDATE scripts SET body = ?2, title = 'Renamed', version = version + 1 WHERE id = ?1",
            (script, body),
        )
        .unwrap()
    });
}

const CHANGED: &str = "INT. ROOM - DAY\n\nDANA\nChanged text.\n";

#[tokio::test]
async fn cowriter_codes_snapshot_scripts_and_share_by_version() {
    let app = TestApp::new();
    let s = app.add_script("Alpha", "first", BODY);
    let t = app.add_script("Beta", "first", "Other.\n");
    let (c1, g1) = make_cowriter(&app, &[s, t]).await;
    let (_c2, g2) = make_cowriter(&app, &[s]).await;
    assert_eq!(count(&app, "SELECT count(*) FROM script_snapshots"), 2);
    assert_eq!(count(&app, "SELECT count(*) FROM guest_code_snapshots"), 3);
    // Editing afterwards changes nothing the cowriter is served.
    bump(&app, s, CHANGED);
    for path in [format!("/g/scripts/{s}"), format!("/g/scripts/{s}/comment")] {
        let html = g1.get(&path).await.body.clone();
        assert!(html.contains("Hello there."), "{path}");
        assert!(!html.contains("Changed text."), "{path}");
        assert!(
            html.contains("Alpha") && !html.contains("Renamed"),
            "{path}"
        );
        assert!(html.contains("Version 1, as of "), "{path}");
    }
    // A new code at the new version gets a second snapshot of that script.
    let (_c3, g3) = make_cowriter(&app, &[s]).await;
    assert_eq!(count(&app, "SELECT count(*) FROM script_snapshots"), 3);
    let html = g3.get(&format!("/g/scripts/{s}")).await.body.clone();
    assert!(html.contains("Changed text.") && html.contains("Version 2, as of "));
    assert!(g2
        .get(&format!("/g/scripts/{s}"))
        .await
        .body
        .contains("Hello there."));
    // Removing a code drops the snapshot only it used.
    let o = app.owner();
    o.api(Method::POST, &format!("/api/guests/{c1}/revoke"), None)
        .await;
    o.api(Method::DELETE, &format!("/api/guests/{c1}"), None)
        .await;
    assert_eq!(count(&app, "SELECT count(*) FROM script_snapshots"), 2);
}

#[tokio::test]
async fn comments_record_server_side_snapshot_and_owner_view_uses_it() {
    let app = TestApp::new();
    let s = app.add_script("Alpha", "first", BODY);
    let (code, g) = make_cowriter(&app, &[s]).await;
    let mut it = item(s, "nice");
    // A client-supplied snapshot id is ignored.
    it["snapshot_id"] = json!(9999);
    assert_eq!(
        submit(&app, &g, json!({"author": "Sam", "comments": [it]})).await,
        200
    );
    let snap = count(&app, "SELECT snapshot_id FROM comments");
    assert_eq!(
        snap,
        count(
            &app,
            &format!("SELECT snapshot_id FROM guest_code_snapshots WHERE guest_code_id = {code}")
        )
    );
    let o = app.owner();
    let path = format!("/sketch/scripts/{s}/comments");
    let html = o.get(&path).await.body.clone();
    assert!(html.contains("on version 1 ("));
    assert!(html.contains("Hello there."));
    assert!(html.contains("data-start=\"22\" data-end=\"27\""));
    assert!(!html.contains("text has changed"));
    assert!(!html.contains("Your script has changed since this version"));
    bump(&app, s, CHANGED);
    let html = o.get(&path).await.body.clone();
    assert!(html.contains("Your script has changed since this version"));
    assert!(html.contains("Hello there.") && !html.contains("Changed text."));
    assert!(!html.contains("text has changed"));
    // Deleting the comment, then the code, leaves no orphan snapshot.
    let id = count(&app, "SELECT id FROM comments");
    o.api(Method::DELETE, &format!("/api/comments/{id}"), None)
        .await;
    assert_eq!(count(&app, "SELECT count(*) FROM script_snapshots"), 1);
    o.api(Method::POST, &format!("/api/guests/{code}/revoke"), None)
        .await;
    o.api(Method::DELETE, &format!("/api/guests/{code}"), None)
        .await;
    assert_eq!(count(&app, "SELECT count(*) FROM script_snapshots"), 0);
}

#[tokio::test]
async fn snapshot_outlives_its_code_while_a_comment_uses_it() {
    let app = TestApp::new();
    let s = app.add_script("Alpha", "final", BODY);
    let show = app.add_show("Show", &[s]);
    let (code, g) = make_cowriter(&app, &[s]).await;
    assert_eq!(
        submit(&app, &g, json!({"comments": [item(s, "x")]})).await,
        200
    );
    let o = app.owner();
    o.api(Method::POST, &format!("/api/guests/{code}/revoke"), None)
        .await;
    o.api(Method::DELETE, &format!("/api/guests/{code}"), None)
        .await;
    assert_eq!(count(&app, "SELECT count(*) FROM script_snapshots"), 1);
    let path = format!("/sketch/scripts/{s}/comments");
    assert!(o.get(&path).await.body.contains("on version 1 ("));
    // Tech and cast codes make no snapshots and read the live script.
    bump(&app, s, CHANGED);
    for kind in [GuestKind::Tech, GuestKind::Cast] {
        let t = app.guest(kind, Some(show), &[]);
        let html = t.get(&format!("/g/scripts/{s}")).await.body.clone();
        assert!(html.contains("Changed text.") && !html.contains("Version "));
    }
    assert_eq!(count(&app, "SELECT count(*) FROM script_snapshots"), 1);
}

// ------------------------------------------------------------------ bits (issue #103)

/// A title page the script reading drops and a bit keeps, so the two forms put "Hello" at
/// different offsets.
const TITLED: &str = "Title: Alpha\n\nINT. ROOM - DAY\n\nDANA\nHello there.\n";

/// The text of the `<p>` lines inside the first script page of `variant`, one per line:
/// what offsets are counted against.
fn page_text(html: &str, variant: &str) -> String {
    let at = html
        .find(&format!("data-variant=\"{variant}\""))
        .expect("page");
    let page = &html[at..];
    let page = &page[..page.find("</div>").unwrap()];
    let mut out = String::new();
    for chunk in page.split("<p ").skip(1) {
        let text = &chunk[chunk.find('>').unwrap() + 1..chunk.find("</p>").unwrap()];
        out.push_str(text);
        out.push('\n');
    }
    out
}

fn set_bit(app: &TestApp, script: i64, on: bool) {
    app.db().with(|c| {
        c.execute(
            "UPDATE scripts SET is_bit = ?2, version = version + 1 WHERE id = ?1",
            (script, on),
        )
        .unwrap()
    });
}

#[tokio::test]
async fn a_bit_renders_as_paragraphs_on_the_comment_pages() {
    let app = TestApp::new();
    let s = app.add_script("Alpha", "first", TITLED);
    set_bit(&app, s, true);
    let (_code, g) = make_cowriter(&app, &[s]).await;
    let html = g.get(&format!("/g/scripts/{s}/comment")).await.body.clone();
    assert!(html.contains("class=\"page bit\" id=\"cw-page\""));
    assert!(html.contains("data-variant=\"comment\" data-state=\"bit\""));
    assert!(!html.contains("class=\"who\""));
    assert_eq!(
        page_text(&html, "comment"),
        "Title: Alpha\nINT. ROOM - DAY\nDANA\nHello there.\n"
    );
    // a comment on the bit, at its own offsets, lands on the owner's copy of it
    let it = json!({"script_id": s, "quote": "Hello", "start_offset": 34, "end_offset": 39, "text": "ha"});
    assert_eq!(submit(&app, &g, json!({"comments": [it]})).await, 200);
    let html = app
        .owner()
        .get(&format!("/sketch/scripts/{s}/comments"))
        .await
        .body
        .clone();
    assert!(html.contains("data-variant=\"snapshot\" data-state=\"bit\""));
    assert_eq!(
        page_text(&html, "snapshot")
            .chars()
            .skip(34)
            .take(5)
            .collect::<String>(),
        "Hello"
    );
    assert!(html.contains("data-start=\"34\" data-end=\"39\""));
}

#[tokio::test]
async fn a_snapshot_taken_as_a_script_stays_a_script_after_the_card_becomes_a_bit() {
    let app = TestApp::new();
    let s = app.add_script("Alpha", "first", TITLED);
    let (_code, g) = make_cowriter(&app, &[s]).await;
    // "Hello" read as a script: the title page is dropped
    let it = json!({"script_id": s, "quote": "Hello", "start_offset": 21, "end_offset": 26, "text": "ha"});
    assert_eq!(submit(&app, &g, json!({"comments": [it]})).await, 200);
    set_bit(&app, s, true);
    // the cowriter's pages still show the script as it was shared
    for path in [format!("/g/scripts/{s}"), format!("/g/scripts/{s}/comment")] {
        let html = g.get(&path).await.body.clone();
        assert!(html.contains("class=\"who\""), "{path}");
        assert!(!html.contains("data-state=\"bit\""), "{path}");
        assert!(!html.contains("Title: Alpha"), "{path}");
    }
    let html = g.get(&format!("/g/scripts/{s}/comment")).await.body.clone();
    assert_eq!(
        page_text(&html, "comment"),
        "INT. ROOM - DAY\nDANA\nHello there.\n"
    );
    // the owner's copy is the script too, and the highlight still lands on "Hello"
    let html = app
        .owner()
        .get(&format!("/sketch/scripts/{s}/comments"))
        .await
        .body
        .clone();
    assert!(html.contains("Your script has changed since this version"));
    assert!(!html.contains("data-state=\"bit\""));
    let text = page_text(&html, "snapshot");
    assert_eq!(text, "INT. ROOM - DAY\nDANA\nHello there.\n");
    assert_eq!(text.chars().skip(21).take(5).collect::<String>(), "Hello");
    let form: bool = app.db().with(|c| {
        c.query_row("SELECT is_bit FROM script_snapshots", [], |r| r.get(0))
            .unwrap()
    });
    assert!(!form);
}
