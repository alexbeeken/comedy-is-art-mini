//! Notes: CRUD, limits, day grouping, filters, search, tag cleanup, auth.

use axum::http::{Method, StatusCode};
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::{Client, TestApp};
use comedy_is_art::core::time;
use serde_json::{json, Value};

async fn add(c: &Client, body: Value) -> i64 {
    let r = c.api(Method::POST, "/api/notes", Some(body)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    r.json()["id"].as_i64().unwrap()
}

fn count(app: &TestApp, sql: &str) -> i64 {
    app.db()
        .with(|c| c.query_row(sql, [], |r| r.get(0)).unwrap())
}

#[tokio::test]
async fn crud_and_activity() {
    let app = TestApp::new();
    let c = app.owner();
    let id = add(
        &c,
        json!({"body": "first joke idea", "title": "  Dogs ", "tags": ["#Pets", "pets", "work"]}),
    )
    .await;
    assert_eq!(count(&app, "SELECT count(*) FROM tags"), 2);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM activity WHERE kind = 'note_added'"
        ),
        1
    );
    let (title, day): (String, String) = app.db().with(|c| {
        c.query_row("SELECT title, day FROM notes WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
    });
    assert_eq!(title, "Dogs");
    assert_eq!(day, time::today());

    let r = c
        .api(
            Method::PATCH,
            &format!("/api/notes/{id}"),
            Some(json!({"body": "changed", "title": null})),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let (body, title): (String, Option<String>) = app.db().with(|c| {
        c.query_row("SELECT body, title FROM notes WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
    });
    assert_eq!(body, "changed");
    assert_eq!(title, None);

    let r = c
        .api(Method::DELETE, &format!("/api/notes/{id}"), None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(count(&app, "SELECT count(*) FROM notes"), 0);
    let r = c
        .api(Method::DELETE, &format!("/api/notes/{id}"), None)
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = c
        .api(Method::PATCH, "/api/notes/9999", Some(json!({"body": "x"})))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn limits() {
    let app = TestApp::new();
    let c = app.owner();
    let post = |v: Value| c.api(Method::POST, "/api/notes", Some(v));
    assert_eq!(
        post(json!({"body": "a".repeat(20_000)})).await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        post(json!({"body": "a".repeat(20_001)})).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        post(json!({"body": "   "})).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        post(json!({"body": "x", "title": "t".repeat(256)}))
            .await
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        post(json!({"body": "x", "title": "t".repeat(255)}))
            .await
            .status,
        StatusCode::CREATED
    );
    assert_eq!(
        post(json!({"body": "x", "tags": ["t".repeat(61)]}))
            .await
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        post(json!({"body": "x", "tags": ["t".repeat(60)]}))
            .await
            .status,
        StatusCode::CREATED
    );
    assert_eq!(
        post(json!({"body": "x", "folder_id": 77})).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let r = c
        .api(
            Method::POST,
            "/api/notes/folders",
            Some(json!({"name": "n".repeat(256)})),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = c
        .api(
            Method::POST,
            "/api/notes/folders",
            Some(json!({"name": " "})),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn day_grouping() {
    let app = TestApp::new();
    let c = app.owner();
    add(&c, json!({"body": "today one"})).await;
    add(&c, json!({"body": "today two"})).await;
    let old = add(&c, json!({"body": "old note"})).await;
    app.db().with(|c| {
        c.execute("UPDATE notes SET day = '2026-01-05' WHERE id = ?1", [old])
            .unwrap()
    });

    let html = c.get("/notes").await;
    assert_eq!(html.status, StatusCode::OK);
    let b = &html.body;
    assert!(b.contains("2 notes"), "{b}");
    assert!(b.contains("01-05-26 · 1 note<"), "{b}");
    let today_label = format!("{} · 2 notes", time::fmt_day(&time::today()));
    let t = b.find(&today_label).unwrap();
    let o = b.find("01-05-26").unwrap();
    assert!(t < o, "newest day first");
    // Today's group is open, the old one closed.
    assert!(b[..t]
        .rfind("<details class=\"day\" open>")
        .is_some_and(|p| t - p < 60));
    assert!(b[..o]
        .rfind("<details class=\"day\">")
        .is_some_and(|p| o - p < 60));
}

#[tokio::test]
async fn folder_and_tag_filters() {
    let app = TestApp::new();
    let c = app.owner();
    let r = c
        .api(
            Method::POST,
            "/api/notes/folders",
            Some(json!({"name": "Bits"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let f = r.json()["id"].as_i64().unwrap();
    add(
        &c,
        json!({"body": "in folder alpha", "folder_id": f, "tags": ["red"]}),
    )
    .await;
    add(&c, json!({"body": "loose beta", "tags": ["red", "blue"]})).await;
    add(&c, json!({"body": "plain gamma"})).await;

    let b = c.get(&format!("/notes?folder={f}")).await.body;
    assert!(b.contains("alpha") && !b.contains("beta") && !b.contains("gamma"));
    let b = c.get("/notes?tag=red").await.body;
    assert!(b.contains("alpha") && b.contains("beta") && !b.contains("gamma"));
    let b = c.get("/notes?tag=blue").await.body;
    assert!(!b.contains("alpha") && b.contains("beta"));
    let b = c.get(&format!("/notes?folder={f}&tag=blue")).await.body;
    assert!(!b.contains("alpha") && !b.contains("beta"));
    // Empty parameters from the search form mean no filter.
    let b = c.get("/notes?q=&folder=&tag=").await.body;
    assert!(b.contains("alpha") && b.contains("gamma"));

    // Deleting the folder keeps the note.
    let r = c
        .api(Method::DELETE, &format!("/api/notes/folders/{f}"), None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(c.get("/notes").await.body.contains("alpha"));
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM notes WHERE folder_id IS NOT NULL"
        ),
        0
    );
}

#[tokio::test]
async fn folder_rename_and_cycles() {
    let app = TestApp::new();
    let c = app.owner();
    let a = c
        .api(
            Method::POST,
            "/api/notes/folders",
            Some(json!({"name": "A"})),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    let b = c
        .api(
            Method::POST,
            "/api/notes/folders",
            Some(json!({"name": "B", "parent_id": a})),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    let r = c
        .api(
            Method::PATCH,
            &format!("/api/notes/folders/{a}"),
            Some(json!({"name": "Renamed"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = c
        .api(
            Method::PATCH,
            &format!("/api/notes/folders/{a}"),
            Some(json!({"parent_id": b})),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = c
        .api(
            Method::PATCH,
            "/api/notes/folders/999",
            Some(json!({"name": "x"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(c.get("/notes").await.body.contains("Renamed / B"));
}

#[tokio::test]
async fn search_tracks_edits_and_deletes() {
    let app = TestApp::new();
    let c = app.owner();
    let id = add(
        &c,
        json!({"body": "the pelican walked in", "title": "Birds"}),
    )
    .await;
    add(&c, json!({"body": "unrelated words"})).await;

    let b = c.get("/notes?q=pelican").await.body;
    assert!(b.contains("pelican walked") && !b.contains("unrelated"));
    assert!(b.contains("<details class=\"day\" open>"));
    assert!(
        c.get("/notes?q=birds")
            .await
            .body
            .contains("pelican walked"),
        "title is indexed"
    );
    assert!(
        c.get("/notes?q=peli").await.body.contains("pelican walked"),
        "prefix match"
    );

    c.api(
        Method::PATCH,
        &format!("/api/notes/{id}"),
        Some(json!({"body": "the heron walked in"})),
    )
    .await;
    assert!(c
        .get("/notes?q=pelican")
        .await
        .body
        .contains("No notes match"));
    assert!(c.get("/notes?q=heron").await.body.contains("heron walked"));

    c.api(Method::DELETE, &format!("/api/notes/{id}"), None)
        .await;
    assert!(c
        .get("/notes?q=heron")
        .await
        .body
        .contains("No notes match"));
    // Odd input must not break the query.
    for q in ["\"", "a OR", "(", "*", "x\"y", "--"] {
        let enc: String = q.bytes().map(|b| format!("%{b:02X}")).collect();
        assert_eq!(
            c.get(&format!("/notes?q={enc}")).await.status,
            StatusCode::OK,
            "{q}"
        );
    }
}

#[tokio::test]
async fn tag_cleanup() {
    let app = TestApp::new();
    let c = app.owner();
    let a = add(&c, json!({"body": "one", "tags": ["x", "y"]})).await;
    let b = add(&c, json!({"body": "two", "tags": ["y"]})).await;
    assert_eq!(count(&app, "SELECT count(*) FROM tags"), 2);
    c.api(
        Method::PATCH,
        &format!("/api/notes/{a}"),
        Some(json!({"tags": ["y"]})),
    )
    .await;
    assert_eq!(count(&app, "SELECT count(*) FROM tags WHERE name = 'x'"), 0);
    c.api(Method::DELETE, &format!("/api/notes/{a}"), None)
        .await;
    assert_eq!(count(&app, "SELECT count(*) FROM tags"), 1);
    c.api(Method::DELETE, &format!("/api/notes/{b}"), None)
        .await;
    assert_eq!(count(&app, "SELECT count(*) FROM tags"), 0);
}

#[tokio::test]
async fn auth_required() {
    let app = TestApp::new();
    let id = add(&app.owner(), json!({"body": "secret"})).await;
    let guest = app.guest(GuestKind::Cowriter, None, &[]);
    for c in [app.anon(), guest] {
        assert!(c.get("/notes").await.is_denied());
        let calls = [
            (
                Method::POST,
                "/api/notes".to_string(),
                Some(json!({"body": "x"})),
            ),
            (
                Method::PATCH,
                format!("/api/notes/{id}"),
                Some(json!({"body": "x"})),
            ),
            (Method::DELETE, format!("/api/notes/{id}"), None),
            (
                Method::POST,
                "/api/notes/folders".to_string(),
                Some(json!({"name": "x"})),
            ),
            (
                Method::PATCH,
                "/api/notes/folders/1".to_string(),
                Some(json!({"name": "x"})),
            ),
            (Method::DELETE, "/api/notes/folders/1".to_string(), None),
        ];
        for (m, p, b) in calls {
            assert!(c.api(m.clone(), &p, b).await.is_denied(), "{m} {p}");
        }
    }
    assert_eq!(count(&app, "SELECT count(*) FROM notes"), 1);
}
