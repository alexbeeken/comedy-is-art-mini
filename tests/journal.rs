//! Journal: one page per local day, writable only today, in batches for the client's cache.

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use chrono::Duration;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::{Client, TestApp};
use comedy_is_art::core::time;
use comedy_is_art::features::journal::{parse_jump, Jump};
use serde_json::json;

fn day(offset: i64) -> String {
    (time::today_date() + Duration::days(offset))
        .format("%Y-%m-%d")
        .to_string()
}

async fn put(c: &Client, d: &str, body: &str) -> comedy_is_art::core::testing::TestResponse {
    c.api(
        Method::PUT,
        &format!("/api/journal/{d}"),
        Some(json!({ "body": body })),
    )
    .await
}

fn row(app: &TestApp, d: &str) -> Option<String> {
    app.db()
        .with(|conn| {
            conn.query_row(
                "SELECT body FROM journal_entries WHERE day = ?1",
                [d],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })
        })
        .unwrap()
}

fn seed(app: &TestApp, d: &str, body: &str) {
    app.db()
        .with(|conn| {
            conn.execute(
                "INSERT INTO journal_entries (day, body, updated_at) VALUES (?1, ?2, '2026-01-01T00:00:00Z')",
                [d, body],
            )
        })
        .unwrap();
}

#[tokio::test]
async fn today_saves_and_loads() {
    let app = TestApp::new();
    let c = app.owner();
    let today = day(0);
    let r = put(&c, &today, "first thought\n<b>second</b>").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["day"], today);
    assert!(!r.json()["saved"].as_str().unwrap().is_empty());
    // saving again replaces it
    assert_eq!(put(&c, &today, "rewritten").await.status, StatusCode::OK);
    assert_eq!(row(&app, &today).as_deref(), Some("rewritten"));
    put(&c, &today, "first thought\n<b>second</b>").await;

    for path in ["/journal".to_string(), format!("/journal/{today}")] {
        let page = c.get(&path).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        assert!(page.body.contains("first thought"));
        assert!(!page.body.contains("<b>second"), "escaped");
        assert!(page.body.contains("&#60;b&#62;second"), "escaped");
        assert!(page.body.contains("This page locks at midnight"));
        assert!(page.body.contains("Saved "));
        assert!(
            page.body.contains("aria-disabled=\"true\""),
            "Later/Today disabled"
        );
    }
}

#[tokio::test]
async fn only_today_can_be_written() {
    let app = TestApp::new();
    let c = app.owner();
    let r = put(&c, &day(-1), "too late").await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(r.json()["error"].as_str().unwrap().contains("in ink"));
    assert_eq!(
        put(&c, &day(1), "too early").await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for bad in ["nope", "2026-13-01", "2026-1-1", "12-15-26"] {
        assert_eq!(
            put(&c, bad, "x").await.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}"
        );
    }
    assert_eq!(row(&app, &day(-1)), None);
    assert_eq!(row(&app, &day(1)), None);
    // an overlong page is refused, a body of the wrong shape too
    let long = "x".repeat(100_001);
    assert_eq!(
        put(&c, &day(0), &long).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let r = c
        .api(
            Method::PUT,
            &format!("/api/journal/{}", day(0)),
            Some(json!({"text": 1})),
        )
        .await;
    assert!(r.status.is_client_error());
}

#[tokio::test]
async fn an_existing_past_page_stays_untouched() {
    let app = TestApp::new();
    seed(&app, &day(-1), "yesterday's ink");
    let c = app.owner();
    assert_eq!(put(&c, &day(-1), "").await.status, StatusCode::CONFLICT);
    assert_eq!(row(&app, &day(-1)).as_deref(), Some("yesterday's ink"));
}

#[tokio::test]
async fn an_empty_body_deletes_the_row() {
    let app = TestApp::new();
    let c = app.owner();
    let today = day(0);
    put(&c, &today, "something").await;
    assert!(row(&app, &today).is_some());
    let r = put(&c, &today, "  \n ").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(row(&app, &today), None);
    // and deleting what is not there is fine
    assert_eq!(put(&c, &today, "").await.status, StatusCode::OK);
}

#[tokio::test]
async fn past_pages_are_read_only_and_future_ones_do_not_exist() {
    let app = TestApp::new();
    seed(&app, &day(-1), "a line\nanother <i>line</i>");
    let c = app.owner();

    let page = c.get(&format!("/journal/{}", day(-1))).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(!page.body.contains("<i>line"));
    assert!(page.body.contains("another &#60;i&#62;line"));
    assert!(page.body.contains("INKED"));
    assert!(page.body.contains("Old pages can be read, not changed."));
    assert!(!page.body.contains("Blank page."));

    let blank = c.get(&format!("/journal/{}", day(-2))).await;
    assert_eq!(blank.status, StatusCode::OK);
    let mdy = (time::today_date() - Duration::days(2))
        .format("%m/%d/%y")
        .to_string();
    assert!(blank
        .body
        .contains(&format!("Blank page. Nothing got written down on {mdy}.")));
    // The INKED stamp marks a page that was written on; a blank day gets none.
    assert!(page
        .body
        .contains("id=\"jr-stamp\" aria-hidden=\"true\" data-ui=\"journal-stamp\""));
    assert!(blank
        .body
        .contains("id=\"jr-stamp\" aria-hidden=\"true\" hidden data-ui=\"journal-stamp\""));

    assert_eq!(
        c.get(&format!("/journal/{}", day(1))).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.get("/journal/2999-01-01").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.get("/journal/garbage").await.status,
        StatusCode::NOT_FOUND
    );
    // Later and Today work from a past page
    assert!(page.body.contains(&format!("href=\"/journal/{}\"", day(0))));
    assert!(page.body.contains("href=\"/journal\""));
}

#[tokio::test]
async fn the_batch_around_today_is_24_before_and_today() {
    let app = TestApp::new();
    seed(&app, &day(-3), "three days ago");
    seed(&app, &day(-25), "outside the window");
    let c = app.owner();
    for path in ["/api/journal", &format!("/api/journal?around={}", day(0))] {
        let r = c.get(path).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        let j = r.json();
        assert_eq!(j["today"], day(0));
        let days = j["days"].as_array().unwrap();
        assert_eq!(days.len(), 25);
        assert_eq!(days[0]["day"], day(-24));
        assert_eq!(days[24]["day"], day(0));
        assert_eq!(days[21]["day"], day(-3));
        assert_eq!(days[21]["body"], "three days ago");
        assert_eq!(days[0]["body"], "");
    }
}

#[tokio::test]
async fn the_batch_around_another_day_is_12_either_side_clamped_at_today() {
    let app = TestApp::new();
    seed(&app, &day(-40), "forty days ago");
    let c = app.owner();
    let r = c.get(&format!("/api/journal?around={}", day(-40))).await;
    let days = r.json()["days"].as_array().unwrap().clone();
    assert_eq!(days.len(), 25);
    assert_eq!(days[0]["day"], day(-52));
    assert_eq!(days[12]["day"], day(-40));
    assert_eq!(days[12]["body"], "forty days ago");
    assert_eq!(days[24]["day"], day(-28));

    // near today the window stops at today
    let r = c.get(&format!("/api/journal?around={}", day(-5))).await;
    let days = r.json()["days"].as_array().unwrap().clone();
    assert_eq!(days.first().unwrap()["day"], day(-17));
    assert_eq!(days.last().unwrap()["day"], day(0));
    assert_eq!(days.len(), 18);

    // never the future, and only real days
    assert_eq!(
        c.get(&format!("/api/journal?around={}", day(1)))
            .await
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        c.get("/api/journal?around=soon").await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[test]
fn go_to_parses_mm_dd_yy() {
    let today = time::parse_day("2026-12-15").unwrap();
    let d = |s: &str| Jump::Day(time::parse_day(s).unwrap());
    assert_eq!(parse_jump("12/14/26", today), d("2026-12-14"));
    assert_eq!(parse_jump("12/15/26", today), d("2026-12-15"));
    assert_eq!(parse_jump(" 01/02/25 ", today), d("2025-01-02"));
    assert_eq!(parse_jump("1/2/25", today), d("2025-01-02"));
    assert_eq!(parse_jump("12/16/26", today), Jump::Future);
    assert_eq!(parse_jump("01/01/99", today), Jump::Future);
    assert_eq!(parse_jump("02/29/26", today), Jump::NoSuchDate);
    assert_eq!(parse_jump("02/29/24", today), d("2024-02-29"));
    assert_eq!(parse_jump("04/31/26", today), Jump::NoSuchDate);
    assert_eq!(parse_jump("13/01/26", today), Jump::NoSuchDate);
    for bad in [
        "",
        "tomorrow",
        "12-14-26",
        "12/14/2026",
        "12/14",
        "12/14/6",
        "1/2/3/4",
        "12/ab/26",
    ] {
        assert_eq!(parse_jump(bad, today), Jump::BadFormat, "{bad:?}");
    }
}

#[tokio::test]
async fn go_to_redirects_or_explains_without_js() {
    let app = TestApp::new();
    seed(&app, &day(-2), "two days ago");
    let c = app.owner();
    let past = time::today_date() - Duration::days(2);
    let mdy = past.format("%m/%d/%y").to_string().replace('/', "%2F");

    let r = c.get(&format!("/journal?go={mdy}&from={}", day(0))).await;
    assert!(
        r.redirects_to(&format!("/journal/{}", day(-2))),
        "{:?}",
        r.location()
    );

    for (go, msg) in [
        ("2026-12-14", "Write it as MM/DD/YY."),
        ("", "Write it as MM/DD/YY."),
        ("02%2F30%2F26", "That date doesn&#39;t exist."),
        ("01%2F01%2F99", "That day hasn&#39;t happened yet."),
    ] {
        let r = c.get(&format!("/journal?go={go}&from={}", day(-2))).await;
        assert_eq!(r.status, StatusCode::OK, "{go}");
        let plain = r.body.replace("&#39;", "'");
        assert!(plain.contains(&msg.replace("&#39;", "'")), "{go}: {msg}");
        // the page it came from is shown again
        assert!(r.body.contains("two days ago"), "{go}");
    }
    // a made-up or future `from` falls back to today
    let r = c.get("/journal?go=nope&from=2999-01-01").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("This page locks at midnight"));
}

#[tokio::test]
async fn the_nav_lists_the_journal_after_the_calendar() {
    let app = TestApp::new();
    let body = app.owner().get("/journal").await.body;
    let cal = body.find("href=\"/calendar\"").unwrap();
    let jr = body.find("href=\"/journal\" class=\"on\"").unwrap();
    assert!(cal < jr && jr < body.find("href=\"/tape\"").unwrap());
}

#[tokio::test]
async fn only_the_owner_gets_in() {
    let app = TestApp::new();
    seed(&app, &day(-1), "private");
    let paths = [
        "/journal".to_string(),
        format!("/journal/{}", day(-1)),
        "/api/journal".to_string(),
    ];
    let guests = [
        app.guest(GuestKind::Tech, None, &[]),
        app.guest(GuestKind::Cast, None, &[]),
        app.guest(GuestKind::Cowriter, None, &[]),
    ];
    for p in &paths {
        let anon = app.anon().get(p).await;
        assert!(anon.is_denied(), "anon {p}: {}", anon.status);
        assert!(!anon.body.contains("private"));
        for g in &guests {
            let r = g.get(p).await;
            assert!(
                r.is_denied() || r.status == StatusCode::FORBIDDEN,
                "guest {p}: {}",
                r.status
            );
            assert!(!r.body.contains("private"));
        }
    }
    let r = put(&app.anon(), &day(0), "sneaky").await;
    assert!(r.is_denied() || r.status == StatusCode::UNAUTHORIZED);
    for g in &guests {
        let r = put(g, &day(0), "sneaky").await;
        assert!(!r.status.is_success(), "guest PUT: {}", r.status);
    }
    assert_eq!(row(&app, &day(0)), None);
}

#[tokio::test]
async fn puts_are_checked_for_csrf_like_the_rest() {
    let app = TestApp::new();
    let c = app.owner();
    let req = |origin: Option<&str>, cia: bool| {
        let mut b = Request::builder()
            .method(Method::PUT)
            .uri(format!("/api/journal/{}", day(0)))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(o) = origin {
            b = b.header(header::ORIGIN, o);
        }
        if cia {
            b = b.header("x-cia", "1");
        }
        b.body(Body::from(r#"{"body":"forged"}"#)).unwrap()
    };
    assert_eq!(
        c.request(req(Some("https://evil.example"), true))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.request(req(None, true)).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.request(req(Some(comedy_is_art::core::testing::TEST_ORIGIN), false))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(row(&app, &day(0)), None);
    let ok = c
        .request(req(Some(comedy_is_art::core::testing::TEST_ORIGIN), true))
        .await;
    assert_eq!(ok.status, StatusCode::OK);
    assert_eq!(row(&app, &day(0)).as_deref(), Some("forged"));
}
