//! Memorizer: lines endpoint, access, default part, progress.

use axum::http::{Method, StatusCode};
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::TestApp;
use serde_json::json;

const BODY: &str = "INT. COURT - DAY\n\nMaud unrolls a scroll.\n\nMAUD\n(nervous)\nThe harvest is down.\n\nKING (O.S.)\nWho dares?\n\n[[CUE: horn]]\n\nMAUD\nGareth.\n\nMUAD\nTypo line.\n\nCUT TO:\n";

fn final_script(app: &TestApp) -> i64 {
    app.add_script("Court", "final", BODY)
}

fn lines_url(id: i64) -> String {
    format!("/api/memorizer/{id}/lines")
}

async fn put_progress(
    c: &comedy_is_art::core::testing::Client,
    id: i64,
    part: &str,
    t: i64,
    ch: i64,
) -> StatusCode {
    c.api(
        Method::PUT,
        &format!("/api/memorizer/{id}/progress"),
        Some(json!({ "part": part, "target": t, "chunk": ch })),
    )
    .await
    .status
}

#[tokio::test]
async fn lines_exclude_directions_and_cues_and_list_typo_part() {
    let app = TestApp::new();
    let id = final_script(&app);
    let r = app.owner().get(&lines_url(id)).await;
    assert_eq!(r.status, 200);
    let j = r.json();
    assert_eq!(j["parts"], json!(["KING", "MAUD", "MUAD"]));
    let texts: Vec<&str> = j["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "The harvest is down.",
            "Who dares?",
            "Gareth.",
            "Typo line."
        ]
    );
    assert_eq!(j["lines"][1]["part"], "KING");
}

#[tokio::test]
async fn owner_page_final_and_nonfinal() {
    let app = TestApp::new();
    let id = final_script(&app);
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/memorize"))
        .await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("Memorizer") && r.body.contains("You are"));
    assert!(r.body.contains("MAUD") && r.body.contains("Exit"));
    assert!(!r.body.contains("class=\"app\""));

    let draft = app.add_script("Draft", "first", BODY);
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{draft}/memorize"))
        .await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("Only Ready scripts"));
    assert_eq!(app.owner().get(&lines_url(draft)).await.status, 409);
    assert_eq!(
        app.owner()
            .get("/sketch/scripts/9999/memorize")
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn routes_reject_anonymous_and_wrong_roles() {
    let app = TestApp::new();
    let id = final_script(&app);
    let show = app.add_show("Show", &[id]);
    let page = format!("/sketch/scripts/{id}/memorize");
    assert!(app.anon().get(&page).await.is_denied());
    assert!(app
        .anon()
        .get(&format!("/g/scripts/{id}/memorize"))
        .await
        .is_denied());
    assert_eq!(app.anon().get(&lines_url(id)).await.status, 401);
    assert_eq!(put_progress(&app.anon(), id, "MAUD", 0, 0).await, 401);

    for kind in [GuestKind::Tech, GuestKind::Cowriter] {
        let g = app.guest(kind, Some(show), &[id]);
        assert_eq!(
            g.get(&format!("/g/scripts/{id}/memorize")).await.status,
            403
        );
        assert_eq!(g.get(&lines_url(id)).await.status, 403);
        assert!(g.get(&page).await.is_denied());
    }
}

#[tokio::test]
async fn cast_guest_sees_only_their_shows_final_scripts() {
    let app = TestApp::new();
    let id = final_script(&app);
    let other = app.add_script("Other", "final", BODY);
    let draft = app.add_script("Draft", "first", BODY);
    let show = app.add_show("Show", &[id, draft]);
    app.add_show("Elsewhere", &[other]);
    let g = app.guest(GuestKind::Cast, Some(show), &[]);

    let r = g.get(&format!("/g/scripts/{id}/memorize")).await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("guest"));
    assert_eq!(g.get(&lines_url(id)).await.status, 200);
    assert!(g.get(&lines_url(id)).await.json().get("progress").is_none());

    for s in [other, draft] {
        assert_eq!(g.get(&format!("/g/scripts/{s}/memorize")).await.status, 403);
        assert_eq!(g.get(&lines_url(s)).await.status, 403);
    }
}

fn selected(body: &str) -> Option<String> {
    let i = body.find("\" selected>")?;
    let start = body[..i].rfind("value=\"")? + 7;
    Some(body[start..i].to_string())
}

#[tokio::test]
async fn guest_default_part_and_renamed_label() {
    let app = TestApp::new();
    let id = final_script(&app);
    let show = app.add_show("Show", &[id]);
    let (code, _) = app.guest_code(
        GuestKind::Cast,
        Some(show),
        &[id],
        &comedy_is_art::core::time::fmt_utc(chrono::Utc::now() + chrono::Duration::days(30)),
    );
    let g = app.guest_client(comedy_is_art::core::auth::GuestCtx {
        code_id: code,
        kind: GuestKind::Cast,
    });
    let path = format!("/g/scripts/{id}/memorize");

    // No default: prompt to choose.
    let r = g.get(&path).await;
    assert_eq!(selected(&r.body).as_deref(), Some(""));

    let set = |part: &str| {
        app.db().with(|c| {
            c.execute(
                "UPDATE guest_code_scripts SET part = ?1 WHERE guest_code_id = ?2",
                (part, code),
            )
            .unwrap()
        });
    };
    set("KING");
    assert_eq!(selected(&g.get(&path).await.body).as_deref(), Some("KING"));

    // The label was renamed in the script: the stale default is dropped.
    set("QUEEN");
    assert_eq!(selected(&g.get(&path).await.body).as_deref(), Some(""));
}

#[tokio::test]
async fn owner_default_is_part_with_saved_progress() {
    let app = TestApp::new();
    let id = final_script(&app);
    let path = format!("/sketch/scripts/{id}/memorize");
    let o = app.owner();
    assert_eq!(selected(&o.get(&path).await.body).as_deref(), Some(""));
    assert_eq!(put_progress(&o, id, "KING", 1, 0).await, 200);
    assert_eq!(selected(&o.get(&path).await.body).as_deref(), Some("KING"));

    // A saved part that no longer exists in the script is ignored.
    app.db().with(|c| {
        c.execute(
            "UPDATE memorizer_progress SET part = 'GONE' WHERE script_id = ?1",
            [id],
        )
        .unwrap()
    });
    assert_eq!(selected(&o.get(&path).await.body).as_deref(), Some(""));
}

#[tokio::test]
async fn progress_upsert_validation_and_activity() {
    let app = TestApp::new();
    let id = final_script(&app);
    let o = app.owner();
    assert_eq!(put_progress(&o, id, "MAUD", 1, 0).await, 200);
    assert_eq!(put_progress(&o, id, "MAUD", 2, 1).await, 200);
    let n: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT count(*) FROM memorizer_progress WHERE script_id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(n, 1);
    let (t, ch): (i64, i64) = app.db().with(|c| {
        c.query_row(
            "SELECT target, chunk FROM memorizer_progress WHERE part = 'MAUD'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    });
    assert_eq!((t, ch), (2, 1));
    let j = o.get(&lines_url(id)).await.json();
    assert_eq!(j["progress"]["MAUD"], json!({ "target": 2, "chunk": 1 }));

    let logged: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT count(*) FROM activity WHERE kind = 'memorized' AND ref_id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(logged, 1);

    assert_eq!(put_progress(&o, id, "NOBODY", 0, 0).await, 422);
    assert_eq!(put_progress(&o, id, "MAUD", -1, 0).await, 422);
    assert_eq!(put_progress(&o, id, "MAUD", 1, 2).await, 422);
    assert_eq!(put_progress(&o, id, "MAUD", 3, 0).await, 422);
    let draft = app.add_script("Draft", "first", BODY);
    assert_eq!(put_progress(&o, draft, "MAUD", 0, 0).await, 409);
}

#[tokio::test]
async fn guests_cannot_write_progress() {
    let app = TestApp::new();
    let id = final_script(&app);
    let show = app.add_show("Show", &[id]);
    for kind in [GuestKind::Cast, GuestKind::Tech, GuestKind::Cowriter] {
        let g = app.guest(kind, Some(show), &[id]);
        assert_eq!(put_progress(&g, id, "MAUD", 1, 0).await, 403);
    }
    let n: i64 = app.db().with(|c| {
        c.query_row("SELECT count(*) FROM memorizer_progress", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(n, 0);
}

// ------------------------------------------------------------------ bits (issue #103)

const BIT: &str =
    "So I bought a plant.\n\nMAUD\n(quietly)\n[[CUE: Lights down]]\nIt died.\n===\nThe end.\n";

fn bit(app: &TestApp, stage: &str) -> i64 {
    let id = app.add_script("Plants", stage, BIT);
    app.db().with(|c| {
        c.execute("UPDATE scripts SET is_bit = 1 WHERE id = ?1", [id])
            .unwrap()
    });
    id
}

#[tokio::test]
async fn a_bit_is_one_part_and_every_line_is_mine() {
    let app = TestApp::new();
    let id = bit(&app, "final");
    let r = app.owner().get(&lines_url(id)).await;
    assert_eq!(r.status, 200);
    let j = r.json();
    assert_eq!(j["parts"], json!(["ME"]));
    assert_eq!(
        j["lines"],
        json!([
            { "part": "ME", "text": "So I bought a plant." },
            { "part": "ME", "text": "MAUD" },
            { "part": "ME", "text": "(quietly)" },
            { "part": "ME", "text": "It died." },
            { "part": "ME", "text": "The end." },
        ])
    );
    assert_eq!(j["progress"], json!({}));

    // the page does not ask who you are: the part is ME from the start
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{id}/memorize"))
        .await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("data-part=\"ME\""));
    assert!(!r.body.contains("You are") && !r.body.contains("id=\"mem-me\""));

    // owner progress is stored under ME, up to the number of paragraphs
    assert_eq!(put_progress(&app.owner(), id, "ME", 5, 2).await, 200);
    assert_eq!(put_progress(&app.owner(), id, "ME", 6, 0).await, 422);
    assert_eq!(put_progress(&app.owner(), id, "MAUD", 1, 0).await, 422);
    let j = app.owner().get(&lines_url(id)).await.json();
    assert_eq!(j["progress"]["ME"], json!({ "target": 5, "chunk": 2 }));

    // a script page still asks
    let s = final_script(&app);
    let r = app
        .owner()
        .get(&format!("/sketch/scripts/{s}/memorize"))
        .await;
    assert!(r.body.contains("You are"));
}

#[tokio::test]
async fn a_cast_guest_learns_a_bit_as_me() {
    let app = TestApp::new();
    let id = bit(&app, "final");
    let show = app.add_show("Show", &[id]);
    // the cast code may carry ME, or nothing; the memorizer uses ME either way
    for part in [Some("ME"), None] {
        let (code, _) = app.guest_code(
            GuestKind::Cast,
            Some(show),
            &[id],
            &comedy_is_art::core::time::fmt_utc(chrono::Utc::now() + chrono::Duration::days(30)),
        );
        app.db().with(|c| {
            c.execute(
                "UPDATE guest_code_scripts SET part = ?1 WHERE guest_code_id = ?2",
                (part, code),
            )
            .unwrap()
        });
        let g = app.guest_client(comedy_is_art::core::auth::GuestCtx {
            code_id: code,
            kind: GuestKind::Cast,
        });
        let r = g.get(&format!("/g/scripts/{id}/memorize")).await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("data-part=\"ME\""), "{part:?}");
        assert!(!r.body.contains("id=\"mem-me\""));
        let j = g.get(&lines_url(id)).await.json();
        assert_eq!(j["parts"], json!(["ME"]));
        assert_eq!(j["lines"].as_array().unwrap().len(), 5);
        assert!(j.get("progress").is_none());
        assert_eq!(put_progress(&g, id, "ME", 1, 0).await, 403);
    }

    // the owner can make a cast code with part ME for a bit
    let r = app
        .owner()
        .api(
            Method::POST,
            "/api/guests",
            Some(json!({ "kind": "cast", "show_id": show,
                         "parts": [{ "script_id": id, "part": "ME" }] })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = app
        .owner()
        .api(
            Method::POST,
            "/api/guests",
            Some(json!({ "kind": "cast", "show_id": show,
                         "parts": [{ "script_id": id, "part": "MAUD" }] })),
        )
        .await;
    assert_eq!(r.status, 422);
}

#[tokio::test]
async fn a_bit_moved_out_of_ready_keeps_its_form_for_the_cast() {
    let app = TestApp::new();
    let id = bit(&app, "final");
    let show = app.add_show("Show", &[id]);
    let g = app.guest(GuestKind::Cast, Some(show), &[]);
    let r = app
        .owner()
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/move"),
            Some(json!({ "col": "drafts" })),
        )
        .await;
    assert_eq!(r.status, 200);
    // the live card becomes a script; the cast still learns the last Ready text as a bit
    let v: i64 = app.db().with(|c| {
        c.query_row("SELECT version FROM scripts WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    });
    let r = app
        .owner()
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/bit"),
            Some(json!({ "on": false, "base_version": v })),
        )
        .await;
    assert_eq!(r.status, 200);
    let j = g.get(&lines_url(id)).await.json();
    assert_eq!(j["parts"], json!(["ME"]));
}
