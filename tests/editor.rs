//! Script editor: modal, save (limits, versions, days, activity), print, export, auth.

use axum::http::{Method, StatusCode};
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::fountain::{self, ElementKind};
use comedy_is_art::core::testing::TestApp;
use comedy_is_art::core::time;
use serde_json::json;

/// What `serialize` in static/js/editor.js writes for SAMPLE in tests/js/editor.test.mjs.
const SAMPLE: &str = "INT. COMMUNITY CENTER - NIGHT

[[CUE: Lights up on the circle]]

A circle of folding chairs. DANA, 40s, grips her cup.

DANA
Hi. I’m Dana. On Tuesday a man waved at me.
(beat)
He was waving at a bus.

[[CUE: Sound: a bus pulling away, off left]]

@Group
(in unison)
Hi, Dana.

BANG

!INT. is not a heading here

!!Exclaims first

.The parking lot

CUT TO:

>Smash cut

GREG (V.O.)
[[CUE: Blackout]]
And the hand?

@not a character

[[CUE: ]]
";

fn scalar<T: rusqlite::types::FromSql>(app: &TestApp, sql: &str, id: i64) -> T {
    app.db()
        .with(|c| c.query_row(sql, [id], |r| r.get(0)).unwrap())
}

async fn put(
    app: &TestApp,
    id: i64,
    body: serde_json::Value,
) -> comedy_is_art::core::testing::TestResponse {
    app.owner()
        .api(Method::PUT, &format!("/api/scripts/{id}"), Some(body))
        .await
}

#[test]
fn server_parser_agrees_with_editor_output() {
    use ElementKind::*;
    let got: Vec<(ElementKind, String)> = fountain::parse(SAMPLE)
        .into_iter()
        .map(|e| (e.kind, e.text))
        .collect();
    let want = [
        (Scene, "INT. COMMUNITY CENTER - NIGHT"),
        (Cue, "Lights up on the circle"),
        (
            Action,
            "A circle of folding chairs. DANA, 40s, grips her cup.",
        ),
        (Character, "DANA"),
        (Dialogue, "Hi. I’m Dana. On Tuesday a man waved at me."),
        (Parenthetical, "(beat)"),
        (Dialogue, "He was waving at a bus."),
        (Cue, "Sound: a bus pulling away, off left"),
        (Character, "Group"),
        (Parenthetical, "(in unison)"),
        (Dialogue, "Hi, Dana."),
        (Action, "BANG"),
        (Action, "INT. is not a heading here"),
        (Action, "!Exclaims first"),
        (Scene, "The parking lot"),
        (Transition, "CUT TO:"),
        (Transition, "Smash cut"),
        (Character, "GREG (V.O.)"),
        (Cue, "Blackout"),
        (Dialogue, "And the hand?"),
        (Action, "@not a character"),
        (Cue, ""),
    ];
    let want: Vec<(ElementKind, String)> = want.iter().map(|(k, t)| (*k, t.to_string())).collect();
    assert_eq!(got, want);
}

#[tokio::test]
async fn modal_shows_header_types_page_and_actions() {
    let app = TestApp::new();
    let id = app.add_script("Wavers <anonymous>", "middle", SAMPLE);
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/modal"))
        .await;
    assert_eq!(r.status, 200);
    for s in [
        "Wavers ",
        "Drafts hell · edited on 0 days · 1 page",
        "data-save-status",
        ">Scene<",
        ">Action<",
        ">Character<",
        ">Dialogue<",
        ">Parenthetical<",
        ">Transition<",
        "cuechip",
        "contenteditable=\"true\"",
        "Print",
        "Export",
        "Full screen",
        "Comments (0)",
        "Close",
        "data-max=\"255\"",
    ] {
        assert!(r.body.contains(s), "missing {s}");
    }
    assert!(r.body.contains("[[CUE: Lights up on the circle]]"));
    assert!(!r.body.contains("<script"));
    assert!(!r.body.contains("style=\""));
    assert_eq!(
        app.owner().get("/sketch/scripts/999/modal").await.status,
        404
    );
}

#[tokio::test]
async fn save_bumps_version_counts_day_once_and_logs() {
    let app = TestApp::new();
    let id = app.add_script("T", "first", "");
    let r = put(&app, id, json!({ "body": SAMPLE, "base_version": 1 })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let j = r.json();
    assert_eq!(j["version"], 2);
    assert_eq!(j["days"], 1);
    assert_eq!(j["pages"], 1);
    let body: String = scalar(&app, "SELECT body FROM scripts WHERE id = ?1", id);
    assert_eq!(body, SAMPLE);

    let r = put(
        &app,
        id,
        json!({ "title": "  New title ", "body": "x", "base_version": 2 }),
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["version"], 3);
    assert_eq!(r.json()["days"], 1, "same day counts once");
    let title: String = scalar(&app, "SELECT title FROM scripts WHERE id = ?1", id);
    assert_eq!(title, "New title");
    let days: i64 = scalar(
        &app,
        "SELECT count(*) FROM script_days WHERE script_id = ?1",
        id,
    );
    assert_eq!(days, 1);
    let day: String = scalar(&app, "SELECT day FROM script_days WHERE script_id = ?1", id);
    assert_eq!(day, time::today());
    let logged: i64 = scalar(
        &app,
        "SELECT count(*) FROM activity WHERE kind = 'script_edited' AND ref_id = ?1",
        id,
    );
    assert_eq!(logged, 1);
}

#[tokio::test]
async fn stale_version_is_409_and_does_not_overwrite() {
    let app = TestApp::new();
    let id = app.add_script("T", "first", "original");
    assert_eq!(
        put(&app, id, json!({ "body": "tab one", "base_version": 1 }))
            .await
            .status,
        200
    );
    let r = put(&app, id, json!({ "body": "tab two", "base_version": 1 })).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(r.json()["error"].as_str().unwrap().contains("another tab"));
    let body: String = scalar(&app, "SELECT body FROM scripts WHERE id = ?1", id);
    assert_eq!(body, "tab one");
    let v: i64 = scalar(&app, "SELECT version FROM scripts WHERE id = ?1", id);
    assert_eq!(v, 2);
}

#[tokio::test]
async fn ready_scripts_count_days_and_title_only_saves_do_not() {
    let app = TestApp::new();
    let id = app.add_script("T", "final", "");
    // a rename alone is not a script text edit
    let r = put(
        &app,
        id,
        json!({ "body": "", "title": "T2", "base_version": 1 }),
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["days"], 0);
    // Ready scripts count edit days like the others (the badge is over the whole life)
    let r = put(&app, id, json!({ "body": "edit", "base_version": 2 })).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["days"], 1);
    assert_eq!(r.json()["version"], 3);
    let logged: i64 = scalar(
        &app,
        "SELECT count(*) FROM activity WHERE kind = 'script_edited' AND ref_id = ?1",
        id,
    );
    assert_eq!(logged, 1);
}

#[tokio::test]
async fn save_validates_limits() {
    let app = TestApp::new();
    let id = app.add_script("T", "first", "");
    let ok = "a".repeat(100_000);
    assert_eq!(
        put(&app, id, json!({ "body": ok, "base_version": 1 }))
            .await
            .status,
        200
    );
    let long = "é".repeat(100_001);
    let r = put(&app, id, json!({ "body": long, "base_version": 2 })).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.json()["error"].as_str().unwrap().contains("100,000"));

    let r = put(
        &app,
        id,
        json!({ "title": "x".repeat(256), "body": "", "base_version": 2 }),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = put(
        &app,
        id,
        json!({ "title": "   ", "body": "", "base_version": 2 }),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        put(
            &app,
            id,
            json!({ "title": "x".repeat(255), "body": "", "base_version": 2 })
        )
        .await
        .status,
        200
    );

    let cue = format!("[[CUE: {}]]", "c".repeat(256));
    let r = put(&app, id, json!({ "body": cue, "base_version": 3 })).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let cue = format!("[[CUE: {}]]", "c".repeat(255));
    assert_eq!(
        put(&app, id, json!({ "body": cue, "base_version": 3 }))
            .await
            .status,
        200
    );

    // Nothing failed above changed the version.
    let v: i64 = scalar(&app, "SELECT version FROM scripts WHERE id = ?1", id);
    assert_eq!(v, 4);
    assert_eq!(
        put(&app, 999, json!({ "body": "", "base_version": 1 }))
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn print_renders_pages_with_or_without_cues() {
    let app = TestApp::new();
    let id = app.add_script("Wavers", "middle", SAMPLE);
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/print?cues=1"))
        .await;
    assert_eq!(r.status, 200);
    for s in [
        "<h1 data-ui=\"print-title\" data-ui-kind=\"unique\">Wavers</h1>",
        "<p class=\"scene\" data-ui=\"script-line\" data-ui-kind=\"shared\" data-variant=\"scene\">INT. COMMUNITY CENTER - NIGHT</p>",
        "<p class=\"who\" data-ui=\"script-line\" data-ui-kind=\"shared\" data-variant=\"character\">DANA</p>",
        "<p class=\"cue\" data-ui=\"script-line\" data-ui-kind=\"shared\" data-variant=\"cue\"><b data-ui=\"script-cue-label\" data-ui-kind=\"shared\">Cue 1</b>Lights up on the circle</p>",
        "<p class=\"pn\" data-ui=\"print-page-number\" data-ui-kind=\"unique\">1.</p>",
        "css/script.css",
        "css/editor.css",
        "js/editor.js",
    ] {
        assert!(r.body.contains(s), "missing {s}");
    }
    assert!(!r.body.contains("style=\""));
    assert!(!r.body.contains("<script>"));
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/print?cues=0"))
        .await;
    assert_eq!(r.status, 200);
    assert!(!r.body.contains("class=\"cue\""));
    assert!(r.body.contains("Hi, Dana."));

    // A long script gets more numbered pages.
    let long = "Some action that goes on.\n\n".repeat(80);
    let id = app.add_script("Long", "first", &long);
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/print"))
        .await;
    assert!(r
        .body
        .contains("<p class=\"pn\" data-ui=\"print-page-number\" data-ui-kind=\"unique\">2.</p>"));
}

#[tokio::test]
async fn export_is_a_fountain_download() {
    let app = TestApp::new();
    let id = app.add_script("Support group!", "first", SAMPLE);
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/export.fountain"))
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        r.header("content-disposition"),
        Some("attachment; filename=\"support-group.fountain\"")
    );
    assert!(r.header("content-type").unwrap().starts_with("text/plain"));
    assert_eq!(r.body, format!("Title: Support group!\n\n{SAMPLE}"));
}

#[tokio::test]
async fn every_route_needs_the_owner() {
    let app = TestApp::new();
    let id = app.add_script("T", "final", "x");
    let guest = app.guest(GuestKind::Cowriter, None, &[id]);
    for c in [app.anon(), guest] {
        for path in [
            format!("/sketch/scripts/{id}/modal"),
            format!("/sketch/scripts/{id}/print"),
            format!("/sketch/scripts/{id}/export.fountain"),
        ] {
            assert!(c.get(&path).await.is_denied(), "{path}");
        }
        let r = c
            .api(
                Method::PUT,
                &format!("/api/scripts/{id}"),
                Some(json!({ "body": "hacked", "base_version": 1 })),
            )
            .await;
        assert!(r.is_denied());
    }
    let body: String = scalar(&app, "SELECT body FROM scripts WHERE id = ?1", id);
    assert_eq!(body, "x");
}

// ------------------------------------------------------------------ bits (issue #103)

const BIT: &str =
    "So I bought a plant.\nINT. this is not a heading\n\n[[CUE: Lights down]]\nIt died.\n";

fn make_bit(app: &TestApp, title: &str, stage: &str, body: &str) -> i64 {
    let id = app.add_script(title, stage, body);
    app.db().with(|c| {
        c.execute("UPDATE scripts SET is_bit = 1 WHERE id = ?1", [id])
            .unwrap()
    });
    id
}

#[tokio::test]
async fn modal_offers_script_or_bit_and_a_bit_is_a_textarea() {
    let app = TestApp::new();
    let id = app.add_script("Plants", "first", BIT);
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/modal"))
        .await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("data-form=\"script\""));
    assert!(r
        .body
        .contains("data-ed-form=\"script\" aria-pressed=\"true\""));
    assert!(r
        .body
        .contains("data-ed-form=\"bit\" aria-pressed=\"false\""));
    assert!(r.body.contains("contenteditable=\"true\""));
    assert!(!r.body.contains("data-ui=\"bit-text\""));

    let id = make_bit(&app, "Plants <b>", "first", BIT);
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/modal"))
        .await;
    assert_eq!(r.status, 200);
    for s in [
        "data-form=\"bit\"",
        "data-ed-form=\"script\" aria-pressed=\"false\"",
        "data-ed-form=\"bit\" aria-pressed=\"true\"",
        "value=\"Plants &#60;b&#62;\"",
        "Legs · edited on 0 days · 1 page",
        "data-save-status",
        "data-ui=\"bit-text\"",
        "data-max=\"100000\"",
        "data-ed-bitcue",
        "Add cue",
        "[[CUE: what happens]]",
        "Print",
        "Export",
        "Full screen",
        "Comments (0)",
        "Close",
    ] {
        assert!(r.body.contains(s), "missing {s}");
    }
    // the body goes in the textarea verbatim (escaped)
    assert!(r.body.contains("So I bought a plant.\nINT. this is not a heading\n\n[[CUE: Lights down]]\nIt died.\n</textarea>"));
    // no line types, no cue chip, no Courier page
    for s in [
        "cuechip",
        ">Scene<",
        "contenteditable",
        "data-ed-page",
        "data-ed-src",
    ] {
        assert!(!r.body.contains(s), "has {s}");
    }
    assert!(!r.body.contains("<script"));
    assert!(!r.body.contains("style=\""));
}

#[tokio::test]
async fn a_bit_saves_verbatim_and_its_cues_are_checked() {
    let app = TestApp::new();
    let id = make_bit(&app, "Plants", "first", "x");
    let r = put(&app, id, json!({ "body": BIT, "base_version": 1 })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["pages"], 1);
    let body: String = scalar(&app, "SELECT body FROM scripts WHERE id = ?1", id);
    assert_eq!(body, BIT);
    let long_cue = format!("Hi\n[[CUE: {}]]\n", "x".repeat(256));
    let r = put(&app, id, json!({ "body": long_cue, "base_version": 2 })).await;
    assert_eq!(r.status, 422);
    assert_eq!(r.json()["error"], "A cue must be at most 255 characters.");
    let ok_cue = format!("Hi\n[[CUE: {}]]\n", "x".repeat(255));
    assert_eq!(
        put(&app, id, json!({ "body": ok_cue, "base_version": 2 }))
            .await
            .status,
        200
    );
    // stale saves are refused the same way as for a script
    assert_eq!(
        put(&app, id, json!({ "body": "late", "base_version": 1 }))
            .await
            .status,
        409
    );
}

#[tokio::test]
async fn a_bit_prints_as_regular_text_and_exports_as_txt() {
    let app = TestApp::new();
    let id = make_bit(&app, "Plant bit!", "final", BIT);
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/print?cues=1"))
        .await;
    assert_eq!(r.status, 200);
    for s in [
        "<h1 data-ui=\"print-title\" data-ui-kind=\"unique\">Plant bit!</h1>",
        "<div class=\"page bit\" data-ui=\"script-page\" data-ui-kind=\"shared\" data-variant=\"print\" data-state=\"bit\">",
        "<p class=\"action\" data-ui=\"script-line\" data-ui-kind=\"shared\" data-variant=\"action\">INT. this is not a heading</p>",
        "<b data-ui=\"script-cue-label\" data-ui-kind=\"shared\">Cue 1</b>Lights down",
        "<p class=\"pn\" data-ui=\"print-page-number\" data-ui-kind=\"unique\">1.</p>",
        "Print without cues",
    ] {
        assert!(r.body.contains(s), "missing {s}");
    }
    assert!(!r.body.contains("class=\"scene\""));
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/print?cues=0"))
        .await;
    assert!(!r.body.contains("class=\"cue\""));
    assert!(r.body.contains("It died."));
    // a script's print page has no bit marker
    let s = app.add_script("S", "first", SAMPLE);
    let r = app.owner().get(&format!("/sketch/scripts/{s}/print")).await;
    assert!(!r.body.contains("page bit") && !r.body.contains("data-state=\"bit\""));

    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/export.fountain"))
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        r.header("content-disposition"),
        Some("attachment; filename=\"plant-bit.txt\"")
    );
    assert!(r.header("content-type").unwrap().starts_with("text/plain"));
    assert_eq!(r.body, BIT);
}
