//! Free-text tags on stand-up stickies: normalizing, saving, the board's tag bar and the
//! `?tag=` filter (several tags combine with AND), paging, and the sticky modal's editor.

use axum::http::Method;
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

async fn tag(c: &Client, id: i64, tags: &[&str]) -> serde_json::Value {
    let r = c
        .api(
            Method::PUT,
            &format!("/api/standup/stickies/{id}/tags"),
            Some(json!({ "tags": tags })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

/// The HTML of one board column (from its `data-col` to the next column).
fn column<'a>(html: &'a str, col: &str) -> &'a str {
    let rest = &html[html.find(&format!("data-col=\"{col}\"")).unwrap()..];
    let end = rest[1..]
        .find("class=\"col\"")
        .map_or(rest.len(), |e| e + 1);
    &rest[..end]
}

fn count_label(col_html: &str) -> &str {
    let rest = &col_html[col_html.find("data-count").unwrap()..];
    let s = &rest[rest.find('>').unwrap() + 1..];
    s[..s.find('<').unwrap()].trim()
}

fn stored(app: &TestApp, id: i64) -> Vec<String> {
    app.db().with(|c| {
        let mut st = c
            .prepare("SELECT tag FROM sticky_tags WHERE sticky_id = ?1 ORDER BY tag")
            .unwrap();
        st.query_map([id], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    })
}

async fn put(c: &Client, id: i64, body: serde_json::Value) -> TestResponse {
    c.api(
        Method::PUT,
        &format!("/api/standup/stickies/{id}/tags"),
        Some(body),
    )
    .await
}

async fn board(c: &Client, query: &str) -> String {
    let r = c.get(&format!("/standup/board{query}")).await;
    assert_eq!(r.status, 200, "{query}");
    r.body
}

#[tokio::test]
async fn tags_are_normalized_and_replace_the_old_set() {
    let app = TestApp::new();
    let c = app.owner();
    let id = add(&c, "observation", "Security lines").await;

    let r = tag(
        &c,
        id,
        &["  #Airports ", "airports", "Dating  Apps", "", "#"],
    )
    .await;
    assert_eq!(r["tags"], json!(["airports", "dating apps"]));
    assert_eq!(stored(&app, id), ["airports", "dating apps"]);

    // The list is the whole set: saving fewer removes the rest.
    tag(&c, id, &["travel"]).await;
    assert_eq!(stored(&app, id), ["travel"]);
    tag(&c, id, &[]).await;
    assert!(stored(&app, id).is_empty());
}

#[tokio::test]
async fn tag_limits_and_ownership() {
    let app = TestApp::new();
    let c = app.owner();
    let id = add(&c, "joke", "Gym clocks").await;
    let long = "x".repeat(31);
    assert_eq!(put(&c, id, json!({"tags": [long]})).await.status, 422);
    let ok = "y".repeat(30);
    assert_eq!(put(&c, id, json!({"tags": [ok]})).await.status, 200);
    let many: Vec<String> = (0..21).map(|i| format!("t{i}")).collect();
    assert_eq!(put(&c, id, json!({"tags": many})).await.status, 422);
    assert_eq!(
        stored(&app, id),
        ["y".repeat(30)],
        "a refused save changes nothing"
    );

    assert_eq!(put(&c, 9999, json!({"tags": ["a"]})).await.status, 404);
    assert!(put(&app.anon(), id, json!({"tags": ["a"]}))
        .await
        .is_denied());
    assert_eq!(stored(&app, id), ["y".repeat(30)]);
}

#[tokio::test]
async fn the_board_shows_tags_and_a_tag_bar_with_counts() {
    let app = TestApp::new();
    let c = app.owner();
    let a = add(&c, "observation", "Security lines").await;
    let b = add(&c, "joke", "Dating profile").await;
    let gone = add(&c, "joke", "Archived one").await;
    tag(&c, a, &["airports", "travel"]).await;
    tag(&c, b, &["dating", "airports"]).await;
    tag(&c, gone, &["ghost"]).await;
    c.api(
        Method::POST,
        &format!("/api/standup/stickies/{gone}/archive"),
        None,
    )
    .await;

    let html = board(&c, "").await;
    assert!(html.contains("data-ui=\"tag-filter\""));
    assert!(
        html.contains("href=\"/standup/board?tag=airports\""),
        "sticky tag link"
    );
    assert!(html.contains(">#airports <"), "a chip in the bar");
    assert!(
        !html.contains("ghost"),
        "tags of archived stickies are not offered"
    );
    // Most used first: airports (2) before dating (1) and travel (1).
    let at = |t: &str| html.find(&format!("#{t} <span")).unwrap();
    assert!(at("airports") < at("dating") && at("dating") < at("travel"));
    assert!(!html.contains("Clear filter"));
}

#[tokio::test]
async fn filtering_by_tags_is_and_and_case_insensitive() {
    let app = TestApp::new();
    let c = app.owner();
    let a = add(&c, "observation", "Security lines").await;
    let b = add(&c, "joke", "Dating profile").await;
    let d = add(&c, "joke", "Hotel lanyard").await;
    let none = add(&c, "observation", "Untagged thought").await;
    let _ = none;
    tag(&c, a, &["airports", "travel"]).await;
    tag(&c, b, &["dating", "airports"]).await;
    tag(&c, d, &["airports", "dating", "hotels"]).await;

    let one = board(&c, "?tag=Airports").await;
    for t in ["Security lines", "Dating profile", "Hotel lanyard"] {
        assert!(one.contains(t), "{t}");
    }
    assert!(!one.contains("Untagged thought"));
    assert_eq!(count_label(column(&one, "observation")), "1 of 2");
    assert_eq!(count_label(column(&one, "joke")), "2 of 2");
    assert!(one.contains("Clear filter"));
    assert!(
        one.contains("aria-current=\"true\""),
        "the picked tag is marked"
    );

    // Two tags: only the stickies carrying both.
    let both = board(&c, "?tag=airports&tag=%23DATING").await;
    assert!(both.contains("Dating profile") && both.contains("Hotel lanyard"));
    assert!(!both.contains("Security lines") && !both.contains("Untagged thought"));
    assert_eq!(count_label(column(&both, "observation")), "0 of 2");
    assert_eq!(count_label(column(&both, "joke")), "2 of 2");

    // Three: just the hotel one.
    let three = board(&c, "?tag=airports&tag=dating&tag=hotels").await;
    assert!(three.contains("Hotel lanyard") && !three.contains("Dating profile"));

    // A tag nobody carries: nothing matches, and the chip is still there to drop.
    let none = board(&c, "?tag=nothing").await;
    assert!(!none.contains("Security lines"));
    assert!(none.contains("#nothing"));
    assert_eq!(count_label(column(&none, "joke")), "0 of 2");

    // A chip's link toggles: picked tags link to the filter without them.
    assert!(
        both.contains("href=\"/standup/board?tag=dating\""),
        "drop airports"
    );
    assert!(both.contains("href=\"/standup/board\""), "clear");
}

#[tokio::test]
async fn the_filter_keeps_the_star_filter_and_a_stickys_tags_follow_edits() {
    let app = TestApp::new();
    let c = app.owner();
    let a = add(&c, "joke", "Starred and tagged").await;
    let b = add(&c, "joke", "Only tagged").await;
    tag(&c, a, &["airports"]).await;
    tag(&c, b, &["airports"]).await;
    c.api(
        Method::POST,
        &format!("/api/standup/stickies/{a}/star"),
        Some(json!({"on": true})),
    )
    .await;

    let html = board(&c, "?tag=airports&show=starred").await;
    assert!(html.contains("Starred and tagged") && !html.contains("Only tagged"));
    assert_eq!(count_label(column(&html, "joke")), "1 of 2");
    // The star link keeps the tag filter.
    let all = board(&c, "?tag=airports&show=all").await;
    assert!(all.contains("show=starred&#38;tag=airports"), "{all}");
    assert!(all.contains("Only tagged"));
}

#[tokio::test]
async fn a_filtered_column_pages_through_its_matches_only() {
    let app = TestApp::new();
    let c = app.owner();
    let mut want = 0;
    for i in 0..70 {
        let id = add(&c, "joke", &format!("Joke {i}")).await;
        if i % 2 == 0 {
            tag(&c, id, &["airports"]).await;
            want += 1;
        } else {
            tag(&c, id, &["dating"]).await;
        }
    }
    let html = board(&c, "?tag=airports&group=bundles").await;
    let jokes = column(&html, "joke");
    assert_eq!(count_label(jokes), "35 of 70");
    assert!(
        !jokes.contains("data-bundle"),
        "a filtered board is a flat list"
    );
    assert!(jokes.contains("data-unloaded=\"5\"") && jokes.contains("data-hidden=\"35\""));
    let i = jokes.find("data-more=\"").expect("a Show more button") + 11;
    let more = jokes[i..i + jokes[i..].find('"').unwrap()].replace("&#38;", "&");
    assert!(more.contains("tag=airports"), "{more}");
    let rest = c.get(&more).await;
    assert_eq!(rest.status, 200);
    let seen = |html: &str| html.matches("class=\"sticky\"").count();
    assert_eq!(seen(jokes) + seen(&rest.body), want);
    assert!(!rest.body.contains("#dating") && rest.body.contains("#airports"));
}

#[tokio::test]
async fn the_modal_has_a_tag_editor_with_suggestions() {
    let app = TestApp::new();
    let c = app.owner();
    let a = add(&c, "observation", "Security lines").await;
    let b = add(&c, "joke", "Dating profile").await;
    tag(&c, a, &["airports", "travel"]).await;
    tag(&c, b, &["dating", "airports"]).await;

    for (id, mine, other) in [(a, "airports", "dating"), (b, "dating", "travel")] {
        let r = c.get(&format!("/standup/stickies/{id}/modal")).await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("data-ui=\"tag-editor\""));
        assert!(r.body.contains(&format!("data-tag=\"{mine}\"")));
        // The datalist offers tags from other stickies, not the sticky's own.
        let list = &r.body[r.body.find("<datalist").unwrap()..r.body.find("</datalist>").unwrap()];
        assert!(list.contains(&format!("value=\"{other}\"")), "{list}");
        assert!(!list.contains(&format!("value=\"{mine}\"")), "{list}");
    }
}

#[tokio::test]
async fn deleting_a_sticky_removes_its_tags() {
    let app = TestApp::new();
    let c = app.owner();
    let id = add(&c, "joke", "Gym clocks").await;
    tag(&c, id, &["gym"]).await;
    app.db()
        .with(|c| c.execute("DELETE FROM stickies WHERE id = ?1", [id]))
        .unwrap();
    assert!(stored(&app, id).is_empty());
}
