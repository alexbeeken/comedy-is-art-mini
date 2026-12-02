//! Questions: saves, promote, limits, cycle, retired, seed, auth.

use std::collections::HashSet;

use axum::http::Method;
use comedy_is_art::core::testing::TestApp;
use serde_json::{json, Value};

fn count(app: &TestApp, sql: &str) -> i64 {
    app.db()
        .with(|c| c.query_row(sql, [], |r| r.get(0)).unwrap())
}

async fn post(app: &TestApp, path: &str, body: Value) -> (u16, Value) {
    let r = app.owner().api(Method::POST, path, Some(body)).await;
    (r.status.as_u16(), r.json())
}

async fn next(app: &TestApp, exclude: Option<i64>) -> Value {
    let path = match exclude {
        Some(id) => format!("/api/questions/next?exclude={id}"),
        None => "/api/questions/next".to_string(),
    };
    let r = app.owner().api(Method::GET, &path, None).await;
    assert_eq!(r.status, 200);
    r.json()["question"].clone()
}

fn first_question(app: &TestApp) -> i64 {
    count(app, "SELECT min(id) FROM questions")
}

#[test]
fn seed_file_is_valid() {
    let seed = include_str!("../seeds/questions.txt");
    let lines: Vec<&str> = seed.lines().collect();
    assert!(lines.len() >= 300, "only {} lines", lines.len());
    let unique: HashSet<&str> = lines.iter().copied().collect();
    assert_eq!(unique.len(), lines.len(), "duplicate seed lines");
    for l in lines {
        assert!(!l.trim().is_empty());
        assert_eq!(l, l.trim());
        assert!(l.chars().count() <= 255, "too long: {l}");
    }
}

#[test]
fn seed_load_is_idempotent() {
    let app = TestApp::new();
    let n = count(&app, "SELECT count(*) FROM questions WHERE builtin = 1");
    assert!(n >= 300);
    comedy_is_art::features::questions::startup(&app.state);
    comedy_is_art::features::questions::startup(&app.state);
    assert_eq!(
        count(&app, "SELECT count(*) FROM questions WHERE builtin = 1"),
        n
    );
}

#[tokio::test]
async fn seed_keeps_retired_state() {
    let app = TestApp::new();
    let id = first_question(&app);
    let (s, _) = post(&app, &format!("/api/questions/{id}/retire"), json!({})).await;
    assert_eq!(s, 200);
    comedy_is_art::features::questions::startup(&app.state);
    assert_eq!(
        count(
            &app,
            &format!("SELECT count(*) FROM questions WHERE id = {id} AND retired_at IS NOT NULL")
        ),
        1
    );
}

#[tokio::test]
async fn pages_render() {
    let app = TestApp::new();
    let r = app.owner().get("/inspiration/questions").await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("0 of 3 answered today"));
    assert_eq!(
        app.owner()
            .get("/inspiration/questions/manage")
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn log_save() {
    let app = TestApp::new();
    let q = first_question(&app);
    let (s, v) = post(
        &app,
        "/api/questions/answers",
        json!({"question_id": q, "text": " my answer ", "save": "log"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(v["answered_today"], 1);
    assert_eq!(count(&app, "SELECT count(*) FROM answers"), 1);
    assert_eq!(count(&app, "SELECT count(*) FROM stickies"), 0);
    assert_eq!(count(&app, "SELECT count(*) FROM pitches"), 0);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM answers WHERE text = 'my answer' AND promoted_to IS NULL
             AND length(question_text) > 0"
        ),
        1
    );
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM activity WHERE kind = 'answer_saved'"
        ),
        1
    );
    let page = app.owner().get("/inspiration/questions").await.body;
    assert!(page.contains("1 of 3 answered today"));
    assert!(page.contains("1 answer<"));
    assert!(page.contains("my answer"));
    assert!(page.contains("Make it an observation"));
}

#[tokio::test]
async fn observation_save() {
    let app = TestApp::new();
    let q = first_question(&app);
    let (s, _) = post(
        &app,
        "/api/questions/answers",
        json!({"question_id": q, "text": "obs text", "save": "observation"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM stickies s JOIN answers a ON a.id = s.source_answer_id
             WHERE s.kind = 'observation' AND s.col = 'observation' AND s.text = 'obs text'
               AND a.promoted_to = 'observation' AND a.sticky_id = s.id"
        ),
        1
    );
    assert_eq!(count(&app, "SELECT count(*) FROM pitches"), 0);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM activity WHERE kind IN ('answer_saved', 'sticky_added')"
        ),
        2
    );
}

#[tokio::test]
async fn idea_save() {
    let app = TestApp::new();
    let q = first_question(&app);
    let (s, _) = post(
        &app,
        "/api/questions/answers",
        json!({"question_id": q, "text": "idea text", "save": "idea"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM pitches p JOIN answers a ON a.id = p.source_answer_id
             WHERE p.col = 'ideas' AND p.text = 'idea text'
               AND a.promoted_to = 'idea' AND a.pitch_id = p.id"
        ),
        1
    );
    assert_eq!(count(&app, "SELECT count(*) FROM stickies"), 0);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM activity WHERE kind IN ('answer_saved', 'pitch_added')"
        ),
        2
    );
}

#[tokio::test]
async fn promote_once_only() {
    let app = TestApp::new();
    let q = first_question(&app);
    let (_, v) = post(
        &app,
        "/api/questions/answers",
        json!({"question_id": q, "text": "later", "save": "log"}),
    )
    .await;
    let id = v["id"].as_i64().unwrap();
    let path = format!("/api/questions/answers/{id}/promote");
    let (s, _) = post(&app, &path, json!({"to": "observation"})).await;
    assert_eq!(s, 200);
    assert_eq!(count(&app, "SELECT count(*) FROM stickies"), 1);
    let (s, _) = post(&app, &path, json!({"to": "observation"})).await;
    assert_eq!(s, 409);
    let (s, _) = post(&app, &path, json!({"to": "idea"})).await;
    assert_eq!(s, 409);
    assert_eq!(count(&app, "SELECT count(*) FROM stickies"), 1);
    assert_eq!(count(&app, "SELECT count(*) FROM pitches"), 0);

    let (_, v) = post(
        &app,
        "/api/questions/answers",
        json!({"question_id": q, "text": "second", "save": "log"}),
    )
    .await;
    let id2 = v["id"].as_i64().unwrap();
    let (s, _) = post(
        &app,
        &format!("/api/questions/answers/{id2}/promote"),
        json!({"to": "idea"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        count(&app, "SELECT count(*) FROM pitches WHERE col = 'ideas'"),
        1
    );
    let (s, _) = post(
        &app,
        &format!("/api/questions/answers/{id2}/promote"),
        json!({"to": "bogus"}),
    )
    .await;
    assert_eq!(s, 422);
    let (s, _) = post(
        &app,
        "/api/questions/answers/99999/promote",
        json!({"to": "idea"}),
    )
    .await;
    assert_eq!(s, 404);
}

#[tokio::test]
async fn limits_and_validation() {
    let app = TestApp::new();
    let q = first_question(&app);
    let save =
        |text: String, kind: &'static str| json!({"question_id": q, "text": text, "save": kind});
    let (s, _) = post(&app, "/api/questions/answers", save("   ".into(), "log")).await;
    assert_eq!(s, 422);
    let (s, _) = post(
        &app,
        "/api/questions/answers",
        save("a".repeat(1001), "log"),
    )
    .await;
    assert_eq!(s, 422);
    let (s, _) = post(
        &app,
        "/api/questions/answers",
        save("a".repeat(1000), "log"),
    )
    .await;
    assert_eq!(s, 200);
    let (s, _) = post(&app, "/api/questions/answers", save("x".into(), "nope")).await;
    assert_eq!(s, 422);
    let (s, _) = post(
        &app,
        "/api/questions/answers",
        json!({"question_id": 999_999, "text": "x", "save": "log"}),
    )
    .await;
    assert_eq!(s, 404);
    assert_eq!(count(&app, "SELECT count(*) FROM answers"), 1);

    let (s, _) = post(&app, "/api/questions", json!({"text": "  "})).await;
    assert_eq!(s, 422);
    let (s, _) = post(&app, "/api/questions", json!({"text": "q".repeat(256)})).await;
    assert_eq!(s, 422);
    let (s, v) = post(&app, "/api/questions", json!({"text": "Why is the sky?"})).await;
    assert_eq!(s, 200);
    assert!(v["id"].as_i64().unwrap() > 0);
    let (s, _) = post(&app, "/api/questions", json!({"text": "Why is the sky?"})).await;
    assert_eq!(s, 409);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM questions WHERE builtin = 0 AND text = 'Why is the sky?'"
        ),
        1
    );
}

#[tokio::test]
async fn different_question_never_repeats() {
    let app = TestApp::new();
    let first = next(&app, None).await["id"].as_i64().unwrap();
    for _ in 0..40 {
        let q = next(&app, Some(first)).await;
        assert_ne!(q["id"].as_i64().unwrap(), first);
    }
    assert_eq!(count(&app, "SELECT count(*) FROM answers"), 0);
}

#[tokio::test]
async fn cycle_has_no_repeats_then_resets() {
    let app = TestApp::new();
    app.db().with(|c| {
        c.execute("UPDATE questions SET retired_at = '2026-01-01T00:00:00Z' WHERE id > (SELECT min(id) + 4 FROM questions)", [])
            .unwrap();
    });
    let mut seen = HashSet::new();

    for _ in 0..5 {
        let q = next(&app, None).await;
        let id = q["id"].as_i64().unwrap();
        assert!(seen.insert(id), "repeated within the cycle");
        let (s, _) = post(
            &app,
            "/api/questions/answers",
            json!({"question_id": id, "text": "a", "save": "log"}),
        )
        .await;
        assert_eq!(s, 200);
    }
    assert_eq!(seen.len(), 5);
    // everything answered: the cycle restarts and serves again
    let q = next(&app, None).await;
    assert!(seen.contains(&q["id"].as_i64().unwrap()));
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM settings WHERE key = 'question_cycle_started_at'"
        ),
        1
    );

    // after the reset only a fresh cycle is in play: answering one removes it again
    let id = q["id"].as_i64().unwrap();
    post(
        &app,
        "/api/questions/answers",
        json!({"question_id": id, "text": "a", "save": "log"}),
    )
    .await;
    for _ in 0..20 {
        let n = next(&app, None).await;
        assert_ne!(n["id"].as_i64().unwrap(), id);
    }
}

#[tokio::test]
async fn retired_never_served_and_restorable() {
    let app = TestApp::new();
    app.db().with(|c| {
        c.execute(
            "UPDATE questions SET retired_at = '2026-01-01T00:00:00Z'",
            [],
        )
        .unwrap();
    });
    assert!(next(&app, None).await.is_null());
    let page = app.owner().get("/inspiration/questions").await.body;
    assert!(page.contains("no active questions"));

    let id = first_question(&app);
    let (s, _) = post(&app, &format!("/api/questions/{id}/restore"), json!({})).await;
    assert_eq!(s, 200);
    for _ in 0..10 {
        assert_eq!(next(&app, None).await["id"].as_i64().unwrap(), id);
    }
    let (s, _) = post(&app, &format!("/api/questions/{id}/retire"), json!({})).await;
    assert_eq!(s, 200);
    assert!(next(&app, None).await.is_null());
    let (s, _) = post(&app, "/api/questions/999999/retire", json!({})).await;
    assert_eq!(s, 404);
    let manage = app.owner().get("/inspiration/questions/manage").await.body;
    assert!(manage.contains("Restore"));
}

#[tokio::test]
async fn requires_owner() {
    let app = TestApp::new();
    for path in [
        "/inspiration",
        "/inspiration/questions",
        "/inspiration/questions/manage",
        "/inspiration/words",
    ] {
        assert!(app.anon().get(path).await.redirects_to("/signin"), "{path}");
    }
    let r = app
        .anon()
        .api(
            Method::POST,
            "/api/questions/answers",
            Some(json!({"question_id": 1, "text": "x", "save": "log"})),
        )
        .await;
    assert!(r.is_denied());
    let r = app
        .anon()
        .api(Method::GET, "/api/questions/next", None)
        .await;
    assert!(r.is_denied());
    assert_eq!(count(&app, "SELECT count(*) FROM answers"), 0);
}

// ------------------------------------------------------------------ inspiration

#[tokio::test]
async fn old_urls_redirect() {
    let app = TestApp::new();
    let o = app.owner();
    assert!(o
        .get("/questions")
        .await
        .redirects_to("/inspiration/questions"));
    assert!(o
        .get("/questions/manage")
        .await
        .redirects_to("/inspiration/questions/manage"));
}

#[tokio::test]
async fn mode_cookie_drives_the_index_redirect() {
    let app = TestApp::new();
    let o = app.owner();
    assert!(o
        .get("/inspiration")
        .await
        .redirects_to("/inspiration/questions"));
    let r = o.get("/inspiration/words").await;
    assert_eq!(r.status, 200);
    assert!(r
        .header("set-cookie")
        .unwrap()
        .starts_with("cia_inspiration=words"));
    let r = o.get("/inspiration/questions").await;
    assert!(r
        .header("set-cookie")
        .unwrap()
        .starts_with("cia_inspiration=questions"));
    // A request carrying the cookie goes to that mode.
    let r = o
        .request(
            axum::http::Request::builder()
                .uri("/inspiration")
                .header("cookie", "cia_inspiration=words")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert!(r.redirects_to("/inspiration/words"));
}

#[tokio::test]
async fn pages_share_the_heading_and_nav_says_inspiration() {
    let app = TestApp::new();
    let words = app.owner().get("/inspiration/words").await.body;
    let qs = app.owner().get("/inspiration/questions").await.body;
    for body in [&words, &qs] {
        assert!(body.contains(">Inspiration</h1>"));
        assert!(body.contains("id=\"insp-modes\""));
        assert!(body.contains("href=\"/inspiration\" class=\"on\""));
    }
    assert!(words.contains("<span data-ui=\"dropdown-label\" data-ui-kind=\"shared\">Random words</span><span aria-hidden=\"true\" data-ui=\"dropdown-caret\" data-ui-kind=\"shared\">▾"));
    assert!(qs.contains("<span data-ui=\"dropdown-label\" data-ui-kind=\"shared\">Questions</span><span aria-hidden=\"true\" data-ui=\"dropdown-caret\" data-ui-kind=\"shared\">▾"));
    assert!(words.contains("id=\"word-a\"") && words.contains("id=\"word-b\""));
    assert!(words.contains("id=\"w-form\"") && words.contains("data-kind=\"joke\""));
    assert!(words.contains("maxlength=\"1000\""));
}

#[test]
fn words_seed_is_valid() {
    let seed = include_str!("../seeds/words.txt");
    let lines: Vec<&str> = seed.lines().collect();
    assert!(lines.len() >= 1500, "only {} words", lines.len());
    let unique: HashSet<&str> = lines.iter().copied().collect();
    assert_eq!(unique.len(), lines.len(), "duplicate words");
    for l in lines {
        assert!(
            !l.is_empty() && l.chars().all(|c| c.is_ascii_lowercase()),
            "bad word {l:?}"
        );
    }
}

#[tokio::test]
async fn words_api_picks_two_distinct_seed_words() {
    let app = TestApp::new();
    let seed: HashSet<&str> = include_str!("../seeds/words.txt").lines().collect();
    for _ in 0..30 {
        let r = app
            .owner()
            .api(Method::GET, "/api/inspiration/words", None)
            .await;
        assert_eq!(r.status, 200);
        let w = r.json()["words"].clone();
        let (a, b) = (w[0].as_str().unwrap(), w[1].as_str().unwrap());
        assert_ne!(a, b);
        assert!(seed.contains(a) && seed.contains(b));
    }
}

#[tokio::test]
async fn words_api_honours_not() {
    let app = TestApp::new();
    let all: Vec<&str> = include_str!("../seeds/words.txt").lines().collect();
    // Exclude all but two words: the only possible answer is those two.
    let keep: HashSet<&str> = [all[0], all[1]].into();
    let not = all[2..].join(",");
    for _ in 0..5 {
        let r = app
            .owner()
            .api(
                Method::GET,
                &format!("/api/inspiration/words?not={not}"),
                None,
            )
            .await;
        assert_eq!(r.status, 200);
        let w = r.json()["words"].clone();
        let got: HashSet<&str> = [w[0].as_str().unwrap(), w[1].as_str().unwrap()].into();
        assert_eq!(got, keep);
    }
}

#[tokio::test]
async fn words_api_requires_owner() {
    let app = TestApp::new();
    let r = app
        .anon()
        .api(Method::GET, "/api/inspiration/words", None)
        .await;
    assert!(r.is_denied());
}

#[tokio::test]
async fn saving_from_words_makes_a_sticky_and_no_answer() {
    let app = TestApp::new();
    let r = app
        .owner()
        .api(
            Method::POST,
            "/api/standup/stickies",
            Some(json!({"kind": "joke", "text": "a pear walks into a bar"})),
        )
        .await;
    assert_eq!(r.status, 200);
    assert!(app
        .owner()
        .get("/ideas")
        .await
        .body
        .contains("a pear walks into a bar"));
    assert_eq!(count(&app, "SELECT count(*) FROM answers"), 0);
    let home = app.owner().get("/").await.body;
    assert!(home.contains("0 of 3 answered"));
}
