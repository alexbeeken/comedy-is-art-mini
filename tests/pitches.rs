//! Sketch pitches board.

use axum::http::Method;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::{Client, TestApp};
use serde_json::json;

async fn add(c: &Client, text: &str) -> i64 {
    let r = c
        .api(Method::POST, "/api/pitches", Some(json!({ "text": text })))
        .await;
    assert_eq!(r.status, 200, "add {text}");
    r.json()["id"].as_i64().unwrap()
}

async fn mv(c: &Client, id: i64, col: &str, before: Option<i64>) -> u16 {
    c.api(
        Method::POST,
        &format!("/api/pitches/{id}/move"),
        Some(json!({ "col": col, "before_id": before })),
    )
    .await
    .status
    .as_u16()
}

/// Ids in a column, in board order.
fn order(app: &TestApp, col: &str) -> Vec<i64> {
    app.db().with(|c| {
        let mut st = c
            .prepare(
                "SELECT id FROM pitches WHERE col = ?1 AND archived_at IS NULL ORDER BY position, id",
            )
            .unwrap();
        st.query_map([col], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    })
}

fn count(app: &TestApp, sql: &str) -> i64 {
    app.db()
        .with(|c| c.query_row(sql, [], |r| r.get(0)).unwrap())
}

#[tokio::test]
async fn page_renders_columns_and_stickies() {
    let app = TestApp::new();
    let o = app.owner();
    add(&o, "A GPS that gave up <b>").await;
    let r = o.get("/sketch/pitches").await;
    assert_eq!(r.status, 200);
    let body = r.body.clone();
    for s in ["Ideas", "Legs", "Ready", "A GPS that gave up &#60;b&#62;"] {
        assert!(body.contains(s), "missing {s}");
    }
}

#[tokio::test]
async fn create_validates_and_logs() {
    let app = TestApp::new();
    let o = app.owner();
    let id = add(&o, "  Wedding DJ  ").await;
    let text: String = app.db().with(|c| {
        c.query_row("SELECT text FROM pitches WHERE id = ?1", [id], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(text, "Wedding DJ");
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM activity WHERE kind = 'pitch_added'"
        ),
        1
    );
    for bad in ["", "   "] {
        let r = o
            .api(Method::POST, "/api/pitches", Some(json!({ "text": bad })))
            .await;
        assert_eq!(r.status, 422);
    }
    let ok = "x".repeat(255);
    assert_eq!(
        o.api(Method::POST, "/api/pitches", Some(json!({ "text": ok })))
            .await
            .status,
        200
    );
    let long = "x".repeat(256);
    assert_eq!(
        o.api(Method::POST, "/api/pitches", Some(json!({ "text": long })))
            .await
            .status,
        422
    );
}

#[tokio::test]
async fn edit_pitch() {
    let app = TestApp::new();
    let o = app.owner();
    let id = add(&o, "one").await;
    let p = format!("/api/pitches/{id}");
    let r = o
        .api(Method::PATCH, &p, Some(json!({ "text": "two" })))
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["text"], "two");
    assert_eq!(
        o.api(Method::PATCH, &p, Some(json!({ "text": " " })))
            .await
            .status,
        422
    );
    assert_eq!(
        o.api(
            Method::PATCH,
            "/api/pitches/9999",
            Some(json!({ "text": "x" }))
        )
        .await
        .status,
        404
    );
}

#[tokio::test]
async fn move_orders_within_and_across_columns() {
    let app = TestApp::new();
    let o = app.owner();
    let a = add(&o, "a").await;
    let b = add(&o, "b").await;
    let c = add(&o, "c").await;
    // Newest first.
    assert_eq!(order(&app, "ideas"), vec![c, b, a]);
    // a before c -> a, c, b
    assert_eq!(mv(&o, a, "ideas", Some(c)).await, 200);
    assert_eq!(order(&app, "ideas"), vec![a, c, b]);
    // a before b -> c, a, b
    assert_eq!(mv(&o, a, "ideas", Some(b)).await, 200);
    assert_eq!(order(&app, "ideas"), vec![c, a, b]);
    // to the end of the same column
    assert_eq!(mv(&o, c, "ideas", None).await, 200);
    assert_eq!(order(&app, "ideas"), vec![a, b, c]);
    // across columns
    assert_eq!(mv(&o, b, "legs", None).await, 200);
    assert_eq!(mv(&o, a, "legs", None).await, 200);
    assert_eq!(order(&app, "legs"), vec![b, a]);
    assert_eq!(mv(&o, c, "legs", Some(a)).await, 200);
    assert_eq!(order(&app, "legs"), vec![b, c, a]);
    assert_eq!(order(&app, "ideas"), Vec::<i64>::new());
    // errors
    assert_eq!(mv(&o, a, "nope", None).await, 422);
    assert_eq!(mv(&o, 9999, "legs", None).await, 404);
    assert_eq!(mv(&o, a, "ready", Some(b)).await, 422);
}

#[tokio::test]
async fn start_draft_rules() {
    let app = TestApp::new();
    let o = app.owner();
    let id = add(&o, "Reply-all interview").await;
    let url = format!("/api/pitches/{id}/start-draft");
    for col in ["ideas", "legs"] {
        mv(&o, id, col, None).await;
        assert_eq!(o.api(Method::POST, &url, None).await.status, 409, "{col}");
    }
    mv(&o, id, "ready", None).await;
    let r = o.api(Method::POST, &url, None).await;
    assert_eq!(r.status, 200);
    let sid = r.json()["id"].as_i64().unwrap();
    let (title, stage, day, body, pitch): (String, String, String, String, i64) =
        app.db().with(|c| {
            c.query_row(
                "SELECT title, stage, first_draft_day, body, pitch_id FROM scripts WHERE id = ?1",
                [sid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap()
        });
    assert_eq!(title, "Reply-all interview");
    assert_eq!(stage, "first");
    assert_eq!(day, comedy_is_art::core::time::today());
    assert_eq!(body, "");
    assert_eq!(pitch, id);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM activity WHERE kind = 'script_started'"
        ),
        1
    );
    // Not twice.
    assert_eq!(o.api(Method::POST, &url, None).await.status, 409);
    assert_eq!(count(&app, "SELECT count(*) FROM scripts"), 1);
    // Page shows the link instead of the button.
    let page = o.get("/sketch/pitches").await.body.clone();
    assert!(page.contains("script started"));
    assert!(!page.contains("Start first draft"));
    assert_eq!(
        o.api(Method::POST, "/api/pitches/9999/start-draft", None)
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn archive_hides_pitch() {
    let app = TestApp::new();
    let o = app.owner();
    let id = add(&o, "gone").await;
    let url = format!("/api/pitches/{id}/archive");
    assert_eq!(o.api(Method::POST, &url, None).await.status, 200);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM pitches WHERE archived_at IS NOT NULL"
        ),
        1
    );
    let page = o.get("/sketch/pitches").await.body.clone();
    assert!(!page.contains("gone"));
    assert_eq!(o.api(Method::POST, &url, None).await.status, 404);
}

#[tokio::test]
async fn every_route_requires_the_owner() {
    let app = TestApp::new();
    let o = app.owner();
    let id = add(&o, "p").await;
    let routes: Vec<(Method, String, Option<serde_json::Value>)> = vec![
        (
            Method::POST,
            "/api/pitches".into(),
            Some(json!({"text":"x"})),
        ),
        (
            Method::PATCH,
            format!("/api/pitches/{id}"),
            Some(json!({"text":"x"})),
        ),
        (
            Method::POST,
            format!("/api/pitches/{id}/move"),
            Some(json!({"col":"legs","before_id":null})),
        ),
        (Method::POST, format!("/api/pitches/{id}/archive"), None),
        (Method::POST, format!("/api/pitches/{id}/start-draft"), None),
    ];
    let guest = app.guest(GuestKind::Cowriter, None, &[]);
    for (m, path, body) in routes {
        let r = app.anon().api(m.clone(), &path, body.clone()).await;
        assert_eq!(r.status, 401, "anon {path}");
        let r = guest.api(m, &path, body).await;
        assert_eq!(r.status, 403, "guest {path}");
    }
    let r = app.anon().get("/sketch/pitches").await;
    assert!(r.redirects_to("/signin"));
    let r = guest.get("/sketch/pitches").await;
    assert!(r.redirects_to("/g"));
    assert_eq!(count(&app, "SELECT count(*) FROM pitches"), 1);
}
