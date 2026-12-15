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
        post(json!({"kind": "joke", "text": "x".repeat(1001)}))
            .await
            .status,
        422
    );
    assert_eq!(
        post(json!({"kind": "observation", "text": "x".repeat(1001)}))
            .await
            .status,
        422
    );
    assert_eq!(
        post(json!({"kind": "observation", "text": "x".repeat(1000)}))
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
    // 1,000 allowed in every column, 1,001 not
    assert_eq!(put(id, "x".repeat(1000)).await.status, 200);
    assert_eq!(put(id, "x".repeat(1001)).await.status, 422);
    assert_eq!(put(id, "  ".into()).await.status, 422);
    assert_eq!(mv(&c, id, "observation", None).await, 200);
    assert_eq!(put(id, "x".repeat(1000)).await.status, 200);
    assert_eq!(put(id, "x".repeat(1001)).await.status, 422);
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
    assert!(c.get("/ideas").await.body.contains("Secret zebra"));
    assert!(c.get("/standup/board").await.body.contains("Secret zebra"));
    let r = c
        .api(
            Method::POST,
            &format!("/api/standup/stickies/{id}/archive"),
            None,
        )
        .await;
    assert_eq!(r.status, 200);
    assert!(!c.get("/ideas").await.body.contains("Secret zebra"));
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
    let ideas = c.get("/ideas").await;
    assert_eq!(ideas.status, 200);
    let body = ideas.body;
    assert!(body.contains("1 of 100") || body.contains(">1</span> of 100"));
    assert!(body.contains("Earlier walls") && body.contains("day=2020-01-02"));
    let old = c.get("/ideas?day=2020-01-02").await.body;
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
    let pages = ["/ideas", "/standup/board"];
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

#[tokio::test]
async fn ideas_wall_takes_all_three_types() {
    let app = TestApp::new();
    let c = app.owner();
    add(&c, "observation", "wall obs").await;
    add(&c, "joke", "wall joke").await;
    let p = c
        .api(
            Method::POST,
            "/api/sketch/notes",
            Some(json!({"text": "wall pitch"})),
        )
        .await;
    assert_eq!(p.status, 200);
    let pid = p.json()["id"].as_i64().unwrap();
    // an archived pitch stays off the wall and out of the count
    let gone = c
        .api(
            Method::POST,
            "/api/sketch/notes",
            Some(json!({"text": "gone pitch"})),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    c.api(Method::POST, &format!("/api/scripts/{gone}/archive"), None)
        .await;
    // an older pitch shows up under Earlier walls
    app.db().with(|c| {
        c.execute(
            "INSERT INTO scripts (title, body, stage, is_note, first_draft_day, pitch_day, created_at, updated_at)
             VALUES ('', 'old pitch', 'first', 1, '2020-01-02', '2020-01-02', '2020-01-02T10:00:00Z', '2020-01-02T10:00:00Z')",
            [],
        )
        .unwrap()
    });
    let wall = c.get("/ideas").await;
    assert_eq!(wall.status, 200);
    let body = wall.body;
    for t in ["wall obs", "wall joke", "wall pitch"] {
        assert!(body.contains(t), "{t}");
    }
    assert!(!body.contains("gone pitch") && !body.contains("old pitch"));
    assert!(body.contains(">3</span> of 100"));
    assert!(body.contains("data-variant=\"pitch\"") && body.contains("Pitch · "));
    assert!(body.contains("data-kind=\"pitch\""));
    assert!(body.contains("day=2020-01-02"));
    let old = c.get("/ideas?day=2020-01-02").await.body;
    assert!(old.contains("old pitch") && old.contains(">1</span> of 100"));
    // the pitch is a note on the sketch board, in Ideas, and its sticky links there
    assert!(body.contains("href=\"/sketch/board\""));
    let board = c.get("/sketch/board").await.body;
    assert!(board.contains("wall pitch"));
    let col: String = app.db().with(|c| {
        c.query_row("SELECT col FROM scripts WHERE id = ?1", [pid], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(col, "ideas");
    // still on its day's wall once it has moved on to Legs, under its title
    c.api(
        Method::POST,
        &format!("/api/scripts/{pid}/move"),
        Some(json!({"col": "legs"})),
    )
    .await;
    assert!(c.get("/ideas").await.body.contains("wall pitch"));
    // and the stand-up stickies are on the stand-up board
    let sb = c.get("/standup/board").await.body;
    assert!(sb.contains("wall obs") && sb.contains("wall joke") && !sb.contains("wall pitch"));
}

#[tokio::test]
async fn notes_may_run_to_1000_on_the_wall() {
    let app = TestApp::new();
    let c = app.owner();
    let long = "a".repeat(1000);
    for (kind, ok) in [("joke", 200), ("observation", 200)] {
        let r = c
            .api(
                Method::POST,
                "/api/standup/stickies",
                Some(json!({"kind": kind, "text": long})),
            )
            .await;
        assert_eq!(r.status, ok, "{kind}");
    }
}

#[tokio::test]
async fn old_ideas_url_redirects_and_leaves_the_mode() {
    let app = TestApp::new();
    let c = app.owner();
    let r = c.get("/standup/ideas").await;
    assert!(r.redirects_to("/ideas"));
    let r = c.get("/standup/ideas?day=2020-01-02").await;
    assert!(r.redirects_to("/ideas?day=2020-01-02"));
    assert!(c.get("/ideas").await.header("set-cookie").is_none());
    assert!(app.anon().get("/ideas").await.redirects_to("/signin"));
    assert!(app
        .anon()
        .get("/standup/ideas")
        .await
        .redirects_to("/signin"));
    let home = c.get("/").await.body;
    assert!(home.contains("href=\"/ideas\""));
}

async fn save(c: &Client, id: i64, text: &str) -> serde_json::Value {
    let r = c
        .api(
            Method::PUT,
            &format!("/api/standup/stickies/{id}/text"),
            Some(json!({ "text": text })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

#[tokio::test]
async fn changing_a_stickys_text_moves_it_to_the_top_of_its_column() {
    let app = TestApp::new();
    let c = app.owner();
    let a = add(&c, "joke", "first joke").await;
    let b = add(&c, "joke", "second joke").await;
    let d = add(&c, "joke", "third joke").await;
    let other = add(&c, "observation", "an observation").await;
    assert_eq!(col_ids(&app, "joke"), vec![a, b, d]);

    // The last one, edited, goes to the top.
    assert_eq!(save(&c, d, "third joke, tighter").await["moved"], true);
    assert_eq!(col_ids(&app, "joke"), vec![d, a, b]);
    // Saving the same text again (autosave) and editing the one already on top move nothing.
    assert_eq!(save(&c, d, "third joke, tighter").await["moved"], false);
    assert_eq!(save(&c, d, "third joke, tightest").await["moved"], false);
    assert_eq!(col_ids(&app, "joke"), vec![d, a, b]);
    // Another column is left alone, and a lone sticky has nowhere to go.
    assert_eq!(col_ids(&app, "observation"), vec![other]);
    save(&c, other, "an observation, reworded").await;
    assert_eq!(col_ids(&app, "observation"), vec![other]);

    assert_eq!(save(&c, b, "second joke, reworked").await["moved"], true);
    assert_eq!(col_ids(&app, "joke"), vec![b, d, a]);
    // A star is not an edit: it moves nothing.
    c.api(
        Method::POST,
        &format!("/api/standup/stickies/{a}/star"),
        Some(json!({ "on": true })),
    )
    .await;
    assert_eq!(col_ids(&app, "joke"), vec![b, d, a]);
}

#[tokio::test]
async fn an_old_sticky_that_is_edited_shows_with_todays_in_the_bundles() {
    let app = TestApp::new();
    let c = app.owner();
    let mut ids = Vec::new();
    for i in 0..12 {
        ids.push(add(&c, "joke", &format!("old joke number {i}")).await);
    }
    // All written a while ago.
    app.db().with(|conn| {
        conn.execute("UPDATE stickies SET day = '2026-01-15'", [])
            .unwrap()
    });
    let old = ids[5];
    let board = c.get("/standup/board?group=bundles").await.body;
    assert!(board.contains("class=\"bundle\""));
    assert!(!board.contains("old joke number 5"), "inside a pile");

    assert_eq!(
        save(&c, old, "old joke number 5, refined").await["moved"],
        true
    );
    let board = c.get("/standup/board?group=bundles").await.body;
    assert!(
        board.contains("old joke number 5, refined"),
        "shown with today's"
    );
    assert!(!board.contains("old joke number 4"), "the rest stay piled");
    // The day it was written does not change: the wall and the calendar keep it.
    let (day, edited): (String, Option<String>) = app.db().with(|conn| {
        conn.query_row(
            "SELECT day, edited_day FROM stickies WHERE id = ?1",
            [old],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    });
    assert_eq!(day, "2026-01-15");
    assert_eq!(edited, Some(time::today()));
}
