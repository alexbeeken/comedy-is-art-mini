//! Scripts board: ordering, stage moves, badges, portfolio rule, archive, auth.

use axum::http::{Method, StatusCode};
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::TestApp;
use serde_json::json;

fn scalar<T: rusqlite::types::FromSql>(app: &TestApp, sql: &str, id: i64) -> T {
    app.db()
        .with(|c| c.query_row(sql, [id], |r| r.get(0)).unwrap())
}

async fn mv(app: &TestApp, id: i64, stage: &str, before: Option<i64>) -> StatusCode {
    app.owner()
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/move"),
            Some(json!({ "stage": stage, "before_id": before })),
        )
        .await
        .status
}

#[tokio::test]
async fn board_renders_columns_in_order() {
    let app = TestApp::new();
    let a = app.add_script("Alpha", "first", "");
    let b = app.add_script("Bravo", "first", "");
    app.add_script("Charlie", "middle", "");
    app.add_script("Delta", "final", "");
    let r = app.owner().get("/sketch/scripts").await;
    assert_eq!(r.status, 200);
    for s in [
        "First draft",
        "Middle draft",
        "Finalized",
        "Alpha",
        "Delta",
        "Memorize",
    ] {
        assert!(r.body.contains(s), "missing {s}");
    }
    assert!(r.body.find("Alpha").unwrap() < r.body.find("Bravo").unwrap());
    assert!(r.body.find("Bravo").unwrap() < r.body.find("Charlie").unwrap());
    assert!(r.body.find("Charlie").unwrap() < r.body.find("Delta").unwrap());

    // Explicit positions beat insertion order.
    app.db().with(|c| {
        c.execute("UPDATE scripts SET position = -5 WHERE id = ?1", [b])
            .unwrap()
    });
    let r = app.owner().get("/sketch/scripts").await;
    assert!(r.body.find("Bravo").unwrap() < r.body.find("Alpha").unwrap());
    let _ = a;
}

#[tokio::test]
async fn badge_counts_days_and_singular() {
    let app = TestApp::new();
    let one = app.add_script("One day", "first", "");
    let two = app.add_script("Two days", "first", "");
    app.db().with(|c| {
        for (id, day) in [
            (one, "2026-11-01"),
            (two, "2026-11-01"),
            (two, "2026-11-02"),
        ] {
            c.execute(
                "INSERT INTO script_days (script_id, day) VALUES (?1, ?2)",
                (id, day),
            )
            .unwrap();
        }
    });
    let r = app.owner().get(&format!("/api/scripts/{one}/card")).await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains(">1 day<"), "{}", r.body);
    let r = app.owner().get(&format!("/api/scripts/{two}/card")).await;
    assert!(r.body.contains(">2 days<"));
    assert!(r.body.contains("started "));
}

#[tokio::test]
async fn create_validates_and_sets_today() {
    let app = TestApp::new();
    let r = app
        .owner()
        .api(
            Method::POST,
            "/api/scripts",
            Some(json!({ "title": "New one" })),
        )
        .await;
    assert_eq!(r.status, 200);
    let id = r.json()["id"].as_i64().unwrap();
    let day: String = scalar(
        &app,
        "SELECT first_draft_day FROM scripts WHERE id = ?1",
        id,
    );
    assert_eq!(day, comedy_is_art::core::time::today());
    let stage: String = scalar(&app, "SELECT stage FROM scripts WHERE id = ?1", id);
    assert_eq!(stage, "first");
    let logged: i64 = scalar(
        &app,
        "SELECT count(*) FROM activity WHERE kind = 'script_started' AND ref_id = ?1",
        id,
    );
    assert_eq!(logged, 1);

    for title in ["   ".to_string(), "x".repeat(256)] {
        let r = app
            .owner()
            .api(
                Method::POST,
                "/api/scripts",
                Some(json!({ "title": title })),
            )
            .await;
        assert_eq!(r.status, 422);
    }
    let ok = app
        .owner()
        .api(
            Method::POST,
            "/api/scripts",
            Some(json!({ "title": "x".repeat(255) })),
        )
        .await;
    assert_eq!(ok.status, 200);
}

#[tokio::test]
async fn moves_set_and_clear_finalized_day() {
    let app = TestApp::new();
    let id = app.add_script("Mover", "first", "");
    assert_eq!(mv(&app, id, "middle", None).await, 200);
    let f: Option<String> = scalar(&app, "SELECT finalized_day FROM scripts WHERE id = ?1", id);
    assert_eq!(f, None);

    let r = app
        .owner()
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/move"),
            Some(json!({ "stage": "final" })),
        )
        .await;
    assert_eq!(r.status, 200);
    let f: Option<String> = scalar(&app, "SELECT finalized_day FROM scripts WHERE id = ?1", id);
    assert_eq!(f, Some(comedy_is_art::core::time::today()));
    let logged: i64 = scalar(
        &app,
        "SELECT count(*) FROM activity WHERE kind = 'script_finalized' AND ref_id = ?1",
        id,
    );
    assert_eq!(logged, 1);

    // Moving within final keeps the date.
    app.db().with(|c| {
        c.execute(
            "UPDATE scripts SET finalized_day = '2026-01-02' WHERE id = ?1",
            [id],
        )
        .unwrap()
    });
    assert_eq!(mv(&app, id, "final", None).await, 200);
    let f: Option<String> = scalar(&app, "SELECT finalized_day FROM scripts WHERE id = ?1", id);
    assert_eq!(f.as_deref(), Some("2026-01-02"));

    assert_eq!(mv(&app, id, "first", None).await, 200);
    let f: Option<String> = scalar(&app, "SELECT finalized_day FROM scripts WHERE id = ?1", id);
    assert_eq!(f, None);

    assert_eq!(mv(&app, id, "nope", None).await, 422);
    assert_eq!(mv(&app, 9999, "first", None).await, 404);
}

#[tokio::test]
async fn move_honours_before_id() {
    let app = TestApp::new();
    let a = app.add_script("Alpha", "first", "");
    let b = app.add_script("Bravo", "first", "");
    let c = app.add_script("Charlie", "middle", "");
    app.db().with(|conn| {
        conn.execute("UPDATE scripts SET position = id", [])
            .unwrap();
    });
    assert_eq!(mv(&app, c, "first", Some(b)).await, 200);
    let ids: Vec<i64> = app.db().with(|conn| {
        let mut s = conn
            .prepare("SELECT id FROM scripts WHERE stage = 'first' ORDER BY position, id")
            .unwrap();
        s.query_map([], |r| r.get(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect()
    });
    assert_eq!(ids, vec![a, c, b]);
    assert_eq!(mv(&app, c, "first", Some(a)).await, 200);
    let first: i64 = app.db().with(|conn| {
        conn.query_row(
            "SELECT id FROM scripts WHERE stage = 'first' ORDER BY position, id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(first, c);
}

#[tokio::test]
async fn portfolio_only_for_final() {
    let app = TestApp::new();
    let draft = app.add_script("Draft", "middle", "");
    let fin = app.add_script("Final", "final", "");
    let post = |id: i64, on: bool| {
        let c = app.owner();
        async move {
            c.api(
                Method::POST,
                &format!("/api/scripts/{id}/portfolio"),
                Some(json!({ "on": on })),
            )
            .await
        }
    };
    assert_eq!(post(draft, true).await.status, 409);
    assert_eq!(post(fin, true).await.status, 200);
    let p: i64 = scalar(&app, "SELECT in_portfolio FROM scripts WHERE id = ?1", fin);
    assert_eq!(p, 1);
    let r = app.owner().get(&format!("/api/scripts/{fin}/card")).await;
    assert!(r.body.contains("checked"));
    assert_eq!(post(fin, false).await.status, 200);
    assert_eq!(post(fin, true).await.status, 200);
    // Leaving final drops it from the portfolio.
    assert_eq!(mv(&app, fin, "middle", None).await, 200);
    let p: i64 = scalar(&app, "SELECT in_portfolio FROM scripts WHERE id = ?1", fin);
    assert_eq!(p, 0);
    assert_eq!(post(9999, true).await.status, 404);
}

#[tokio::test]
async fn archive_hides_script() {
    let app = TestApp::new();
    let id = app.add_script("Gone soon", "first", "");
    let r = app
        .owner()
        .api(Method::POST, &format!("/api/scripts/{id}/archive"), None)
        .await;
    assert_eq!(r.status, 200);
    let page = app.owner().get("/sketch/scripts").await;
    assert!(!page.body.contains("Gone soon"));
    assert_eq!(
        app.owner()
            .get(&format!("/api/scripts/{id}/card"))
            .await
            .status,
        404
    );
    let again = app
        .owner()
        .api(Method::POST, &format!("/api/scripts/{id}/archive"), None)
        .await;
    assert_eq!(again.status, 404);
}

#[tokio::test]
async fn routes_reject_anon_and_guests() {
    let app = TestApp::new();
    let id = app.add_script("Secret", "final", "");
    let page = "/sketch/scripts";
    assert_eq!(app.anon().get(page).await.location(), Some("/signin"));
    let guest = app.guest(GuestKind::Cowriter, None, &[id]);
    assert!(guest.get(page).await.is_denied());

    let api = [
        (
            Method::POST,
            "/api/scripts".to_string(),
            Some(json!({"title": "t"})),
        ),
        (
            Method::POST,
            format!("/api/scripts/{id}/move"),
            Some(json!({"stage": "first"})),
        ),
        (
            Method::POST,
            format!("/api/scripts/{id}/portfolio"),
            Some(json!({"on": true})),
        ),
        (Method::POST, format!("/api/scripts/{id}/archive"), None),
        (Method::GET, format!("/api/scripts/{id}/card"), None),
    ];
    for (m, path, body) in api {
        let r = app.anon().api(m.clone(), &path, body.clone()).await;
        assert_eq!(r.status, 401, "anon {path}");
        let r = guest.api(m, &path, body).await;
        assert_eq!(r.status, 403, "guest {path}");
    }
    let stage: String = scalar(&app, "SELECT stage FROM scripts WHERE id = ?1", id);
    assert_eq!(stage, "final");
}
