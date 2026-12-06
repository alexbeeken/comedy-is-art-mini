//! Home page: this week, the streak, in-progress counts, auth.

use chrono::Duration;
use comedy_is_art::core::testing::TestApp;
use comedy_is_art::core::time;

fn day(ago: i64) -> String {
    (time::today_date() - Duration::days(ago))
        .format("%Y-%m-%d")
        .to_string()
}

async fn body(app: &TestApp) -> String {
    let res = app.owner().get("/").await;
    assert_eq!(res.status, axum::http::StatusCode::OK);
    res.body
}

fn sticky(app: &TestApp, kind: &str, d: &str) {
    app.db().with(|c| {
        c.execute(
            "INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at)
             VALUES (?1, ?1, 't', 1, ?2, '2026-01-01T10:00:00Z', '2026-01-01T10:00:00Z')",
            (kind, d),
        )
        .unwrap();
    });
}

fn streak(n: i64) -> String {
    format!(
        "<b data-ui=\"streak-count\" data-ui-kind=\"unique\">{n}</b> day{} in a row",
        if n == 1 { "" } else { "s" }
    )
}

#[tokio::test]
async fn empty_database_renders_zeros() {
    let app = TestApp::new();
    let b = body(&app).await;
    assert!(b.contains(&streak(0)));
    // no to-do list, no timer, no minutes
    for gone in [
        "Write for",
        "answered",
        "task-list",
        "Start timer",
        "timer-slot",
        " min",
    ] {
        assert!(!b.contains(gone), "{gone}");
    }
    // this week: seven days, today marked, no circles yet
    assert_eq!(b.matches("data-ui=\"calendar-cell\"").count(), 7);
    assert_eq!(b.matches("aria-current=\"date\"").count(), 1);
    assert!(!b.contains("class=\"tallies\""));
    assert!(b.contains("0 observations, 0 jokes, 0 tightened"));
    assert!(b.contains("0 ideas, 0 scripts in draft, 0 ready"));
    assert!(b.contains(&time::fmt_day(&day(0))));
}

#[tokio::test]
async fn streak_counts_days_with_a_sticky_created_edited_or_moved() {
    let app = TestApp::new();
    // yesterday created, two days ago moved, three days ago edited, four days ago a pitch,
    // five days ago an edited idea; nothing six days ago; seven days ago does not count
    sticky(&app, "observation", &day(1));
    sticky(&app, "joke", &day(7));
    app.db().with(|c| {
        c.execute(
            "INSERT INTO card_moves (day, at, board, card_id, from_col, to_col)
             VALUES (?1, '2026-01-01T10:00:00Z', 'standup', 1, 'observation', 'joke')",
            [day(2)],
        )
        .unwrap();
        c.execute(
            "INSERT INTO sticky_versions (sticky_id, day, text, word_count, created_at)
             VALUES (1, ?1, 't', 1, '2026-01-01T10:00:00Z')",
            [day(3)],
        )
        .unwrap();
        c.execute(
            "INSERT INTO scripts (title, body, stage, is_note, first_draft_day, pitch_day, created_at, updated_at)
             VALUES ('', 'p', 'first', 1, ?1, ?1, '2026-01-01T10:00:00Z', '2026-01-01T10:00:00Z')",
            [day(4)],
        )
        .unwrap();
        c.execute(
            "INSERT INTO note_days (script_id, day) VALUES (1, ?1)",
            [day(5)],
        )
        .unwrap();
    });
    // today is still empty: the streak runs up to yesterday
    assert!(body(&app).await.contains(&streak(5)));
    // something today extends it
    sticky(&app, "joke", &day(0));
    assert!(body(&app).await.contains(&streak(6)));
}

#[tokio::test]
async fn a_missed_day_ends_the_streak() {
    let app = TestApp::new();
    sticky(&app, "observation", &day(2));
    sticky(&app, "observation", &day(3));
    assert!(body(&app).await.contains(&streak(0)));
}

#[tokio::test]
async fn editing_through_the_app_counts_toward_the_streak() {
    use axum::http::Method;
    use serde_json::json;
    let app = TestApp::new();
    let o = app.owner();
    // an idea written before today, its text changed today
    let id = app.add_note("An old idea");
    app.db().with(|c| {
        c.execute("UPDATE scripts SET pitch_day = '2020-01-01'", [])
            .unwrap();
    });
    assert!(body(&app).await.contains(&streak(0)));
    let r = o
        .api(
            Method::PUT,
            &format!("/api/sketch/notes/{id}"),
            Some(json!({ "text": "An old idea, improved", "base_version": 1 })),
        )
        .await;
    assert_eq!(r.status, axum::http::StatusCode::OK, "{}", r.body);
    assert!(body(&app).await.contains(&streak(1)));
}

#[tokio::test]
async fn this_week_shows_the_calendar_days_and_week_totals() {
    let app = TestApp::new();
    // today always falls in this week
    sticky(&app, "observation", &day(0));
    sticky(&app, "observation", &day(0));
    sticky(&app, "joke", &day(0));
    // long ago: not this week
    sticky(&app, "joke", "2020-01-01");
    let b = body(&app).await;
    let today = day(0);
    let at = b.find(&format!("data-day=\"{today}\"")).unwrap();
    let cell = &b[at..at + b[at..].find("</div>\n").unwrap_or(b.len() - at)];
    assert!(
        cell.contains("aria-label=\"2 observations written\""),
        "{cell}"
    );
    assert!(cell.contains("aria-label=\"1 joke written\""));
    // the legend carries the week's totals
    let legend = &b[b.find("data-ui=\"tally-legend\"").unwrap()..at];
    assert!(legend.contains(">2</b></span>Observations"), "{legend}");
    assert!(legend.contains(">1</b></span>Jokes"));
    assert!(legend.contains(">0</b></span>Pitches"));
    assert!(legend.contains(">0</b></span>Movement"));
}

#[tokio::test]
async fn in_progress_counts_exclude_archived() {
    let app = TestApp::new();
    app.db().with(|c| {
        let d = day(0);
        let now = "2026-01-01T10:00:00Z";
        for (col, archived) in [
            ("observation", false),
            ("observation", false),
            ("observation", true),
            ("joke", false),
            ("tightened", false),
            ("done", false),
        ] {
            let kind = if col == "observation" { "observation" } else { "joke" };
            c.execute(
                "INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at, archived_at)
                 VALUES (?1, ?2, 't', 1, ?3, ?4, ?4, ?5)",
                (kind, col, &d, now, archived.then_some(now)),
            )
            .unwrap();
        }
        for archived in [false, false, true] {
            c.execute(
                "INSERT INTO scripts (title, body, stage, is_note, first_draft_day, created_at, updated_at, archived_at)
                 VALUES ('', 'p', 'first', 1, ?1, ?2, ?2, ?3)",
                (&d, now, archived.then_some(now)),
            )
            .unwrap();
        }
    });
    app.add_script("A", "first", "");
    app.add_script("B", "middle", "");
    app.add_script("C", "final", "");
    let archived = app.add_script("D", "final", "");
    app.db().with(|c| {
        c.execute(
            "UPDATE scripts SET archived_at = '2026-01-01T10:00:00Z' WHERE id = ?1",
            [archived],
        )
        .unwrap();
    });
    let b = body(&app).await;
    assert!(b.contains("2 observations, 1 joke, 1 tightened"), "{b}");
    assert!(b.contains("2 ideas, 2 scripts in draft, 1 ready"), "{b}");
}

#[tokio::test]
async fn requires_owner() {
    let app = TestApp::new();
    assert!(app.anon().get("/").await.redirects_to("/signin"));
}
