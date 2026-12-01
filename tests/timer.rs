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
