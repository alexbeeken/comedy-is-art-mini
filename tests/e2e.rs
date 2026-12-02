//! End-to-end smoke test (issue #27): one owner and three guests walk the whole app on a
//! fresh database, through the real router and middleware, signing in with real codes.
//!
//! fresh DB → setup → sign in → add ideas → move to Joke → save a cut → answer a question
//! as observation and as idea → pitch to Ready → start draft → save a script with a cue →
//! finalize → add to a show → create each guest code → each guest sees exactly what it
//! should → cowriter submits comments → owner sees the session → timer start/stop →
//! calendar and Home show the day's numbers.

use axum::http::{Method, StatusCode};
use chrono::{Local, Timelike};
use comedy_is_art::core::testing::{Client, TestApp, TestResponse};
use comedy_is_art::core::time;
use comedy_is_art::features::auth::{format_setup_code, SETUP_CODE_TTL};
use serde_json::{json, Value};

/// The raw `cia_session` token a response sets, if any.
fn session_token(res: &TestResponse) -> Option<String> {
    res.headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|c| c.strip_prefix("cia_session="))
        .map(|c| c.split(';').next().unwrap_or("").to_string())
        .filter(|t| !t.is_empty())
}

fn signed_in(app: &TestApp, token: String) -> Client {
    let mut c = app.anon();
    c.cookie = Some(token);
    c
}

/// Signs in on `/signin` with a code and returns the client and where it was sent.
async fn sign_in(app: &TestApp, code: &str) -> (Client, String) {
    let res = app.anon().post_form("/signin", &[("code", code)]).await;
    assert!(
        res.status.is_redirection(),
        "sign-in failed: {}",
        res.status
    );
    let to = res.location().unwrap_or("").to_string();
    let token = session_token(&res).expect("session cookie");
    (signed_in(app, token), to)
}

async fn ok_json(c: &Client, method: Method, path: &str, body: Option<Value>) -> Value {
    let res = c.api(method.clone(), path, body).await;
    assert!(
        res.status.is_success(),
        "{method} {path}: {} {}",
        res.status,
        res.body
    );
    if res.body.is_empty() {
        Value::Null
    } else {
        res.json()
    }
}

async fn page(c: &Client, path: &str) -> String {
    let res = c.get(path).await;
    assert_eq!(res.status, StatusCode::OK, "GET {path}: {}", res.body);
    res.body
}

fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap_or_else(|| panic!("no id in {v}"))
}

const SCRIPT: &str = "INT. LAUNDROMAT - NIGHT\n\nMaud folds a single sock.\n\nMAUD\nThis one has seen things.\n\n[[CUE: Dryer buzzes]]\n\nRON\n(whispering)\nDon't let it hear you.\n\nMAUD\nToo late.\n";

#[tokio::test]
async fn whole_app_end_to_end() {
    // ------------------------------------------------------------ setup and sign-in
    let app = TestApp::empty();
    let anon = app.anon();
    assert!(anon.get("/").await.redirects_to("/setup"));
    assert!(anon.get("/signin").await.redirects_to("/setup"));
    assert_eq!(anon.get("/setup").await.status, StatusCode::OK);

    let setup_code = app.state.auth.issue_setup_code(SETUP_CODE_TTL);
    let res = anon
        .post_form("/setup", &[("code", &format_setup_code(&setup_code))])
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    let long_code = res
        .body
        .match_indices("cia_")
        .map(|(i, _)| &res.body[i..])
        .find_map(|s| {
            let code: String = s
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            (code.len() == 47).then_some(code)
        })
        .expect("long code shown once");
    // Setup is gone for good, and the setup code is spent.
    assert_eq!(anon.get("/setup").await.status, StatusCode::NOT_FOUND);
    assert!(anon.get("/").await.redirects_to("/signin"));

    let (owner, to) = sign_in(&app, &long_code).await;
    assert_eq!(to, "/");
    let home = page(&owner, "/").await;
    assert!(home.contains("0 of 3 answered"), "fresh home");

    // ------------------------------------------------------------ stand-up
    let mut stickies = Vec::new();
    for text in [
        "Laundromats are where socks go to retire",
        "Self checkout makes me the employee",
        "My phone knows I'm sad before I do",
    ] {
        let s = ok_json(
            &owner,
            Method::POST,
            "/api/standup/stickies",
            Some(json!({ "kind": "observation", "text": text })),
        )
        .await;
        stickies.push(id(&s));
    }
    let ideas = page(&owner, "/ideas").await;
    assert!(ideas.contains("Self checkout makes me the employee"));

    let joke = stickies[1];
    ok_json(
        &owner,
        Method::POST,
        &format!("/api/standup/stickies/{joke}/move"),
        Some(json!({ "col": "joke" })),
    )
    .await;
    let long = "Self checkout makes me the employee, except I pay them, and the machine still yells at me about an unexpected item in the bagging area like I brought a date";
    ok_json(
        &owner,
        Method::PUT,
        &format!("/api/standup/stickies/{joke}/text"),
        Some(json!({ "text": long })),
    )
    .await;
    // The cut keeps fewer words.
    let cut = ok_json(
        &owner,
        Method::PUT,
        &format!("/api/standup/stickies/{joke}/text"),
        Some(json!({ "text": "Self checkout: I pay them to yell at me." })),
    )
    .await;
    assert_eq!(cut["words"], 9);
    let board = page(&owner, "/standup/board").await;
    assert!(board.contains("I pay them to yell at me."));

    // ------------------------------------------------------------ questions
    let mut saved_pitch_text = String::new();
    for save in ["observation", "idea"] {
        let q = ok_json(&owner, Method::GET, "/api/questions/next", None).await;
        let qid = q["question"]["id"].as_i64().expect("a question");
        let text = format!("Answer saved as {save}");
        let r = ok_json(
            &owner,
            Method::POST,
            "/api/questions/answers",
            Some(json!({ "question_id": qid, "text": text, "save": save })),
        )
        .await;
        assert_eq!(r["promoted_to"], save);
        if save == "idea" {
            saved_pitch_text = text;
        }
    }
    assert!(page(&owner, "/ideas")
        .await
        .contains("Answer saved as observation"));
    assert!(page(&owner, "/sketch/board")
        .await
        .contains(&saved_pitch_text));

    // ------------------------------------------------------------ idea to script
    let script = id(&ok_json(
        &owner,
        Method::POST,
        "/api/sketch/notes",
        Some(json!({ "text": "Haunted laundromat" })),
    )
    .await);
    // Moved to Legs, the note is a script (title = its first line).
    ok_json(
        &owner,
        Method::POST,
        &format!("/api/scripts/{script}/move"),
        Some(json!({ "col": "legs" })),
    )
    .await;
    let saved = ok_json(
        &owner,
        Method::PUT,
        &format!("/api/scripts/{script}"),
        Some(json!({ "body": SCRIPT, "base_version": 1 })),
    )
    .await;
    assert_eq!(saved["version"], 2);
    // A stale tab cannot overwrite it.
    let stale = owner
        .api(
            Method::PUT,
            &format!("/api/scripts/{script}"),
            Some(json!({ "body": "gone", "base_version": 1 })),
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    let modal = page(&owner, &format!("/sketch/scripts/{script}/modal")).await;
    assert!(modal.contains("Haunted laundromat"));
    let print = page(&owner, &format!("/sketch/scripts/{script}/print")).await;
    assert!(print.contains("Dryer buzzes"));

    for col in ["drafts", "ready"] {
        ok_json(
            &owner,
            Method::POST,
            &format!("/api/scripts/{script}/move"),
            Some(json!({ "col": col })),
        )
        .await;
    }
    let finalized: String = app.db().with(|c| {
        c.query_row(
            "SELECT finalized_day FROM scripts WHERE id = ?1",
            [script],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(finalized, time::today());

    // A second script that stays a draft: guests of the show must not see it.
    let draft = id(&ok_json(
        &owner,
        Method::POST,
        "/api/sketch/notes",
        Some(json!({ "text": "Unfinished business" })),
    )
    .await);
    ok_json(
        &owner,
        Method::POST,
        &format!("/api/scripts/{draft}/move"),
        Some(json!({ "col": "legs" })),
    )
    .await;

    // ------------------------------------------------------------ show
    let show = id(&ok_json(
        &owner,
        Method::POST,
        "/api/shows",
        Some(json!({ "name": "Winter showcase", "show_day": time::today() })),
    )
    .await);
    for s in [script, draft] {
        ok_json(
            &owner,
            Method::POST,
            &format!("/api/shows/{show}/scripts"),
            Some(json!({ "script_id": s })),
        )
        .await;
    }
    let tech_view = page(&owner, &format!("/sketch/shows/{show}/tech")).await;
    assert!(tech_view.contains("Dryer buzzes"));

    // ------------------------------------------------------------ guest codes
    let tech_code = ok_json(
        &owner,
        Method::POST,
        "/api/guests",
        Some(json!({ "kind": "tech", "show_id": show })),
    )
    .await;
    let cast_code = ok_json(
        &owner,
        Method::POST,
        "/api/guests",
        Some(json!({
            "kind": "cast", "show_id": show, "label": "Sam",
            "parts": [{ "script_id": script, "part": "MAUD" }],
        })),
    )
    .await;
    let cowriter_code = ok_json(
        &owner,
        Method::POST,
        "/api/guests",
        Some(json!({ "kind": "cowriter", "script_ids": [script, draft] })),
    )
    .await;
    // Codes are shown once and stored only as hashes.
    for c in [&tech_code, &cast_code, &cowriter_code] {
        let code = c["code"].as_str().unwrap();
        assert!(code.starts_with("cg_") && code.len() == 43);
        let listed = page(&owner, "/sketch/guests").await;
        assert!(!listed.contains(code));
    }

    let (tech, to) = sign_in(&app, tech_code["code"].as_str().unwrap()).await;
    assert_eq!(to, "/g");
    let (cast, _) = sign_in(&app, cast_code["code"].as_str().unwrap()).await;
    let (cowriter, _) = sign_in(&app, cowriter_code["code"].as_str().unwrap()).await;

    // Tech: the finalized script and the tech view of its own show, nothing else.
    let g = page(&tech, "/g").await;
    assert!(g.contains("Haunted laundromat"));
    assert!(!g.contains("Unfinished business"));
    assert!(g.contains(&format!("/g/shows/{show}/tech")));
    assert!(page(&tech, &format!("/g/shows/{show}/tech"))
        .await
        .contains("Dryer buzzes"));
    assert!(page(&tech, &format!("/g/scripts/{script}"))
        .await
        .contains("This one has seen things."));
    assert_eq!(
        tech.get(&format!("/g/scripts/{draft}")).await.status,
        StatusCode::NOT_FOUND
    );
    assert!(!tech
        .get(&format!("/g/scripts/{script}/memorize"))
        .await
        .status
        .is_success());
    assert!(!tech
        .get(&format!("/g/scripts/{script}/comment"))
        .await
        .status
        .is_success());

    // Cast: the finalized script and its memorizer with the default part, no tech view.
    let g = page(&cast, "/g").await;
    assert!(g.contains("Haunted laundromat"));
    assert!(!g.contains("Unfinished business"));
    let mem = page(&cast, &format!("/g/scripts/{script}/memorize")).await;
    assert!(mem.contains("MAUD"));
    let lines = ok_json(
        &cast,
        Method::GET,
        &format!("/api/memorizer/{script}/lines"),
        None,
    )
    .await;
    assert_eq!(lines["lines"][0]["text"], "This one has seen things.");
    assert!(!cast
        .get(&format!("/g/shows/{show}/tech"))
        .await
        .status
        .is_success());
    assert!(cast
        .api(
            Method::PUT,
            &format!("/api/memorizer/{script}/progress"),
            Some(json!({ "part": "MAUD", "target": 1, "chunk": 0 })),
        )
        .await
        .is_denied());

    // Cowriter: both picked scripts, any stage, as frozen copies; no show.
    let g = page(&cowriter, "/g").await;
    assert!(g.contains("Haunted laundromat"));
    assert!(g.contains("Unfinished business"));
    assert!(!g.contains("/tech"));
    let comment_page = page(&cowriter, &format!("/g/scripts/{script}/comment")).await;
    assert!(comment_page.contains("Comments will be lost forever"));
    assert!(comment_page.contains("Version 2"));
    assert!(!cowriter
        .get(&format!("/g/shows/{show}/tech"))
        .await
        .status
        .is_success());

    // The owner edits after the code was made; the cowriter still sees version 2.
    ok_json(
        &owner,
        Method::PUT,
        &format!("/api/scripts/{script}"),
        Some(json!({ "body": format!("{SCRIPT}\nRON\nNew ending.\n"), "base_version": 2 })),
    )
    .await;
    assert!(!page(&cowriter, &format!("/g/scripts/{script}"))
        .await
        .contains("New ending."));

    // No guest reaches any owner page or API.
    for guest in [&tech, &cast, &cowriter] {
        for path in ["/", "/sketch/scripts", "/settings", "/sketch/guests"] {
            assert!(guest.get(path).await.redirects_to("/g"), "{path}");
        }
        assert!(guest.get("/api/timer").await.is_denied());
    }

    // ------------------------------------------------------------ comments
    let submitted = ok_json(
        &cowriter,
        Method::POST,
        "/api/g/comments",
        Some(json!({
            "author": "Sam",
            "comments": [
                { "script_id": script, "quote": "This one has seen things.",
                  "start_offset": 49, "end_offset": 74, "text": "Funnier as a whisper" },
                { "script_id": draft, "quote": "Unfinished", "start_offset": 0,
                  "end_offset": 10, "text": "Needs a button" },
            ],
        })),
    )
    .await;
    assert_eq!(submitted["count"], 2);
    // Tech and cast cannot comment.
    for g in [&tech, &cast] {
        let r = g
            .api(
                Method::POST,
                "/api/g/comments",
                Some(json!({ "comments": [{ "script_id": script, "quote": "x",
                    "start_offset": 0, "end_offset": 1, "text": "x" }] })),
            )
            .await;
        assert!(r.is_denied(), "{}", r.status);
    }

    let comments = page(&owner, &format!("/sketch/scripts/{script}/comments")).await;
    assert!(comments.contains("Sam"));
    assert!(comments.contains("Funnier as a whisper"));
    assert!(comments.contains("on version 2"));
    assert!(comments.contains("Your script has changed since this version"));
    assert!(
        !comments.contains("Needs a button"),
        "other script's comment"
    );
    let count = ok_json(
        &owner,
        Method::GET,
        &format!("/api/scripts/{script}/comments/count"),
        None,
    )
    .await;
    assert_eq!(count["count"], 1);

    // Revoking a code ends its session at once.
    ok_json(
        &owner,
        Method::POST,
        &format!("/api/guests/{}/revoke", id(&tech_code)),
        None,
    )
    .await;
    assert!(tech.get("/g").await.redirects_to("/signin"));
    let r = app
        .anon()
        .post_form("/signin", &[("code", tech_code["code"].as_str().unwrap())])
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    // ------------------------------------------------------------ timer
    let started = ok_json(
        &owner,
        Method::POST,
        "/api/timer/start",
        Some(json!({ "focus": "sketch" })),
    )
    .await;
    assert_eq!(started["running"]["focus"], "sketch");
    // Pretend the session began a while ago (never before local midnight).
    let since_midnight = i64::from(Local::now().num_seconds_from_midnight());
    let back = (since_midnight - 5).clamp(0, 25 * 60);
    app.db().with(|c| {
        c.execute(
            "UPDATE timer_sessions SET started_at = ?1 WHERE ended_at IS NULL",
            [time::fmt_utc(
                chrono::Utc::now() - chrono::Duration::seconds(back),
            )],
        )
        .unwrap();
    });
    ok_json(&owner, Method::POST, "/api/timer/heartbeat", None).await;
    let stopped = ok_json(&owner, Method::POST, "/api/timer/stop", None).await;
    assert!(stopped["running"].is_null());
    let secs = stopped["today_seconds"].as_i64().unwrap();
    assert!(secs >= back, "{secs} < {back}");
    assert_eq!(stopped["by_focus"]["sketch"], secs);

    // ------------------------------------------------------------ Home and calendar
    let home = page(&owner, "/").await;
    assert!(home.contains("2 of 3 answered"), "home answers");
    assert!(
        home.contains(&format!("{}:{:02} so far today", secs / 60, secs % 60)),
        "home minutes"
    );
    assert!(home.contains("Stand-up: 3 observations, 1 joke, 0 tightened."));
    assert!(home.contains("Sketch: 1 idea, 1 script in draft, 1 ready."));

    let day = page(&owner, &format!("/calendar/day/{}", time::today())).await;
    assert!(!day.contains("No timer sessions."));
    assert!(
        day.contains(&format!("Sessions · {} min", secs / 60)),
        "{day}"
    );
    for line in [
        "4 stickies added to Ideas",
        "2 answers saved",
        "3 pitches added",
        "2 scripts started",
        "1 script edited",
        "1 script finalized",
    ] {
        assert!(day.contains(line), "calendar lacks {line:?}");
    }
    // The month grid carries today's minutes in its bar.
    let month = page(&owner, "/calendar").await;
    assert!(month.contains(&format!("data-day=\"{}\"", time::today())));

    // ------------------------------------------------------------ sign out
    let res = owner.post_form("/signout", &[]).await;
    assert!(res.redirects_to("/signin"));
    assert!(owner.get("/").await.redirects_to("/signin"));
}
