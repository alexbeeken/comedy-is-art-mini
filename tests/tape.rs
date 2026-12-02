//! Tape review: URL parsing, notes CRUD, limits, CSP and auth.

use axum::http::Method;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::{Client, TestApp};
use comedy_is_art::features::tape::{fmt_time, parse_video_id};
use serde_json::json;

const ID: &str = "dQw4w9WgXcQ";

async fn new_tape(c: &Client) -> i64 {
    let r = c
        .api(
            Method::POST,
            "/api/tape",
            Some(json!({"url": format!("https://youtu.be/{ID}")})),
        )
        .await;
    assert_eq!(r.status, 201);
    r.json()["id"].as_i64().unwrap()
}

#[test]
fn parses_every_form() {
    for u in [
        format!("https://www.youtube.com/watch?v={ID}"),
        format!("https://youtube.com/watch?feature=share&v={ID}&t=10s"),
        format!("http://m.youtube.com/watch?v={ID}"),
        format!("https://youtu.be/{ID}"),
        format!("https://youtu.be/{ID}?t=5"),
        format!("https://www.youtube.com/shorts/{ID}"),
        format!("https://www.youtube.com/embed/{ID}?rel=0"),
        format!("https://www.youtube.com/live/{ID}?feature=share"),
        format!("  https://www.youtube.com/watch?v={ID}  "),
    ] {
        assert_eq!(parse_video_id(&u).as_deref(), Some(ID), "{u}");
    }
}

#[test]
fn rejects_junk() {
    for u in [
        "",
        "not a url",
        "https://example.com/watch?v=dQw4w9WgXcQ",
        "https://youtube.com.evil.com/watch?v=dQw4w9WgXcQ",
        "https://www.youtube.com/watch?v=short",
        "https://www.youtube.com/watch?v=dQw4w9WgXcQtoolong",
        "https://www.youtube.com/watch",
        "https://www.youtube.com/playlist?list=PL1234567890a",
        "https://www.youtube.com/channel/dQw4w9WgXcQ",
        "https://youtu.be/",
        "https://youtu.be/bad!id!here",
        "javascript:alert(1)",
        "ftp://youtu.be/dQw4w9WgXcQ",
    ] {
        assert_eq!(parse_video_id(u), None, "{u}");
    }
}

#[test]
fn formats_time() {
    assert_eq!(fmt_time(0), "0:00");
    assert_eq!(fmt_time(65), "1:05");
    assert_eq!(fmt_time(3725), "62:05");
}

#[tokio::test]
async fn create_tape_validates() {
    let app = TestApp::new();
    let c = app.owner();
    let bad = c
        .api(
            Method::POST,
            "/api/tape",
            Some(json!({"url": "https://example.com/x"})),
        )
        .await;
    assert_eq!(bad.status, 422);
    let long = c
        .api(
            Method::POST,
            "/api/tape",
            Some(json!({"url": format!("https://youtu.be/{ID}"), "title": "x".repeat(256)})),
        )
        .await;
    assert_eq!(long.status, 422);
    let ok = c
        .api(
            Method::POST,
            "/api/tape",
            Some(json!({"url": format!("https://youtu.be/{ID}"), "title": "Hour special"})),
        )
        .await;
    assert_eq!(ok.status, 201);
    assert_eq!(ok.json()["youtube_id"], ID);
    let page = c.get("/tape").await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("Hour special"));
    assert!(page.body.contains("0 notes"));
}

#[tokio::test]
async fn notes_crud_and_order() {
    let app = TestApp::new();
    let c = app.owner();
    let id = new_tape(&c).await;
    let add = |s: i64, t: &str| {
        let c = c.clone();
        let t = t.to_string();
        async move {
            c.api(
                Method::POST,
                &format!("/api/tape/{id}/notes"),
                Some(json!({"seconds": s, "text": t})),
            )
            .await
        }
    };
    let late = add(125, "late").await;
    assert_eq!(late.status, 201);
    assert_eq!(late.json()["time"], "2:05");
    let early = add(5, "early").await;
    add(60, "middle").await;
    let page = c.get(&format!("/tape/{id}")).await.body;
    let (a, b, d) = (
        page.find("early").unwrap(),
        page.find("middle").unwrap(),
        page.find("late").unwrap(),
    );
    assert!(a < b && b < d, "notes ordered by seconds");
    assert!(page.contains("2:05"));

    let nid = early.json()["id"].as_i64().unwrap();
    let url = format!("/api/tape/{id}/notes/{nid}");
    let p = c
        .api(
            Method::PATCH,
            &url,
            Some(json!({"text": "edited", "seconds": 90})),
        )
        .await;
    assert_eq!(p.status, 200);
    assert_eq!(p.json()["text"], "edited");
    let page = c.get(&format!("/tape/{id}")).await.body;
    assert!(page.find("edited").unwrap() > page.find("middle").unwrap());

    assert_eq!(c.api(Method::DELETE, &url, None).await.status, 200);
    assert_eq!(c.api(Method::DELETE, &url, None).await.status, 404);
    assert_eq!(
        c.api(Method::PATCH, &url, Some(json!({"text": "x"})))
            .await
            .status,
        404
    );

    let n: i64 = app.db().with(|conn| {
        conn.query_row(
            "SELECT count(*) FROM activity WHERE kind = 'tape_note_added'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(n, 1, "logged once per day per tape");

    // Deleting the tape removes its notes.
    assert_eq!(
        c.api(Method::DELETE, &format!("/api/tape/{id}"), None)
            .await
            .status,
        200
    );
    assert_eq!(c.get(&format!("/tape/{id}")).await.status, 404);
    let left: i64 = app.db().with(|conn| {
        conn.query_row("SELECT count(*) FROM tape_notes", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(left, 0);
}

#[tokio::test]
async fn note_limits() {
    let app = TestApp::new();
    let c = app.owner();
    let id = new_tape(&c).await;
    let url = format!("/api/tape/{id}/notes");
    let post = |body| c.api(Method::POST, &url, Some(body));
    assert_eq!(
        post(json!({"seconds": 1, "text": "x".repeat(1000)}))
            .await
            .status,
        201
    );
    assert_eq!(
        post(json!({"seconds": 1, "text": "x".repeat(1001)}))
            .await
            .status,
        422
    );
    assert_eq!(post(json!({"seconds": 1, "text": "   "})).await.status, 422);
    assert_eq!(post(json!({"seconds": -1, "text": "a"})).await.status, 422);
    assert_eq!(
        post(json!({"seconds": 99999999, "text": "a"})).await.status,
        422
    );
    let missing = c
        .api(
            Method::POST,
            "/api/tape/9999/notes",
            Some(json!({"seconds": 1, "text": "a"})),
        )
        .await;
    assert_eq!(missing.status, 404);
}

#[tokio::test]
async fn csp_only_on_tape_view() {
    let app = TestApp::new();
    let c = app.owner();
    let id = new_tape(&c).await;
    let view = c.get(&format!("/tape/{id}")).await;
    assert_eq!(view.status, 200);
    let csp = view.header("content-security-policy").unwrap();
    assert_eq!(
        csp,
        "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; \
         frame-src https://www.youtube-nocookie.com"
    );
    for path in ["/tape", "/"] {
        let r = c.get(path).await;
        let csp = r.header("content-security-policy").unwrap();
        assert!(!csp.contains("youtube"), "{path}");
    }
}

#[tokio::test]
async fn tape_page_loads_no_youtube_script() {
    // Under a base path behind TLS: frame-src is the only addition, script-src stays
    // the app's own script folder.
    let app = TestApp::with_public_url("https://example.org/writing");
    let c = app.owner();
    let id = new_tape(&c).await;
    let view = c.get(&format!("/tape/{id}")).await;
    assert_eq!(view.status, 200);
    let csp = view.header("content-security-policy").unwrap();
    assert_eq!(
        csp,
        "default-src https://example.org/writing/; \
         script-src https://example.org/writing/static/js/; \
         style-src https://example.org/writing/static/ https://example.org/writing/theme/; \
         img-src https://example.org/writing/static/ https://example.org/writing/theme/; \
         font-src https://example.org/writing/theme/; connect-src https://example.org/writing/; \
         object-src 'none'; frame-ancestors 'none'; base-uri 'none'; \
         form-action https://example.org/writing/; frame-src https://www.youtube-nocookie.com"
    );
    assert_eq!(csp.matches("script-src").count(), 1);
    assert_eq!(csp.matches("frame-src").count(), 1);
    assert!(!csp.contains("www.youtube.com"));
    // The page itself names no YouTube script either; the player is an iframe made by
    // tape.js, which only talks to it with postMessage.
    assert!(!view.body.contains("iframe_api"));
    let js = c.get("/static/js/tape.js").await.body;
    assert!(!js.contains("iframe_api"));
    assert!(!js.contains("createElement('script')"));
    assert!(js.contains("youtube-nocookie.com"));
    assert!(js.contains("e.origin !== ORIGIN"));
    assert!(js.contains("e.source !== frameWindow"));
}

#[tokio::test]
async fn auth_required() {
    let app = TestApp::new();
    let id = new_tape(&app.owner()).await;
    let anon = app.anon();
    let guest = app.guest(GuestKind::Cowriter, None, &[]);
    for path in ["/tape".to_string(), format!("/tape/{id}")] {
        assert_eq!(anon.get(&path).await.location(), Some("/signin"), "{path}");
        assert!(guest.get(&path).await.redirects_to("/g"), "{path}");
    }
    let calls = [
        (
            Method::POST,
            "/api/tape".to_string(),
            Some(json!({"url": format!("https://youtu.be/{ID}")})),
        ),
        (Method::DELETE, format!("/api/tape/{id}"), None),
        (
            Method::POST,
            format!("/api/tape/{id}/notes"),
            Some(json!({"seconds": 1, "text": "a"})),
        ),
        (
            Method::PATCH,
            format!("/api/tape/{id}/notes/1"),
            Some(json!({"text": "a"})),
        ),
        (Method::DELETE, format!("/api/tape/{id}/notes/1"), None),
    ];
    for (m, path, body) in calls {
        assert_eq!(
            anon.api(m.clone(), &path, body.clone()).await.status,
            401,
            "{m} {path}"
        );
        assert_eq!(
            guest.api(m.clone(), &path, body).await.status,
            403,
            "{m} {path}"
        );
    }
}
