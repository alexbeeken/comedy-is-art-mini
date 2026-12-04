use axum::http::{Method, StatusCode};
use chrono::{DateTime, FixedOffset, Utc};
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::db::Db;
use comedy_is_art::core::testing::TestApp;
use comedy_is_art::features::timer::{heartbeat, set_focus, snapshot, start, stop};
use serde_json::{json, Value};

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

fn utc() -> FixedOffset {
    FixedOffset::east_opt(0).unwrap()
}

fn db() -> Db {
    Db::open_in_memory().unwrap()
}

#[test]
fn start_stop_totals() {
    let db = db();
    db.with(|c| {
        let v = start(c, at("2026-12-01T10:00:00Z"), &utc(), "sketch").unwrap();
        assert_eq!(v["running"]["focus"], "sketch");
        let v = snapshot(c, at("2026-12-01T10:05:00Z"), &utc()).unwrap();
        assert_eq!(v["today_seconds"], 300);
        heartbeat(c, at("2026-12-01T10:05:00Z"), &utc()).unwrap();
        let v = stop(c, at("2026-12-01T10:10:00Z"), &utc()).unwrap();
        assert!(v["running"].is_null());
        assert_eq!(v["today_seconds"], 600);
        assert_eq!(v["by_focus"]["sketch"], 600);
        assert_eq!(v["by_focus"]["standup"], 0);
        assert_eq!(v["goal_minutes"], 30);
        assert_eq!(v["sessions_today"].as_array().unwrap().len(), 1);
        start(c, at("2026-12-01T11:00:00Z"), &utc(), "none").unwrap();
        let v = stop(c, at("2026-12-01T11:01:00Z"), &utc()).unwrap();
        assert_eq!(v["today_seconds"], 660);
    });
}

#[test]
fn one_running_session() {
    let db = db();
    db.with(|c| {
        start(c, at("2026-12-01T10:00:00Z"), &utc(), "none").unwrap();
        let e = start(c, at("2026-12-01T10:01:00Z"), &utc(), "none").unwrap_err();
        assert_eq!(e.status, StatusCode::CONFLICT);
    });
}

#[test]
fn focus_switch_splits_session() {
    let db = db();
    db.with(|c| {
        start(c, at("2026-12-01T10:00:00Z"), &utc(), "standup").unwrap();
        heartbeat(c, at("2026-12-01T10:05:00Z"), &utc()).unwrap();
        let v = set_focus(c, at("2026-12-01T10:10:00Z"), &utc(), "improv").unwrap();
        assert_eq!(v["running"]["focus"], "improv");
        let v = stop(c, at("2026-12-01T10:15:00Z"), &utc()).unwrap();
        assert_eq!(v["by_focus"]["standup"], 600);
        assert_eq!(v["by_focus"]["improv"], 300);
        assert_eq!(v["sessions_today"].as_array().unwrap().len(), 2);
    });
}

#[test]
fn stale_session_closes_at_last_heartbeat() {
    let db = db();
    db.with(|c| {
        start(c, at("2026-12-01T10:00:00Z"), &utc(), "none").unwrap();
        heartbeat(c, at("2026-12-01T10:03:00Z"), &utc()).unwrap();
        // Exactly five minutes after the heartbeat is still alive.
        let v = snapshot(c, at("2026-12-01T10:08:00Z"), &utc()).unwrap();
        assert!(!v["running"].is_null());
        let v = snapshot(c, at("2026-12-01T10:08:01Z"), &utc()).unwrap();
        assert!(v["running"].is_null());
        assert_eq!(v["today_seconds"], 180);
        // Starting again works.
        start(c, at("2026-12-01T10:30:00Z"), &utc(), "none").unwrap();
    });
}

#[test]
fn midnight_split_while_running() {
    let db = db();
    let tz = FixedOffset::west_opt(5 * 3600).unwrap(); // local midnight = 05:00Z
    db.with(|c| {
        start(c, at("2026-12-02T04:50:00Z"), &tz, "sketch").unwrap(); // 11:50 pm Dec 1
        heartbeat(c, at("2026-12-02T04:54:00Z"), &tz).unwrap();
        heartbeat(c, at("2026-12-02T04:58:00Z"), &tz).unwrap();
        heartbeat(c, at("2026-12-02T05:00:30Z"), &tz).unwrap();
        let v = snapshot(c, at("2026-12-02T05:05:00Z"), &tz).unwrap();
        assert_eq!(v["today_seconds"], 300); // Dec 2: 05:00..05:05
        assert!(!v["running"].is_null());
        heartbeat(c, at("2026-12-02T05:05:30Z"), &tz).unwrap();
        let v = stop(c, at("2026-12-02T05:06:00Z"), &tz).unwrap();
        assert_eq!(v["today_seconds"], 360);
        let day1: i64 = c
            .query_row(
                "SELECT SUM(seconds) FROM timer_sessions WHERE day = '2026-12-01'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(day1, 600);
    });
}

#[test]
fn midnight_split_when_stale_closed() {
    let db = db();
    let tz = FixedOffset::west_opt(5 * 3600).unwrap();
    db.with(|c| {
        start(c, at("2026-12-02T04:58:00Z"), &tz, "none").unwrap();
        heartbeat(c, at("2026-12-02T05:02:00Z"), &tz).unwrap();
        snapshot(c, at("2026-12-02T09:00:00Z"), &tz).unwrap();
        let rows: Vec<(String, i64)> = c
            .prepare("SELECT day, seconds FROM timer_sessions ORDER BY started_at")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            rows,
            vec![
                ("2026-12-01".to_string(), 120),
                ("2026-12-02".to_string(), 120)
            ]
        );
    });
}

#[tokio::test]
async fn api_flow_and_auth() {
    let app = TestApp::new();
    let o = app.owner();
    let v = o.api(Method::GET, "/api/timer", None).await;
    assert_eq!(v.status, 200);
    assert!(v.json()["running"].is_null());

    let r = o
        .api(
            Method::POST,
            "/api/timer/start",
            Some(json!({"focus": "improv"})),
        )
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["running"]["focus"], "improv");
    let r = o
        .api(
            Method::POST,
            "/api/timer/start",
            Some(json!({"focus": "improv"})),
        )
        .await;
    assert_eq!(r.status, 409);
    let r = o
        .api(
            Method::POST,
            "/api/timer/focus",
            Some(json!({"focus": "sketch"})),
        )
        .await;
    assert_eq!(r.json()["running"]["focus"], "sketch");
    let r = o.api(Method::POST, "/api/timer/heartbeat", None).await;
    assert_eq!(r.status, 200);
    let r = o
        .api(
            Method::POST,
            "/api/timer/focus",
            Some(json!({"focus": "bogus"})),
        )
        .await;
    assert_eq!(r.status, 422);
    let r = o.api(Method::POST, "/api/timer/stop", None).await;
    let j: Value = r.json();
    assert!(j["running"].is_null());
    assert_eq!(j["sessions_today"].as_array().unwrap().len(), 2);

    let guest = app.guest(GuestKind::Tech, None, &[]);
    let anon = app.anon();
    for (m, p, b) in [
        (Method::GET, "/api/timer", None),
        (
            Method::POST,
            "/api/timer/start",
            Some(json!({"focus": "none"})),
        ),
        (Method::POST, "/api/timer/stop", None),
        (Method::POST, "/api/timer/heartbeat", None),
        (
            Method::POST,
            "/api/timer/focus",
            Some(json!({"focus": "none"})),
        ),
    ] {
        assert_eq!(anon.api(m.clone(), p, b.clone()).await.status, 401, "{p}");
        assert_eq!(guest.api(m, p, b).await.status, 403, "{p}");
    }
}

/// The `data-timer` attribute of the page's `#timer-slot`, parsed.
fn page_timer(body: &str) -> Option<Value> {
    let i = body.find("id=\"timer-slot\"")?;
    let tag = &body[i..i + body[i..].find('>').unwrap()];
    let j = tag.find(" data-timer=\"")? + 13;
    let raw = &tag[j..j + tag[j..].find('"').unwrap()];
    let json = raw
        .replace("&#34;", "\"")
        .replace("&#38;", "&")
        .replace("&#60;", "<")
        .replace("&#62;", ">")
        .replace("&#39;", "'");
    Some(serde_json::from_str(&json).expect("data-timer is JSON"))
}

fn secs_between(a: &Value, b: &Value) -> i64 {
    let p = |v: &Value| DateTime::parse_from_rfc3339(v.as_str().unwrap()).unwrap();
    (p(a) - p(b)).num_seconds().abs()
}

#[tokio::test]
async fn the_page_carries_the_snapshot_the_api_returns() {
    let app = TestApp::new();
    let o = app.owner();
    for running in [false, true] {
        if running {
            let r = o
                .api(
                    Method::POST,
                    "/api/timer/start",
                    Some(json!({"focus": "sketch"})),
                )
                .await;
            assert_eq!(r.status, 200);
        }
        let page = page_timer(&o.get("/").await.body).expect("timer state on the page");
        let api = o.api(Method::GET, "/api/timer", None).await.json();
        assert_eq!(page["running"].is_null(), !running);
        // `now` and the seconds of an open session move with the clock; the rest is equal
        assert!(secs_between(&page["now"], &api["now"]) <= 2);
        assert!(
            (page["today_seconds"].as_i64().unwrap() - api["today_seconds"].as_i64().unwrap())
                .abs()
                <= 2
        );
        for k in ["running", "goal_minutes", "today", "sessions_today_total"] {
            assert_eq!(page[k], api[k], "{k}");
        }
        assert_eq!(
            page["sessions_today"].as_array().unwrap().len(),
            api["sessions_today"].as_array().unwrap().len()
        );
        assert_eq!(
            page["sessions_today"][0]["id"],
            api["sessions_today"][0]["id"]
        );
        // every key `apply()` in timer.js reads is there
        for k in [
            "now",
            "goal_minutes",
            "sessions_today",
            "today_seconds",
            "running",
        ] {
            assert!(page.get(k).is_some(), "{k}");
        }
    }
}

#[tokio::test]
async fn the_page_timer_follows_the_goal_setting() {
    let app = TestApp::new();
    app.db().with(|c| {
        c.execute(
            "INSERT INTO settings (key, value) VALUES ('daily_goal_minutes', '60')
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [],
        )
        .unwrap();
    });
    let body = app.owner().get("/standup/board").await.body;
    assert_eq!(page_timer(&body).unwrap()["goal_minutes"], 60);
    assert!(body.contains("data-goal=\"60\""));
}

#[tokio::test]
async fn guest_pages_carry_no_timer_state() {
    let app = TestApp::new();
    let g = app.guest(GuestKind::Cowriter, None, &[]);
    for body in [g.get("/g").await.body, app.anon().get("/signin").await.body] {
        assert!(!body.contains("data-timer"));
        assert!(!body.contains("timer-slot"));
    }
}
