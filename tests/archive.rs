//! Archive: listing, search, restore, delete forever, auth.

use axum::http::Method;
use comedy_is_art::core::testing::{Client, TestApp};
use serde_json::Value;

fn sticky(app: &TestApp, text: &str, col: &str, archived: Option<&str>) -> i64 {
    app.db().with(|c| {
        c.execute(
            "INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at, archived_at)
             VALUES ('joke', ?1, ?2, 1, '2026-01-01', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', ?3)",
            (col, text, archived),
        )
        .unwrap();
        c.last_insert_rowid()
    })
}

/// A sketch idea (a note in the board's Ideas column), archived at `archived` if given.
fn note(app: &TestApp, text: &str, archived: Option<&str>) -> i64 {
    let id = app.add_note(text);
    if let Some(at) = archived {
        archive_script(app, id, at);
    }
    id
}

fn archive_script(app: &TestApp, id: i64, at: &str) {
    app.db().with(|c| {
        c.execute(
            "UPDATE scripts SET archived_at = ?1 WHERE id = ?2",
            (at, id),
        )
        .unwrap();
    });
}

async fn get(c: &Client, path: &str) -> Value {
    let r = c.api(Method::GET, path, None).await;
    assert_eq!(r.status, 200, "{path}");
    r.json()
}

fn texts(v: &Value) -> Vec<String> {
    v["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["entries"].as_array().unwrap().iter())
        .map(|e| e["text"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn lists_archived_only_newest_first_in_day_groups() {
    let app = TestApp::new();
    sticky(&app, "live", "joke", None);
    sticky(&app, "old", "joke", Some("2026-03-01T12:00:00Z"));
    sticky(&app, "newer", "tightened", Some("2026-04-10T12:00:00Z"));
    sticky(&app, "newest", "done", Some("2026-04-10T13:00:00Z"));
    note(&app, "a pitch", Some("2026-05-01T12:00:00Z"));
    let v = get(&app.owner(), "/api/archive?kind=standup").await;
    assert_eq!(texts(&v), ["newest", "newer", "old"]);
    assert_eq!(v["groups"].as_array().unwrap().len(), 2);
    assert_eq!(v["groups"][0]["count"], 2);
    assert_eq!(v["groups"][0]["entries"][0]["place"], "Done");
}

#[tokio::test]
async fn sketch_lists_ideas_and_scripts() {
    let app = TestApp::new();
    note(
        &app,
        "Pitch one\nwith a second line",
        Some("2026-05-01T12:00:00Z"),
    );
    let s = app.add_script("Script one", "middle", "body");
    archive_script(&app, s, "2026-05-02T12:00:00Z");
    app.add_script("Live script", "first", "");
    let o = app.owner();
    let v = get(&o, "/api/archive?kind=sketch").await;
    // an idea shows its first line
    assert_eq!(texts(&v), ["Script one", "Pitch one"]);
    assert_eq!(v["groups"][0]["entries"][0]["kind"], "script");
    assert_eq!(v["groups"][0]["entries"][0]["place"], "Drafts hell");
    assert_eq!(v["groups"][1]["entries"][0]["place"], "Ideas");
    // an idea is found by any of its text
    let v = get(&o, "/api/archive?kind=sketch&q=second").await;
    assert_eq!(texts(&v), ["Pitch one"]);
    let bad = app
        .owner()
        .api(Method::GET, "/api/archive?kind=nope", None)
        .await;
    assert_eq!(bad.status, 400);
}

#[tokio::test]
async fn search_filters_and_escapes_wildcards() {
    let app = TestApp::new();
    sticky(
        &app,
        "Airline peanuts",
        "joke",
        Some("2026-03-01T12:00:00Z"),
    );
    sticky(&app, "100% true", "joke", Some("2026-03-01T12:00:00Z"));
    sticky(&app, "Other", "joke", Some("2026-03-01T12:00:00Z"));
    let o = app.owner();
    let v = get(&o, "/api/archive?q=PEANUT").await;
    assert_eq!(texts(&v), ["Airline peanuts"]);
    let v = get(&o, "/api/archive?q=%25").await;
    assert_eq!(texts(&v), ["100% true"]);
    let v = get(&o, "/api/archive?q=zzz").await;
    assert!(texts(&v).is_empty());
}

#[tokio::test]
async fn restore_clears_archived_at_and_keeps_column() {
    let app = TestApp::new();
    let id = sticky(
        &app,
        "bring back",
        "tightened",
        Some("2026-03-01T12:00:00Z"),
    );
    let p = note(&app, "pitch back", Some("2026-03-01T12:00:00Z"));
    let s = app.add_script("script back", "final", "");
    archive_script(&app, s, "2026-03-01T12:00:00Z");
    let o = app.owner();
    for path in [
        format!("/api/archive/sticky/{id}/restore"),
        format!("/api/archive/script/{p}/restore"),
        format!("/api/archive/script/{s}/restore"),
    ] {
        assert_eq!(o.api(Method::POST, &path, None).await.status, 200);
        // second time it is no longer archived
        assert_eq!(o.api(Method::POST, &path, None).await.status, 404);
    }
    let (col, at): (String, Option<String>) = app.db().with(|c| {
        c.query_row(
            "SELECT col, archived_at FROM stickies WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    });
    assert_eq!(col, "tightened");
    assert!(at.is_none());
    let v = get(&o, "/api/archive?kind=sketch").await;
    assert!(texts(&v).is_empty());
}

#[tokio::test]
async fn delete_forever_only_removes_archived_items() {
    let app = TestApp::new();
    let gone = sticky(&app, "gone", "joke", Some("2026-03-01T12:00:00Z"));
    let live = sticky(&app, "live", "joke", None);
    let o = app.owner();
    let r = o
        .api(Method::DELETE, &format!("/api/archive/sticky/{live}"), None)
        .await;
    assert_eq!(r.status, 404);
    let r = o
        .api(Method::DELETE, &format!("/api/archive/sticky/{gone}"), None)
        .await;
    assert_eq!(r.status, 200);
    let n: i64 = app.db().with(|c| {
        c.query_row("SELECT count(*) FROM stickies", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(n, 1);
    let r = o.api(Method::DELETE, "/api/archive/widget/1", None).await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn pages_render_and_require_owner() {
    let app = TestApp::new();
    sticky(&app, "<b>x</b>", "joke", Some("2026-03-01T12:00:00Z"));
    let o = app.owner();
    for path in ["/standup/archive", "/sketch/archive"] {
        let r = o.get(path).await;
        assert_eq!(r.status, 200);
        assert!(!r.body.clone().contains("Not built yet"));
        assert!(app.anon().get(path).await.is_denied());
    }
    let body = o.get("/standup/archive").await.body.clone();
    assert!(!body.contains("<b>x"));
    assert!(body.contains("<details class=\"day\""));
    assert!(!body.contains("<details class=\"day\" open"));
    let id = sticky(&app, "z", "joke", Some("2026-03-01T12:00:00Z"));
    let g = app.guest(comedy_is_art::core::auth::GuestKind::Tech, None, &[]);
    for (m, p) in [
        (Method::GET, "/api/archive".to_string()),
        (Method::POST, format!("/api/archive/sticky/{id}/restore")),
        (Method::DELETE, format!("/api/archive/sticky/{id}")),
    ] {
        assert!(app.anon().api(m.clone(), &p, None).await.is_denied());
        assert!(g.api(m, &p, None).await.is_denied());
    }
    assert!(g.get("/standup/archive").await.is_denied());
}
