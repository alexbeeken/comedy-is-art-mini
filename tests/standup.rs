//! Stand-up: ideas wall, board, cut/edit modal.

use axum::http::Method;
use comedy_is_art::core::testing::{Client, TestApp};
use comedy_is_art::core::time;
use serde_json::json;

async fn add(c: &Client, kind: &str, text: &str) -> i64 {
    let r = c
        .api(
            Method::POST,
            "/api/standup/stickies",
            Some(json!({"kind": kind, "text": text})),
        )
        .await;
    assert_eq!(r.status, 200, "create failed");
    r.json()["id"].as_i64().unwrap()
}

async fn mv(c: &Client, id: i64, col: &str, before: Option<i64>) -> u16 {
    c.api(
        Method::POST,
        &format!("/api/standup/stickies/{id}/move"),
        Some(json!({"col": col, "before_id": before})),
    )
    .await
    .status
    .as_u16()
}

fn col_ids(app: &TestApp, col: &str) -> Vec<i64> {
    app.db().with(|c| {
        let mut st = c
            .prepare(
                "SELECT id FROM stickies WHERE col = ?1 AND archived_at IS NULL ORDER BY position",
            )
            .unwrap();
        st.query_map([col], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    })
}

#[tokio::test]
async fn create_both_kinds_and_validate() {
    let app = TestApp::new();
    let c = app.owner();
    add(&c, "observation", "Mugs").await;
    add(&c, "joke", "Passwords").await;
    assert_eq!(col_ids(&app, "observation").len(), 1);
    assert_eq!(col_ids(&app, "joke").len(), 1);
    let post = |body| c.api(Method::POST, "/api/standup/stickies", Some(body));
    assert_eq!(
        post(json!({"kind": "joke", "text": "   "})).await.status,
        422
    );
    assert_eq!(
        post(json!({"kind": "joke", "text": "x".repeat(256)}))
            .await
            .status,
        422
    );
    assert_eq!(
        post(json!({"kind": "observation", "text": "x".repeat(255)}))
            .await
            .status,
        200
    );
    assert_eq!(post(json!({"kind": "cut", "text": "hi"})).await.status, 422);
    let n: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT count(*) FROM activity WHERE kind = 'sticky_added'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(n, 3);
}

#[tokio::test]
async fn move_orders_and_logs() {
    let app = TestApp::new();
    let c = app.owner();
    let a = add(&c, "joke", "a").await;
    let b = add(&c, "joke", "b").await;
    let d = add(&c, "joke", "d").await;
    assert_eq!(col_ids(&app, "joke"), vec![a, b, d]);
    assert_eq!(mv(&c, d, "joke", Some(a)).await, 200);
    assert_eq!(col_ids(&app, "joke"), vec![d, a, b]);
    assert_eq!(mv(&c, d, "joke", Some(b)).await, 200);
    assert_eq!(col_ids(&app, "joke"), vec![a, d, b]);
    assert_eq!(mv(&c, a, "joke", None).await, 200);
    assert_eq!(col_ids(&app, "joke"), vec![d, b, a]);
    // into another column, between neighbours
    assert_eq!(mv(&c, a, "tightened", None).await, 200);
    assert_eq!(mv(&c, b, "tightened", None).await, 200);
    assert_eq!(mv(&c, d, "tightened", Some(b)).await, 200);
    assert_eq!(col_ids(&app, "tightened"), vec![a, d, b]);
    // before_id must be in the target column; column must exist
    assert_eq!(mv(&c, a, "done", Some(b)).await, 422);
    assert_eq!(mv(&c, a, "nope", None).await, 422);
    assert_eq!(mv(&c, 9999, "done", None).await, 404);
    let n: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT count(*) FROM activity WHERE kind = 'joke_tightened'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(n, 3);
}

#[tokio::test]
async fn column_limits_on_text() {
    let app = TestApp::new();
    let c = app.owner();
    let id = add(&c, "joke", "short").await;
    let cl = &c;
    let put = |id: i64, text: String| async move {
        let c = cl;
        c.api(
            Method::PUT,
            &format!("/api/standup/stickies/{id}/text"),
            Some(json!({ "text": text })),
        )
        .await
    };
    // 500 allowed from Joke on, 501 not
    assert_eq!(put(id, "x".repeat(500)).await.status, 200);
    assert_eq!(put(id, "x".repeat(501)).await.status, 422);
    assert_eq!(put(id, "  ".into()).await.status, 422);
    // moved back to Observation: keeps long text, may shrink, may not grow
    assert_eq!(mv(&c, id, "observation", None).await, 200);
    assert_eq!(put(id, "x".repeat(400)).await.status, 200);
    assert_eq!(put(id, "x".repeat(450)).await.status, 422);
    assert_eq!(put(id, "x".repeat(255)).await.status, 200);
    assert_eq!(put(id, "x".repeat(256)).await.status, 422);
    assert_eq!(put(9999, "x".into()).await.status, 404);
}

#[tokio::test]
async fn version_upserts_once_per_day() {
    let app = TestApp::new();
    let c = app.owner();
    let id = add(&c, "joke", "one two three").await;
    for text in ["one two", "one"] {
        let r = c
            .api(
                Method::PUT,
                &format!("/api/standup/stickies/{id}/text"),
                Some(json!({ "text": text })),
            )
            .await;
        assert_eq!(r.status, 200);
    }
    let (n, text, wc, st): (i64, String, i64, String) = app.db().with(|c| {
        c.query_row(
            "SELECT count(*), v.text, v.word_count, s.text FROM sticky_versions v
             JOIN stickies s ON s.id = v.sticky_id WHERE v.sticky_id = ?1 AND v.day = ?2",
            (id, time::today()),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    });
    assert_eq!((n, text.as_str(), wc, st.as_str()), (1, "one", 1, "one"));
}

#[tokio::test]
async fn archive_hides_everywhere() {
    let app = TestApp::new();
    let c = app.owner();
    let id = add(&c, "joke", "Secret zebra joke").await;
    assert!(c.get("/standup/ideas").await.body.contains("Secret zebra"));
    assert!(c.get("/standup/board").await.body.contains("Secret zebra"));
    let r = c
        .api(
            Method::POST,
            &format!("/api/standup/stickies/{id}/archive"),
            None,
        )
        .await;
    assert_eq!(r.status, 200);
    assert!(!c.get("/standup/ideas").await.body.contains("Secret zebra"));
    assert!(!c.get("/standup/board").await.body.contains("Secret zebra"));
    assert_eq!(
        c.get(&format!("/standup/stickies/{id}/modal")).await.status,
        404
    );
}

/// The ideas form has a visible Add button beside the entry box.
fn ideas_has_add_button(html: &str) -> bool {
    html.contains("id=\"idea-form\"")
        && html.contains("type=\"submit\"")
        && html.contains(">Add</button>")
}

#[tokio::test]
async fn pages_and_modal_render() {
    let app = TestApp::new();
    let c = app.owner();
    let obs = add(&c, "observation", "Mugs <b>").await;
    let joke = add(&c, "joke", "So the other day").await;
    app.db().with(|c| {
        c.execute(
            "UPDATE stickies SET day = '2020-01-02' WHERE id = ?1",
            [obs],
        )
        .unwrap()
    });
    let ideas = c.get("/standup/ideas").await;
    assert_eq!(ideas.status, 200);
    let body = ideas.body;
    assert!(body.contains("1 of 100") || body.contains(">1</span> of 100"));
    assert!(body.contains("Earlier walls") && body.contains("day=2020-01-02"));
    let old = c.get("/standup/ideas?day=2020-01-02").await.body;
    assert!(old.contains("Mugs") && !old.contains("Mugs <b>"));
    let m = c.get(&format!("/standup/stickies/{joke}/modal")).await;
    assert!(m.body.contains("cut-words"));
    // a joke that is not Tightened yet offers the move; one that is does not
    assert!(m.body.contains("Close and move to Tightened"));
    assert!(ideas_has_add_button(&body));
    assert_eq!(mv(&c, joke, "tightened", None).await, 200);
    let m = c.get(&format!("/standup/stickies/{joke}/modal")).await;
    assert!(m.body.contains("cut-words") && !m.body.contains("Close and move to Tightened"));
    let m = c.get(&format!("/standup/stickies/{obs}/modal")).await;
    assert!(m.body.contains("plain-text"));
    assert_eq!(c.get("/standup/stickies/9999/modal").await.status, 404);
}

#[tokio::test]
async fn every_route_requires_the_owner() {
    use comedy_is_art::core::auth::GuestKind;
    let app = TestApp::new();
    let id = add(&app.owner(), "joke", "x").await;
    let pages = ["/standup/ideas", "/standup/board"];
    let modal = format!("/standup/stickies/{id}/modal");
    let apis = [
        (Method::POST, "/api/standup/stickies".to_string()),
        (Method::POST, format!("/api/standup/stickies/{id}/move")),
        (Method::POST, format!("/api/standup/stickies/{id}/archive")),
        (Method::PUT, format!("/api/standup/stickies/{id}/text")),
    ];
    let body = || Some(json!({"kind": "joke", "text": "x", "col": "joke"}));
    for who in [app.anon(), app.guest(GuestKind::Cowriter, None, &[])] {
        for p in pages.iter().map(|p| p.to_string()).chain([modal.clone()]) {
            assert!(who.get(&p).await.is_denied(), "{p}");
        }
        for (m, p) in &apis {
            let r = who.api(m.clone(), p, body()).await;
            assert!(r.status == 401 || r.status == 403, "{p}: {}", r.status);
        }
    }
    assert_eq!(col_ids(&app, "joke"), vec![id]);
}
