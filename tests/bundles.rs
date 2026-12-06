//! Bundles: a board column grouped by date. Today's cards in full, one pile per earlier
//! day of this month and per earlier month; a pile's contents load only when asked for.

use comedy_is_art::core::testing::TestApp;
use comedy_is_art::core::time;

/// Adds `n` stickies to a stand-up column on `day`, named `<tag> 1..n`.
fn stickies(app: &TestApp, col: &str, day: &str, tag: &str, n: usize) {
    app.db().with(|c| {
        for i in 1..=n {
            c.execute(
                "INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at)
                 VALUES ('observation', ?1, ?2, ?3, ?4, 'x', 'x')",
                (col, format!("{tag} {i}"), i as f64, day),
            )
            .unwrap();
        }
    });
}

/// The HTML of one board column (from its `data-col` to the next column).
fn column<'a>(html: &'a str, col: &str) -> &'a str {
    let rest = &html[html.find(&format!("data-col=\"{col}\"")).unwrap()..];
    let end = rest[1..]
        .find("class=\"col\"")
        .map_or(rest.len(), |e| e + 1);
    &rest[..end]
}

#[tokio::test]
async fn a_small_column_and_show_all_stay_flat() {
    let app = TestApp::new();
    let owner = app.owner();
    stickies(&app, "observation", "2020-03-05", "old", 10);

    // ten cards is not more than ten: no piles even with Bundles chosen
    let res = owner.get("/standup/board?group=bundles").await;
    assert!(res.body.contains("data-group=\"bundles\""));
    // the grouping is one icon: filled while bundled, named for screen readers, no page text
    assert!(res
        .body
        .contains("href=\"?group=all\" aria-label=\"Grouped into bundles. Show all\""));
    assert!(res
        .body
        .contains("data-ui=\"group-filter\" data-ui-kind=\"shared\" data-state=\"on\""));
    assert!(!res.body.contains("<select") && !res.body.contains(">Show all<"));
    let col = column(&res.body, "observation");
    assert!(!col.contains("data-bundled") && !col.contains("class=\"bundle\""));
    assert!(col.contains("old 1") && col.contains("old 10"));

    // an eleventh card tips it over, but only under Bundles
    stickies(&app, "observation", "2020-03-05", "more", 1);
    let all = owner.get("/standup/board?group=all").await;
    assert!(!all.body.contains("data-group=\"bundles\""));
    assert!(all
        .body
        .contains("href=\"?group=bundles\" aria-label=\"Group into bundles\""));
    assert!(!all.body.contains("class=\"bundle\""));
    assert!(column(&all.body, "observation").contains("old 1"));
    assert!(all
        .header("set-cookie")
        .unwrap()
        .starts_with("cia_flat=standup;"));
    let plain = owner.get("/standup/board").await;
    assert!(
        plain.body.contains("class=\"bundle\""),
        "Bundles is the default"
    );
}

#[tokio::test]
async fn a_big_column_shows_today_and_piles_that_load_on_demand() {
    let app = TestApp::new();
    let owner = app.owner();
    let today = time::today();
    stickies(&app, "observation", &today, "fresh", 2);
    stickies(&app, "observation", "2020-03-09", "ninth", 2);
    stickies(&app, "observation", "2020-03-05", "fifth", 4);
    stickies(&app, "observation", "2019-11-02", "older", 4);
    stickies(&app, "joke", "2020-03-05", "joke", 3);

    let res = owner.get("/standup/board?group=bundles").await;
    let col = column(&res.body, "observation");
    assert!(col.contains("data-bundled"));
    // 12 cards, 2 on the page: the rest are counted as not loaded yet
    assert!(col.contains("data-unloaded=\"10\""));
    assert!(col.contains("data-ui=\"bundle-today\""));
    assert!(col.contains("fresh 1") && col.contains("fresh 2"));
    for hidden in ["ninth", "fifth", "older"] {
        assert!(
            !col.contains(&format!("{hidden} 1")),
            "{hidden} is not loaded"
        );
    }
    // one pile per earlier month, newest first, with its count and number of days
    let march = col.find("data-bundle-key=\"2020-03\"").expect("March pile");
    let november = col
        .find("data-bundle-key=\"2019-11\"")
        .expect("November pile");
    assert!(march < november);
    assert!(
        col.contains("data-bundle=\"/standup/board/bundle?col=observation&#38;month=2020-03\"")
            || col.contains("data-bundle=\"/standup/board/bundle?col=observation&month=2020-03\"")
    );
    assert!(col.contains("aria-label=\"March 2020, 6 notes\""));
    assert!(col.contains("data-variant=\"month observation\""));
    assert!(col.contains(">2 days<") && col.contains(">1 day<"));
    // the small column next to it is untouched
    let joke = column(&res.body, "joke");
    assert!(!joke.contains("data-bundled") && joke.contains("joke 3"));

    // a month opens into its day piles, newest first, still without any card
    let month = owner
        .get("/standup/board/bundle?col=observation&month=2020-03")
        .await;
    assert_eq!(month.status, 200);
    let ninth = month.body.find("data-bundle-key=\"2020-03-09\"").unwrap();
    let fifth = month.body.find("data-bundle-key=\"2020-03-05\"").unwrap();
    assert!(ninth < fifth);
    assert!(month.body.contains("aria-label=\"Mon 9 Mar, 2 notes\""));
    assert!(month.body.contains("data-variant=\"day observation\""));
    assert!(!month.body.contains("class=\"sticky\""));

    // a day opens into its cards, in board order
    let day = owner
        .get("/standup/board/bundle?col=observation&day=2020-03-05")
        .await;
    assert_eq!(day.status, 200);
    assert_eq!(day.body.matches("class=\"sticky\"").count(), 4);
    assert!(day.body.find("fifth 1").unwrap() < day.body.find("fifth 4").unwrap());
    assert!(!day.body.contains("ninth"));

    // a page of a day is bounded and hands out the next one
    let page = owner
        .get("/standup/board/bundle?col=observation&day=2020-03-05&limit=3")
        .await;
    assert_eq!(page.body.matches("class=\"sticky\"").count(), 3);
    assert!(page
        .body
        .contains("data-more=\"/standup/board/bundle?col=observation&"));

    for bad in [
        "/standup/board/bundle?col=observation",
        "/standup/board/bundle?col=observation&day=2020-13-40",
        "/standup/board/bundle?col=observation&month=nope",
        "/standup/board/bundle?col=nope&day=2020-03-05",
    ] {
        assert_eq!(owner.get(bad).await.status, 422, "{bad}");
    }
    assert_eq!(
        app.anon()
            .get("/standup/board/bundle?col=observation&day=2020-03-05")
            .await
            .location(),
        Some("/signin")
    );
}

#[tokio::test]
async fn the_starred_filter_counts_only_starred_cards() {
    let app = TestApp::new();
    let owner = app.owner();
    stickies(&app, "observation", "2020-03-05", "plain", 8);
    stickies(&app, "observation", "2020-03-06", "gold", 11);
    app.db().with(|c| {
        c.execute(
            "UPDATE stickies SET starred = 1 WHERE text LIKE 'gold%'",
            [],
        )
        .unwrap()
    });
    let res = owner.get("/standup/board?group=bundles&show=starred").await;
    let col = column(&res.body, "observation");
    assert!(col.contains("aria-label=\"March 2020, 11 notes\""));
    assert!(col.contains("month=2020-03&#38;starred=1") || col.contains("month=2020-03&starred=1"));
    let day = owner
        .get("/standup/board/bundle?col=observation&month=2020-03&starred=1")
        .await;
    assert!(day.body.contains("data-bundle-key=\"2020-03-06\""));
    assert!(!day.body.contains("data-bundle-key=\"2020-03-05\""));
}

#[tokio::test]
async fn the_sketch_board_bundles_too() {
    let app = TestApp::new();
    let owner = app.owner();
    let ids: Vec<i64> = (1..=12)
        .map(|i| app.add_note(&format!("idea {i}")))
        .collect();
    // nine of them were written on an earlier day
    app.db().with(|c| {
        for id in &ids[..9] {
            c.execute(
                "UPDATE scripts SET first_draft_day = '2020-03-05' WHERE id = ?1",
                [id],
            )
            .unwrap();
        }
    });
    let res = owner.get("/sketch/board").await;
    let col = column(&res.body, "ideas");
    assert!(col.contains("data-bundled"));
    assert!(col.contains("idea 12") && !col.contains("idea 1<"));
    assert!(col.contains("aria-label=\"March 2020, 9 notes\""));
    // a pile of blue cards is blue
    assert!(col.contains("data-variant=\"month pitch\""));
    let day = owner
        .get("/sketch/board/bundle?col=ideas&day=2020-03-05")
        .await;
    assert_eq!(day.status, 200);
    assert_eq!(day.body.matches("data-variant=\"pitch\"").count(), 9);
    assert_eq!(
        owner
            .get("/sketch/board/bundle?col=ideas&day=x")
            .await
            .status,
        422
    );
}
