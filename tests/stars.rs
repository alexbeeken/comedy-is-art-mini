//! Starred stickies: the favourite mark on stand-up stickies and sketch cards, and the
//! "Starred" filter of the ideas wall and the two boards.

use axum::body::Body;
use axum::http::{header, Method, Request};
use comedy_is_art::core::testing::{Client, TestApp, TestResponse};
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

async fn star(c: &Client, path: &str, on: bool) -> u16 {
    c.api(Method::POST, path, Some(json!({ "on": on })))
        .await
        .status
        .as_u16()
}

fn starred(app: &TestApp, table: &str, id: i64) -> bool {
    app.db().with(|c| {
        c.query_row(
            &format!("SELECT starred FROM {table} WHERE id = ?1"),
            [id],
            |r| r.get(0),
        )
        .unwrap()
    })
}

/// A page fetched with the filter cookie a browser would send back.
async fn get_with(c: &Client, path: &str, cookie: &str) -> String {
    let req = Request::builder()
        .uri(path)
        .header(header::COOKIE, format!("cia_starred={cookie}"))
        .body(Body::empty())
        .unwrap();
    let r = c.request(req).await;
    assert_eq!(r.status, 200, "{path}");
    r.body
}

/// The HTML of one board column (from its `data-col` to the next column).
fn column<'a>(html: &'a str, col: &str) -> &'a str {
    let rest = &html[html.find(&format!("data-col=\"{col}\"")).unwrap()..];
    let end = rest[1..]
        .find("class=\"col\"")
        .map_or(rest.len(), |e| e + 1);
    &rest[..end]
}

/// The `cia_starred` cookie a response sets, if it sets one.
fn remembered(r: &TestResponse) -> Option<String> {
    r.headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("cia_starred="))
        .map(str::to_string)
}

fn count_label(col_html: &str) -> &str {
    let rest = &col_html[col_html.find("data-count").unwrap()..];
    let s = &rest[rest.find('>').unwrap() + 1..];
    s[..s.find('<').unwrap()].trim()
}

#[tokio::test]
async fn a_sticky_is_starred_and_keeps_its_star() {
    let app = TestApp::new();
    let c = app.owner();
    let id = add(&c, "joke", "Passwords").await;
    let url = format!("/api/standup/stickies/{id}/star");
    assert!(!starred(&app, "stickies", id));

    assert_eq!(star(&c, &url, true).await, 200);
    assert!(starred(&app, "stickies", id));
    // On the board, the wall and in its modal the star shows as set.
    let pressed = format!("data-star=\"{url}\" aria-pressed=\"true\"");
    for page in [
        "/standup/board".to_string(),
        "/ideas".to_string(),
        format!("/standup/stickies/{id}/modal"),
    ] {
        assert!(c.get(&page).await.body.contains(&pressed), "{page}");
    }

    // Moving, editing, archiving and restoring leave it alone.
    let mv = c
        .api(
            Method::POST,
            &format!("/api/standup/stickies/{id}/move"),
            Some(json!({"col": "tightened", "before_id": null})),
        )
        .await;
    assert_eq!(mv.status, 200);
    let put = c
        .api(
            Method::PUT,
            &format!("/api/standup/stickies/{id}/text"),
            Some(json!({"text": "Passwords, shorter"})),
        )
        .await;
    assert_eq!(put.status, 200);
    let arch = c
        .api(
            Method::POST,
            &format!("/api/standup/stickies/{id}/archive"),
            None,
        )
        .await;
    assert_eq!(arch.status, 200);
    assert!(starred(&app, "stickies", id));
    // An archived sticky is not on a board: its star cannot be changed there.
    assert_eq!(star(&c, &url, false).await, 404);
    let back = c
        .api(
            Method::POST,
            &format!("/api/archive/sticky/{id}/restore"),
            None,
        )
        .await;
    assert_eq!(back.status, 200);
    assert!(starred(&app, "stickies", id));

    assert_eq!(star(&c, &url, false).await, 200);
    assert!(!starred(&app, "stickies", id));
    assert_eq!(
        star(&c, "/api/standup/stickies/99999/star", true).await,
        404
    );
    let bad = c.api(Method::POST, &url, Some(json!({"on": "yes"}))).await;
    assert!(bad.status.is_client_error());
}

#[tokio::test]
async fn a_sketch_card_keeps_its_star_from_idea_to_script() {
    let app = TestApp::new();
    let c = app.owner();
    let id = app.add_note("Gym for ghosts\nA ghost lifts.");
    let url = format!("/api/scripts/{id}/star");
    let version: i64 = app.db().with(|c| {
        c.query_row("SELECT version FROM scripts WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    });
    assert_eq!(star(&c, &url, true).await, 200);
    assert!(starred(&app, "scripts", id));
    // A star is not an edit of the note.
    let after: i64 = app.db().with(|c| {
        c.query_row("SELECT version FROM scripts WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    });
    assert_eq!(version, after);

    let pressed = format!("data-star=\"{url}\" aria-pressed=\"true\"");
    assert!(c.get("/sketch/board").await.body.contains(&pressed));
    assert!(c
        .get(&format!("/sketch/notes/{id}/modal"))
        .await
        .body
        .contains(&pressed));
    // The pitch on the ideas wall is the same card.
    assert!(c.get("/ideas").await.body.contains(&pressed));

    let mv = c
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/move"),
            Some(json!({"col": "legs"})),
        )
        .await;
    assert_eq!(mv.status, 200);
    assert!(starred(&app, "scripts", id));
    assert!(c
        .get(&format!("/api/scripts/{id}/card"))
        .await
        .body
        .contains(&pressed));
    assert_eq!(star(&c, "/api/scripts/99999/star", true).await, 404);
}

#[tokio::test]
async fn the_board_filter_shows_only_starred_and_counts_the_rest() {
    let app = TestApp::new();
    let c = app.owner();
    let a = add(&c, "joke", "Alpha joke").await;
    let _b = add(&c, "joke", "Bravo joke").await;
    let d = add(&c, "joke", "Delta joke").await;
    add(&c, "observation", "Echo observation").await;
    star(&c, &format!("/api/standup/stickies/{a}/star"), true).await;
    star(&c, &format!("/api/standup/stickies/{d}/star"), true).await;

    let all = c.get("/standup/board").await;
    assert!(!all.body.contains("data-only-starred"));
    assert_eq!(count_label(column(&all.body, "joke")), "3");
    assert!(remembered(&all).is_none());
    // the filter is one star: an outline that turns the filter on, named for screen readers
    assert!(all
        .body
        .contains("href=\"/standup/board?show=starred\" aria-label=\"Show starred only\""));
    assert!(!all.body.contains(">All<") && !all.body.contains("★ Starred"));

    // Choosing Starred filters the page and is remembered for this view only.
    let r = c.get("/standup/board?show=starred").await;
    assert_eq!(r.status, 200);
    let cookie = remembered(&r).expect("the choice is remembered");
    assert!(cookie.starts_with("cia_starred=standup;"), "{cookie}");
    assert!(r.body.contains("data-only-starred"));
    assert!(r.body.contains(
        "href=\"/standup/board?show=all\" aria-label=\"Showing starred only. Show all\""
    ));
    assert!(r
        .body
        .contains("data-ui=\"star-filter\" data-ui-kind=\"shared\" data-state=\"on\""));
    let jokes = column(&r.body, "joke");
    assert_eq!(count_label(jokes), "2 of 3");
    assert!(jokes.contains("data-hidden=\"1\""));
    assert!(jokes.contains("Alpha joke") && jokes.contains("Delta joke"));
    assert!(!jokes.contains("Bravo joke"));
    let obs = column(&r.body, "observation");
    assert_eq!(count_label(obs), "0 of 1");
    assert!(!obs.contains("Echo observation"));

    // The cookie alone brings the filter back; other views are not filtered by it.
    let again = get_with(&c, "/standup/board", "standup").await;
    assert!(again.contains("data-only-starred") && !again.contains("Bravo joke"));
    let wall = get_with(&c, "/ideas", "standup").await;
    assert!(!wall.contains("data-only-starred") && wall.contains("Bravo joke"));

    // All switches it off again.
    let req = Request::builder()
        .uri("/standup/board?show=all")
        .header(header::COOKIE, "cia_starred=standup.sketch")
        .body(Body::empty())
        .unwrap();
    let off = c.request(req).await;
    assert!(remembered(&off).unwrap().starts_with("cia_starred=sketch;"));
    assert!(off.body.contains("Bravo joke"));
}

#[tokio::test]
async fn a_filtered_column_pages_through_its_starred_cards_only() {
    let app = TestApp::new();
    let c = app.owner();
    let mut want = Vec::new();
    for i in 0..70 {
        let id = add(&c, "joke", &format!("Joke {i}")).await;
        if i % 2 == 0 {
            star(&c, &format!("/api/standup/stickies/{id}/star"), true).await;
            want.push(id);
        }
    }
    let html = get_with(&c, "/standup/board?group=all", "standup").await;
    let jokes = column(&html, "joke");
    assert_eq!(count_label(jokes), "35 of 70");
    assert!(jokes.contains("data-unloaded=\"5\"") && jokes.contains("data-hidden=\"35\""));
    let i = jokes.find("data-more=\"").expect("a Show more button") + 11;
    let more = jokes[i..i + jokes[i..].find('"').unwrap()].replace("&#38;", "&");
    assert!(more.contains("starred=1"), "{more}");
    let rest = c.get(&more).await;
    assert_eq!(rest.status, 200);
    let seen = |html: &str| html.matches("class=\"sticky\"").count();
    assert_eq!(seen(jokes) + seen(&rest.body), want.len());
    assert!(!rest.body.contains("data-more"));
    assert!(!rest.body.contains("aria-pressed=\"false\""));
}

#[tokio::test]
async fn the_ideas_wall_and_the_sketch_board_filter_too() {
    let app = TestApp::new();
    let c = app.owner();
    let joke = add(&c, "joke", "Starred joke").await;
    add(&c, "observation", "Plain observation").await;
    let pitch = app.add_note("Starred pitch");
    app.add_note("Plain pitch");
    star(&c, &format!("/api/standup/stickies/{joke}/star"), true).await;
    star(&c, &format!("/api/scripts/{pitch}/star"), true).await;

    let wall = c.get("/ideas?show=starred").await;
    assert!(remembered(&wall).unwrap().starts_with("cia_starred=ideas;"));
    assert!(wall.body.contains("Starred joke") && !wall.body.contains("Plain observation"));
    // "n of 100" stays the day's true count: two stickies and two pitches.
    assert!(wall.body.contains(">4</span> of 100"), "the true count");
    assert!(wall.body.contains("Starred pitch") && !wall.body.contains("Plain pitch"));

    let board = c.get("/sketch/board?show=starred").await;
    assert!(remembered(&board)
        .unwrap()
        .starts_with("cia_starred=sketch;"));
    let ideas = column(&board.body, "ideas");
    assert_eq!(count_label(ideas), "1 of 2");
    assert!(ideas.contains("Starred pitch") && !ideas.contains("Plain pitch"));

    // Nothing starred: the wall says so.
    star(&c, &format!("/api/standup/stickies/{joke}/star"), false).await;
    star(&c, &format!("/api/scripts/{pitch}/star"), false).await;
    let empty = get_with(&c, "/ideas", "ideas").await;
    assert!(empty.contains("Nothing starred on this wall"));
}

#[tokio::test]
async fn stars_are_the_owners() {
    let app = TestApp::new();
    let id = add(&app.owner(), "joke", "Mine").await;
    let r = app
        .anon()
        .api(
            Method::POST,
            &format!("/api/standup/stickies/{id}/star"),
            Some(json!({"on": true})),
        )
        .await;
    assert!(r.is_denied());
    let r = app
        .anon()
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/star"),
            Some(json!({"on": true})),
        )
        .await;
    assert!(r.is_denied());
    assert!(!starred(&app, "stickies", id));
}
