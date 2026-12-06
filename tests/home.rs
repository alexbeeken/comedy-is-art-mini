//! Home page: tasks, stats, week bars, in-progress counts, auth.

use chrono::{Duration, Utc};
use comedy_is_art::core::testing::TestApp;
use comedy_is_art::core::time;

fn day(ago: i64) -> String {
    (time::today_date() - Duration::days(ago))
        .format("%Y-%m-%d")
        .to_string()
}

fn session(app: &TestApp, d: &str, focus: &str, seconds: i64) {
    app.db().with(|c| {
        c.execute(
            "INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds)
             VALUES (?1, '2026-01-01T10:00:00Z', '2026-01-01T11:00:00Z', '2026-01-01T11:00:00Z', ?2, ?3)",
            (d, focus, seconds),
        )
        .unwrap();
    });
}

fn running(app: &TestApp, d: &str, secs_ago: i64) {
    let started = time::fmt_utc(Utc::now() - Duration::seconds(secs_ago));
    // A live session heartbeats every minute; one silent for 5 minutes is closed by the
    // timer (every owner page now settles it before rendering, as GET /api/timer did).
    let beat = time::fmt_utc(Utc::now());
    app.db().with(|c| {
        c.execute(
            "INSERT INTO timer_sessions (day, started_at, last_heartbeat_at, focus)
             VALUES (?1, ?2, ?3, 'sketch')",
            (d, started, beat),
        )
        .unwrap();
    });
}

fn answers(app: &TestApp, d: &str, n: i64) {
    app.db().with(|c| {
        for i in 0..n {
            c.execute(
                "INSERT INTO answers (question_text, text, day, created_at) VALUES ('q', ?1, ?2, '2026-01-01T10:00:00Z')",
                (format!("a{i}"), d),
            )
            .unwrap();
        }
    });
}

fn both(app: &TestApp, ago: i64) {
    session(app, &day(ago), "standup", 1800);
    answers(app, &day(ago), 3);
}

async fn body(app: &TestApp) -> String {
    let res = app.owner().get("/").await;
    assert_eq!(res.status, axum::http::StatusCode::OK);
    res.body
}

#[tokio::test]
async fn empty_database_renders_zeros() {
    let app = TestApp::new();
    let b = body(&app).await;
    assert!(b.contains("Write for 30 minutes"));
    assert!(b.contains("0:00 so far today"));
    assert!(b.contains("0 of 3 answered"));
    assert!(b.contains("<dd data-ui=\"stat-value\" data-ui-kind=\"unique\">0 days</dd>"));
    assert!(b.contains("<dd data-ui=\"stat-value\" data-ui-kind=\"unique\">0 h 0 min</dd>"));
    assert!(b.contains("0 observations, 0 jokes, 0 tightened"));
    assert!(b.contains("0 ideas, 0 scripts in draft, 0 ready"));
    assert!(b.contains(&time::fmt_day(&day(0))));
}

#[tokio::test]
async fn streak_ending_yesterday_and_broken_by_partial_day() {
    let app = TestApp::new();
    both(&app, 1);
    both(&app, 2);
    session(&app, &day(3), "standup", 1800); // no answers: breaks the streak
    both(&app, 4);
    let b = body(&app).await;
    assert!(
        b.contains("<dd data-ui=\"stat-value\" data-ui-kind=\"unique\">2 days</dd>"),
        "{b}"
    );
}

#[tokio::test]
async fn today_counts_only_when_both_done() {
    let app = TestApp::new();
    both(&app, 1);
    session(&app, &day(0), "sketch", 1800);
    answers(&app, &day(0), 2);
    assert!(body(&app)
        .await
        .contains("<dd data-ui=\"stat-value\" data-ui-kind=\"unique\">1 day</dd>"));
    answers(&app, &day(0), 1);
    let b = body(&app).await;
    assert!(b.contains("<dd data-ui=\"stat-value\" data-ui-kind=\"unique\">2 days</dd>"));
    assert!(b.contains("3 of 3 answered. Done."));
    assert!(b.contains("data-w=\"100\""));
}

#[tokio::test]
async fn running_session_counts_toward_progress() {
    // The session below started 15 minutes ago. In the first 15 minutes of a local day that
    // is yesterday, and the page moves the part before midnight to yesterday, so the
    // numbers below would not hold: nothing to check then.
    use chrono::Timelike;
    if chrono::Local::now().num_seconds_from_midnight() < 16 * 60 {
        return;
    }
    let app = TestApp::new();
    session(&app, &day(0), "standup", 600);
    running(&app, &day(0), 900);
    let b = body(&app).await;
    assert!(b.contains("data-w=\"83\""), "{b}"); // 1500 / 1800
    assert!(b.contains("25:0"), "{b}");
}

#[tokio::test]
async fn week_month_and_goal_numbers() {
    let app = TestApp::new();
    session(&app, &day(0), "standup", 1800);
    session(&app, &day(0), "sketch", 600);
    session(&app, &day(1), "improv", 3600);
    session(&app, &day(2), "none", 1200);
    session(&app, &day(10), "standup", 6000); // outside the week
    let b = body(&app).await;
    // 40 + 60 + 20 minutes in the last 7 days
    assert!(
        b.contains("<dd data-ui=\"stat-value\" data-ui-kind=\"unique\">2 h 0 min</dd>"),
        "{b}"
    );
    assert!(b.contains("40 min") && b.contains("60 min") && b.contains("20 min"));
    for cls in ["standup", "sketch", "improv", "none"] {
        assert!(b.contains(&format!("<i class=\"{cls}\"")), "{cls}");
    }
    // Days at goal: today (40), yesterday (60), and day-10 if in the same month.
    let today = time::today_date();
    let ten = today - Duration::days(10);
    let in_month = |d: chrono::NaiveDate| {
        use chrono::Datelike;
        d.month() == today.month() && d.year() == today.year()
    };
    let expect_goal = [today, today - Duration::days(1), ten]
        .iter()
        .filter(|d| in_month(**d))
        .count();
    assert!(
        b.contains(&format!(
            "Days at 30 minutes</dt><dd data-ui=\"stat-value\" data-ui-kind=\"unique\">{expect_goal}</dd>"
        )),
        "{b}"
    );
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
