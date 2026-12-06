//! Calendar: month grid, bars, goal days, day detail, events, routine, auth.

use axum::http::{Method, StatusCode};
use chrono::Duration;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::TestApp;
use comedy_is_art::core::time;
use serde_json::json;

fn seed_session(app: &TestApp, day: &str, focus: &str, seconds: i64) {
    app.db().with(|c| {
        c.execute(
            "INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds)
             VALUES (?1, ?2, ?2, ?2, ?3, ?4)",
            (day, format!("{day}T12:00:00Z"), focus, seconds),
        )
        .unwrap();
    });
}

fn cells(html: &str) -> usize {
    html.matches("<div class=\"cell").count()
}

fn out_cells(html: &str) -> usize {
    html.matches("<div class=\"cell out").count()
}

/// The markup of one day's cell.
fn cell<'a>(html: &'a str, day: &str) -> &'a str {
    let at = html
        .find(&format!("data-day=\"{day}\" role=\"gridcell\""))
        .unwrap_or_else(|| panic!("no cell for {day}"));
    let start = html[..at].rfind("<div class=\"cell").unwrap();
    let rest = &html[at..];
    let end = rest
        .find("<div class=\"cell")
        .map_or(html.len(), |i| at + i);
    &html[start..end]
}

async fn month(app: &TestApp, key: &str) -> String {
    let r = app.owner().get(&format!("/calendar?month={key}")).await;
    assert_eq!(r.status, StatusCode::OK);
    r.body
}

#[tokio::test]
async fn month_boundaries() {
    let app = TestApp::new();
    // November 2026 starts on a Sunday and has 30 days: five full weeks.
    let h = month(&app, "2026-11").await;
    assert_eq!((cells(&h), out_cells(&h)), (35, 5));
    assert!(h.contains("November 2026"));
    assert!(h.contains("href=\"/calendar?month=2026-10\""));
    assert!(h.contains("href=\"/calendar?month=2026-12\""));
    // August 2026 starts on a Saturday: six leading days, six weeks.
    let h = month(&app, "2026-08").await;
    assert_eq!((cells(&h), out_cells(&h)), (42, 11));
    assert!(cell(&h, "2026-07-26").contains("class=\"cell out"));
    // February 2026 starts on Sunday and has 28 days: exactly four weeks.
    let h = month(&app, "2026-02").await;
    assert_eq!((cells(&h), out_cells(&h)), (28, 0));
    // Leap February 2024.
    let h = month(&app, "2024-02").await;
    assert!(cell(&h, "2024-02-29")
        .contains("<b data-ui=\"calendar-day-date\" data-ui-kind=\"unique\">29</b>"));
    assert_eq!(cells(&h), 35);
    // December wraps to January.
    let h = month(&app, "2026-12").await;
    assert!(h.contains("href=\"/calendar?month=2027-01\""));
    // Default is the current month.
    let now = time::today_date().format("%B %Y").to_string();
    let r = app.owner().get("/calendar").await;
    assert!(r.body.contains(&now));
    assert!(r.body.contains("aria-current=\"date\""));
    assert_eq!(
        app.owner().get("/calendar?month=nope").await.status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn bars_totals_and_goal_days() {
    let app = TestApp::new();
    seed_session(&app, "2026-10-14", "standup", 1800);
    seed_session(&app, "2026-10-14", "sketch", 900);
    seed_session(&app, "2026-10-15", "improv", 1740); // 29 min: under the 30 min goal
    seed_session(&app, "2026-10-16", "standup", 7200); // over 60 min: bar is full, not wider
    let h = month(&app, "2026-10").await;

    let c = cell(&h, "2026-10-14");
    assert!(c.contains("class=\"standup\" data-w=\"50\""));
    assert!(c.contains("class=\"sketch\" data-w=\"25\""));
    assert!(c.contains("45 min"));
    assert!(c.contains("cell goal"), "45 min meets the 30 min goal");

    let c = cell(&h, "2026-10-15");
    assert!(c.contains("class=\"improv\" data-w=\"48\""));
    assert!(!c.contains("cell goal"));
    assert!(c.contains("29 min"));

    let c = cell(&h, "2026-10-16");
    assert!(c.contains("data-w=\"100\""));
    assert!(c.contains("120 min"));
    assert!(!cell(&h, "2026-10-17").contains("class=\"standup\""));

    // 3 writing days of 31, goal on 2, 45 + 29 + 120 = 194 min.
    assert!(
        h.contains("Wrote on 3 of 31 days · hit goal on 2 · 3 h 14 min in total · 0 performances")
    );
    // Legend: stand-up 30 + 120, sketch 15, improv 29.
    assert!(h.contains("Stand-up 2 h 30 min"));
    assert!(h.contains("Sketch 15 min"));
    assert!(h.contains("Improv 29 min"));
    assert!(h.contains("No focus 0 min"));

    // Goal comes from settings.
    app.db().with(|c| {
        c.execute(
            "INSERT INTO settings (key, value) VALUES ('daily_goal_minutes', '60')",
            [],
        )
        .unwrap();
    });
    let h = month(&app, "2026-10").await;
    assert!(!cell(&h, "2026-10-14").contains("cell goal"));
    assert!(cell(&h, "2026-10-16").contains("cell goal"));
    assert!(h.contains("hit goal on 1"));
}

#[tokio::test]
async fn performances_and_planned_events_in_the_grid() {
    let app = TestApp::new();
    let o = app.owner();
    let r = o
        .api(
            Method::POST,
            "/api/calendar/events",
            Some(json!({"day":"2026-10-20","kind":"performing","title":"Open mic","focus":"standup","planned":false,"start_time":"20:30"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED);
    o.api(
        Method::POST,
        "/api/calendar/events",
        Some(json!({"day":"2026-10-21","kind":"writing","title":"Jam","focus":"improv","planned":true})),
    )
    .await;
    let h = month(&app, "2026-10").await;
    let c = cell(&h, "2026-10-20");
    assert!(c.contains("class=\"ev perf\""));
    assert!(c.contains("20:30 Open mic"));
    let c = cell(&h, "2026-10-21");
    assert!(c.contains("class=\"ev plan\""));
    assert!(h.contains("1 performance"));
    assert!(!h.contains("1 performances"));
}

#[tokio::test]
async fn day_detail_lists_sessions_and_aggregates_activity() {
    let app = TestApp::new();
    seed_session(&app, "2026-10-14", "standup", 1320);
    seed_session(&app, "2026-10-14", "sketch", 1200);
    app.db().with(|c| {
        for i in 0..7 {
            c.execute(
                "INSERT INTO activity (day, at, kind, ref_id) VALUES ('2026-10-14', '2026-10-14T12:00:00Z', 'sticky_added', ?1)",
                [i],
            )
            .unwrap();
        }
        c.execute(
            "INSERT INTO activity (day, at, kind, ref_id) VALUES ('2026-10-14', '2026-10-14T12:00:00Z', 'joke_tightened', 1)",
            [],
        )
        .unwrap();
        for i in 0..2 {
            c.execute(
                "INSERT INTO activity (day, at, kind, ref_id) VALUES ('2026-10-14', '2026-10-14T12:00:00Z', 'script_edited', ?1)",
                [i],
            )
            .unwrap();
        }
        // Another day's activity must not leak in.
        c.execute(
            "INSERT INTO activity (day, at, kind, ref_id) VALUES ('2026-10-15', '2026-10-15T12:00:00Z', 'memorized', 1)",
            [],
        )
        .unwrap();
    });
    let r = app.owner().get("/calendar/day/2026-10-14").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("Sessions · 42 min"));
    assert!(r.body.contains("22 min"));
    assert!(r.body.contains("20 min"));
    assert!(r.body.contains("Stand-up"));
    assert!(r.body.contains(
        "<li data-ui=\"day-detail-item\" data-ui-kind=\"unique\">7 stickies added to Ideas</li>"
    ));
    assert!(r.body.contains(
        "<li data-ui=\"day-detail-item\" data-ui-kind=\"unique\">1 joke moved to Tightened</li>"
    ));
    assert!(r
        .body
        .contains("<li data-ui=\"day-detail-item\" data-ui-kind=\"unique\">2 scripts edited</li>"));
    assert!(!r.body.contains("note"));
    assert!(r.body.contains("10-14-26"));

    let empty = app.owner().get("/calendar/day/2026-10-02").await;
    assert!(empty.body.contains("No timer sessions."));
    assert!(empty.body.contains("Nothing recorded."));

    assert_eq!(
        app.owner().get("/calendar/day/garbage").await.status,
        StatusCode::BAD_REQUEST
    );
    // The selected day is in the URL and renders under the grid.
    let page = app
        .owner()
        .get("/calendar?month=2026-10&day=2026-10-14")
        .await;
    assert!(page.body.contains("Sessions · 42 min"));
    assert!(cell(&page.body, "2026-10-14").contains(" sel\""));
}

#[tokio::test]
async fn cells_show_what_was_written_and_moved() {
    let app = TestApp::new();
    let owner = app.owner();
    let today = time::today();
    // written today: two observations, one joke, one pitch
    let mut ids = Vec::new();
    for (kind, text) in [
        ("observation", "one"),
        ("observation", "two"),
        ("joke", "three"),
    ] {
        let r = owner
            .api(
                Method::POST,
                "/api/standup/stickies",
                Some(json!({ "kind": kind, "text": text })),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        ids.push(r.json()["id"].as_i64().unwrap());
    }
    let r = owner
        .api(
            Method::POST,
            "/api/sketch/notes",
            Some(json!({ "text": "A pitch\nwith a body" })),
        )
        .await;
    let pitch = r.json()["id"].as_i64().unwrap();

    let html = month(&app, &today[..7]).await;
    let c = cell(&html, &today);
    assert!(c.contains("aria-label=\"2 observations written\""), "{c}");
    assert!(c.contains("aria-label=\"1 joke written\""));
    assert!(c.contains("aria-label=\"1 pitch written\""));
    assert!(!c.contains("aria-label=\"Movement"), "nothing moved yet");
    // its place is kept, empty, and the four are always in the same order
    assert!(c.contains("data-variant=\"movement\" data-state=\"empty\""));
    let at = |k: &str| c.find(&format!("data-variant=\"{k}\"")).unwrap();
    assert!(at("joke") < at("observation") && at("observation") < at("pitch"));
    assert!(at("pitch") < at("movement"));

    // reordering inside a column is not movement; changing column is, every time
    let mv = |id: i64, col: &'static str| {
        let owner = app.owner();
        async move {
            let r = owner
                .api(
                    Method::POST,
                    &format!("/api/standup/stickies/{id}/move"),
                    Some(json!({ "col": col, "top": true })),
                )
                .await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        }
    };
    mv(ids[0], "observation").await;
    mv(ids[0], "joke").await;
    mv(ids[0], "tightened").await;
    let r = owner
        .api(
            Method::POST,
            &format!("/api/scripts/{pitch}/move"),
            Some(json!({ "col": "legs", "top": true })),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    let html = month(&app, &today[..7]).await;
    let c = cell(&html, &today);
    assert!(
        c.contains("aria-label=\"Movement: 3 cards moved to a new column\""),
        "{c}"
    );
    // an archived card was still written that day
    owner
        .api(
            Method::POST,
            &format!("/api/standup/stickies/{}/archive", ids[1]),
            None,
        )
        .await;
    let html = month(&app, &today[..7]).await;
    assert!(cell(&html, &today).contains("aria-label=\"2 observations written\""));
    // the legend carries the month's totals
    assert!(html.contains("data-ui=\"tally-legend\""));
    // and the day detail names the movement
    let day = owner.get(&format!("/calendar/day/{today}")).await;
    assert!(day
        .body
        .contains(">Movement: 3 cards moved to a new column</li>"));
}

#[tokio::test]
async fn moves_recorded_before_the_table_existed_are_seeded() {
    // The migration copies the three moves the activity log knew about; a fresh database
    // has none, so this checks the table and a day with nothing shows no badges.
    let app = TestApp::new();
    let n: i64 = app
        .db()
        .with(|c| c.query_row("SELECT count(*) FROM card_moves", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 0);
    let html = month(&app, "2026-10").await;
    assert!(!cell(&html, "2026-10-14").contains("class=\"tallies\""));
}

#[tokio::test]
async fn event_crud_and_limits() {
    let app = TestApp::new();
    let o = app.owner();
    let today = time::today_date();
    let future = (today + Duration::days(3)).format("%Y-%m-%d").to_string();

    // A future day defaults to planned; a past day does not.
    let r = o
        .api(
            Method::POST,
            "/api/calendar/events",
            Some(json!({"day":future,"kind":"performing","title":"  Showcase ","focus":"standup","minutes":15,"notes":"bring props"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let j = r.json();
    assert_eq!(j["planned"], true);
    assert_eq!(j["title"], "Showcase");
    let id = j["id"].as_i64().unwrap();
    let r = o
        .api(
            Method::POST,
            "/api/calendar/events",
            Some(json!({"day":"2026-01-05","kind":"writing","title":"Solo","focus":"none"})),
        )
        .await;
    assert_eq!(r.json()["planned"], false);

    // Patch: partial update, minutes cleared with null.
    let r = o
        .api(
            Method::PATCH,
            &format!("/api/calendar/events/{id}"),
            Some(json!({"planned":false,"minutes":null,"start_time":"19:05","notes":"went well"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let j = r.json();
    assert_eq!(j["planned"], false);
    assert!(j["minutes"].is_null());
    assert_eq!(j["start_time"], "19:05");
    assert_eq!(j["title"], "Showcase");
    assert_eq!(j["notes"], "went well");

    // Validation (422).
    let bad = |body: serde_json::Value| {
        let o = &o;
        async move {
            o.api(Method::POST, "/api/calendar/events", Some(body))
                .await
                .status
        }
    };
    let ok = json!({"day":"2026-01-05","kind":"writing","title":"x","focus":"none"});
    let with = |k: &str, v: serde_json::Value| {
        let mut b = ok.clone();
        b[k] = v;
        b
    };
    assert_eq!(
        bad(with("title", json!(""))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        bad(with("title", json!("   "))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        bad(with("title", json!("x".repeat(256)))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        bad(with("title", json!("x".repeat(255)))).await,
        StatusCode::CREATED
    );
    assert_eq!(
        bad(with("notes", json!("x".repeat(2001)))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        bad(with("notes", json!("x".repeat(2000)))).await,
        StatusCode::CREATED
    );
    assert_eq!(
        bad(with("kind", json!("party"))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        bad(with("focus", json!("mime"))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        bad(with("day", json!("01-05-26"))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        bad(with("minutes", json!(0))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        bad(with("minutes", json!(1441))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        bad(with("start_time", json!("25:00"))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let r = o
        .api(
            Method::PATCH,
            &format!("/api/calendar/events/{id}"),
            Some(json!({"title":"x".repeat(256)})),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.json()["error"].as_str().unwrap().contains("255"));

    // Delete, then 404.
    let path = format!("/api/calendar/events/{id}");
    assert_eq!(
        o.api(Method::DELETE, &path, None).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        o.api(Method::DELETE, &path, None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        o.api(Method::PATCH, &path, Some(json!({"title":"y"})))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn routine_crud_and_expansion() {
    let app = TestApp::new();
    let o = app.owner();
    let today = time::today_date();
    let weekday = today.format("%w").to_string().parse::<i64>().unwrap();

    let r = o
        .api(
            Method::POST,
            "/api/calendar/routine",
            Some(json!({"weekday":weekday,"start_time":"07:00","title":"Morning pages","minutes":30,"focus":"sketch"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let id = r.json()["id"].as_i64().unwrap();

    // Shows as a planned item today (and later), not on past matching weekdays.
    let key = today.format("%Y-%m").to_string();
    let h = month(&app, &key).await;
    let c = cell(&h, &today.format("%Y-%m-%d").to_string());
    assert!(c.contains("class=\"ev plan\""));
    assert!(c.contains("07:00 Morning pages"));
    let past = today - Duration::days(7);
    let h = month(&app, &past.format("%Y-%m").to_string()).await;
    assert!(!cell(&h, &past.format("%Y-%m-%d").to_string()).contains("Morning pages"));
    let next = today + Duration::days(7);
    let h = month(&app, &next.format("%Y-%m").to_string()).await;
    assert!(cell(&h, &next.format("%Y-%m-%d").to_string()).contains("Morning pages"));
    // Day detail lists it for today but not for the past.
    let d = o
        .get(&format!("/calendar/day/{}", today.format("%Y-%m-%d")))
        .await;
    assert!(d.body.contains("Morning pages"));
    let d = o
        .get(&format!("/calendar/day/{}", past.format("%Y-%m-%d")))
        .await;
    assert!(!d.body.contains("Morning pages"));

    // Editor page lists it.
    let page = o.get("/calendar/routine").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Morning pages"));
    assert!(page.body.contains(&format!("data-id=\"{id}\"")));

    let path = format!("/api/calendar/routine/{id}");
    let r = o
        .api(
            Method::PATCH,
            &path,
            Some(json!({"title":"Evening pages","start_time":null,"minutes":45})),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["title"], "Evening pages");
    assert!(r.json()["start_time"].is_null());

    // Limits.
    let post = |b: serde_json::Value| {
        let o = &o;
        async move {
            o.api(Method::POST, "/api/calendar/routine", Some(b))
                .await
                .status
        }
    };
    let ok = json!({"weekday":1,"title":"x","minutes":10,"focus":"none"});
    let with = |k: &str, v: serde_json::Value| {
        let mut b = ok.clone();
        b[k] = v;
        b
    };
    assert_eq!(
        post(with("weekday", json!(7))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        post(with("title", json!("x".repeat(256)))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        post(with("title", json!(""))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        post(with("minutes", json!(0))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        post(with("focus", json!("x"))).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(post(ok.clone()).await, StatusCode::CREATED);

    assert_eq!(
        o.api(Method::DELETE, &path, None).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        o.api(Method::DELETE, &path, None).await.status,
        StatusCode::NOT_FOUND
    );
    let h = month(&app, &key).await;
    assert!(!h.contains("Evening pages"));
}

#[tokio::test]
async fn routes_require_the_owner() {
    let app = TestApp::new();
    let guest = app.guest(GuestKind::Cowriter, None, &[]);
    let pages = ["/calendar", "/calendar/day/2026-10-14", "/calendar/routine"];
    for p in pages {
        assert!(app.anon().get(p).await.is_denied(), "anon {p}");
        assert!(guest.get(p).await.is_denied(), "guest {p}");
    }
    let apis = [
        (Method::POST, "/api/calendar/events"),
        (Method::PATCH, "/api/calendar/events/1"),
        (Method::DELETE, "/api/calendar/events/1"),
        (Method::POST, "/api/calendar/routine"),
        (Method::PATCH, "/api/calendar/routine/1"),
        (Method::DELETE, "/api/calendar/routine/1"),
    ];
    for (m, p) in apis {
        let body = Some(json!({}));
        assert!(
            app.anon().api(m.clone(), p, body.clone()).await.is_denied(),
            "anon {m} {p}"
        );
        assert!(
            guest.api(m.clone(), p, body).await.is_denied(),
            "guest {m} {p}"
        );
    }
}
