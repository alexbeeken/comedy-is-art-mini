//! Stand-up sets: CRUD, ordering, eligibility, totals, auth.

use axum::http::Method;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::{Client, TestApp};
use comedy_is_art::core::time;
use serde_json::{json, Value};

fn sticky(app: &TestApp, kind: &str, col: &str, text: &str, archived: bool) -> i64 {
    app.db().with(|c| {
        let now = time::now_utc();
        let arch = archived.then(|| now.clone());
        c.execute(
            "INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at, archived_at)
             VALUES (?1, ?2, ?3, 1, ?4, ?5, ?5, ?6)",
            rusqlite::params![kind, col, text, time::today(), now, arch],
        )
        .unwrap();
        c.last_insert_rowid()
    })
}

async fn call(c: &Client, m: Method, path: &str, body: Option<Value>) -> (u16, Value) {
    let r = c.api(m, path, body).await;
    let s = r.status.as_u16();
    let j = if s == 200 { r.json() } else { Value::Null };
    (s, j)
}

async fn new_set(c: &Client, name: &str) -> i64 {
    let (s, j) = call(c, Method::POST, "/api/sets", Some(json!({"name": name}))).await;
    assert_eq!(s, 200);
    j["id"].as_i64().unwrap()
}

async fn add(c: &Client, set: i64, sticky: i64) -> u16 {
    call(
        c,
        Method::POST,
        &format!("/api/sets/{set}/items"),
        Some(json!({"sticky_id": sticky})),
    )
    .await
    .0
}

fn words(n: usize) -> String {
    vec!["word"; n].join(" ")
}

#[tokio::test]
async fn crud() {
    let app = TestApp::new();
    let c = app.owner();
    let id = new_set(&c, "  Friday  ").await;
    let (_, j) = call(&c, Method::GET, "/api/sets", None).await;
    assert_eq!(j["sets"][0]["name"], "Friday");
    let put = format!("/api/sets/{id}");
    let (s, j) = call(&c, Method::PUT, &put, Some(json!({"name": "Sat"}))).await;
    assert_eq!((s, j["name"].as_str()), (200, Some("Sat")));
    let blank = Some(json!({"name": " "}));
    assert_eq!(call(&c, Method::POST, "/api/sets", blank).await.0, 422);
    let long = Some(json!({"name": "x".repeat(256)}));
    assert_eq!(call(&c, Method::POST, "/api/sets", long).await.0, 422);
    let empty = Some(json!({"name": ""}));
    assert_eq!(call(&c, Method::PUT, &put, empty).await.0, 422);
    let name = Some(json!({"name": "a"}));
    assert_eq!(call(&c, Method::PUT, "/api/sets/999", name).await.0, 404);
    assert_eq!(call(&c, Method::DELETE, &put, None).await.0, 200);
    assert_eq!(call(&c, Method::DELETE, &put, None).await.0, 404);
    let (_, j) = call(&c, Method::GET, "/api/sets", None).await;
    assert!(j["sets"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn eligibility() {
    let app = TestApp::new();
    let c = app.owner();
    let set = new_set(&c, "S").await;
    let tight = sticky(&app, "joke", "tightened", "a b", false);
    let done = sticky(&app, "joke", "done", "c d", false);
    let obs = sticky(&app, "observation", "observation", "o", false);
    let joke_col = sticky(&app, "joke", "joke", "j", false);
    let archived = sticky(&app, "joke", "tightened", "z", true);
    assert_eq!(add(&c, set, tight).await, 200);
    assert_eq!(add(&c, set, done).await, 200);
    assert_eq!(add(&c, set, tight).await, 409);
    for bad in [obs, joke_col, archived] {
        assert_eq!(add(&c, set, bad).await, 422);
    }
    assert_eq!(add(&c, set, 9999).await, 404);
    assert_eq!(add(&c, 9999, tight).await, 404);
    let (_, j) = call(&c, Method::GET, "/api/sets", None).await;
    let ids: Vec<i64> = j["jokes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, vec![tight, done]);
}

#[tokio::test]
async fn ordering_totals_and_backlog() {
    let app = TestApp::new();
    let c = app.owner();
    let set = new_set(&c, "S").await;
    let a = sticky(&app, "joke", "tightened", &words(100), false);
    let b = sticky(&app, "joke", "done", &words(50), false);
    let free = sticky(&app, "joke", "tightened", "loose", false);
    add(&c, set, a).await;
    add(&c, set, b).await;
    let (_, j) = call(&c, Method::GET, "/api/sets", None).await;
    let s = &j["sets"][0];
    assert_eq!(s["words"], 150);
    assert_eq!(s["seconds"], 60);
    assert_eq!(s["time"], "1:00");
    assert_eq!(s["items"][0]["seconds"], 40);
    assert_eq!(j["backlog"].as_array().unwrap().len(), 1);
    assert_eq!(j["backlog"][0]["id"], free);

    let path = format!("/api/sets/{set}/order");
    let (st, r) = call(&c, Method::PUT, &path, Some(json!({"ids": [b, a]}))).await;
    assert_eq!(st, 200);
    assert_eq!(r["items"][0]["id"], b);
    assert_eq!(
        call(&c, Method::PUT, &path, Some(json!({"ids": [b]})))
            .await
            .0,
        422
    );
    assert_eq!(
        call(&c, Method::PUT, &path, Some(json!({"ids": [b, b]})))
            .await
            .0,
        422
    );

    let rm = format!("/api/sets/{set}/items/{b}");
    let (st, r) = call(&c, Method::DELETE, &rm, None).await;
    assert_eq!(st, 200);
    assert_eq!(r["items"].as_array().unwrap().len(), 1);
    assert_eq!(r["time"], "0:40");
    assert_eq!(call(&c, Method::DELETE, &rm, None).await.0, 404);

    // Archiving a joke drops it from the set totals.
    app.db()
        .with(|c| c.execute("UPDATE stickies SET archived_at = 'x' WHERE id = ?1", [a]))
        .unwrap();
    let (_, j) = call(&c, Method::GET, "/api/sets", None).await;
    assert_eq!(j["sets"][0]["words"], 0);
    assert_eq!(j["sets"][0]["time"], "0:00");
}

#[tokio::test]
async fn deleting_a_set_keeps_the_jokes() {
    let app = TestApp::new();
    let c = app.owner();
    let set = new_set(&c, "S").await;
    let a = sticky(&app, "joke", "tightened", "x", false);
    add(&c, set, a).await;
    call(&c, Method::DELETE, &format!("/api/sets/{set}"), None).await;
    let (_, j) = call(&c, Method::GET, "/api/sets", None).await;
    assert_eq!(j["backlog"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn auth() {
    let app = TestApp::new();
    let page = "/standup/sets";
    assert!(app.owner().get(page).await.status.is_success());
    assert!(app.anon().get(page).await.redirects_to("/signin"));
    let guest = app.guest(GuestKind::Cowriter, None, &[]);
    assert!(guest.get(page).await.redirects_to("/g"));
    let calls: [(Method, &str, Option<Value>); 7] = [
        (Method::GET, "/api/sets", None),
        (Method::POST, "/api/sets", Some(json!({"name": "x"}))),
        (Method::PUT, "/api/sets/1", Some(json!({"name": "x"}))),
        (Method::DELETE, "/api/sets/1", None),
        (
            Method::POST,
            "/api/sets/1/items",
            Some(json!({"sticky_id": 1})),
        ),
        (Method::DELETE, "/api/sets/1/items/1", None),
        (Method::PUT, "/api/sets/1/order", Some(json!({"ids": []}))),
    ];
    let tech = app.guest(GuestKind::Tech, None, &[]);
    for (m, p, b) in calls {
        assert_eq!(
            app.anon().api(m.clone(), p, b.clone()).await.status,
            401,
            "{p}"
        );
        assert_eq!(tech.api(m, p, b).await.status, 403, "{p}");
    }
}
