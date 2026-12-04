//! Shows and the tech view.

use axum::http::Method;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::TestApp;
use serde_json::json;

const BODY: &str = "INT. ROOM - DAY\n\nAction here.\n\n[[CUE: Lights up]]\n\nMAUD\nHello there.\n";

fn order(app: &TestApp, show: i64) -> Vec<i64> {
    app.db().with(|c| {
        let mut st = c
            .prepare("SELECT script_id FROM show_scripts WHERE show_id = ?1 ORDER BY position")
            .unwrap();
        st.query_map([show], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    })
}

#[tokio::test]
async fn crud_and_ordering() {
    let app = TestApp::new();
    let o = app.owner();
    let a = app.add_script("Alpha", "final", BODY);
    let b = app.add_script("Beta", "middle", BODY);
    let c = app.add_script("Gamma", "first", BODY);

    let r = o
        .api(
            Method::POST,
            "/api/shows",
            Some(json!({ "name": "  ", "show_day": null })),
        )
        .await;
    assert_eq!(r.status, 422);
    let r = o
        .api(
            Method::POST,
            "/api/shows",
            Some(json!({ "name": "x".repeat(256) })),
        )
        .await;
    assert_eq!(r.status, 422);
    let r = o
        .api(
            Method::POST,
            "/api/shows",
            Some(json!({ "name": "Winter", "show_day": "nope" })),
        )
        .await;
    assert_eq!(r.status, 422);
    let r = o
        .api(
            Method::POST,
            "/api/shows",
            Some(json!({ "name": "Winter", "show_day": "2026-12-12" })),
        )
        .await;
    assert_eq!(r.status, 200);
    let id = r.json()["id"].as_i64().unwrap();

    for s in [a, b, c] {
        let r = o
            .api(
                Method::POST,
                &format!("/api/shows/{id}/scripts"),
                Some(json!({ "script_id": s })),
            )
            .await;
        assert_eq!(r.status, 200);
    }
    let dup = o
        .api(
            Method::POST,
            &format!("/api/shows/{id}/scripts"),
            Some(json!({ "script_id": a })),
        )
        .await;
    assert_eq!(dup.status, 409);
    assert_eq!(order(&app, id), vec![a, b, c]);

    let r = o
        .api(
            Method::POST,
            &format!("/api/shows/{id}/reorder"),
            Some(json!({ "script_ids": [c, a, b] })),
        )
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(order(&app, id), vec![c, a, b]);
    let bad = o
        .api(
            Method::POST,
            &format!("/api/shows/{id}/reorder"),
            Some(json!({ "script_ids": [c, a] })),
        )
        .await;
    assert_eq!(bad.status, 422);

    let r = o
        .api(
            Method::DELETE,
            &format!("/api/shows/{id}/scripts/{a}"),
            None,
        )
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(order(&app, id), vec![c, b]);
    let r = o
        .api(
            Method::DELETE,
            &format!("/api/shows/{id}/scripts/{a}"),
            None,
        )
        .await;
    assert_eq!(r.status, 404);

    let r = o
        .api(
            Method::PATCH,
            &format!("/api/shows/{id}"),
            Some(json!({ "name": "Spring", "show_day": null })),
        )
        .await;
    assert_eq!(r.status, 200);
    let name: String = app
        .db()
        .with(|c| c.query_row("SELECT name FROM shows WHERE id = ?1", [id], |r| r.get(0)))
        .unwrap();
    assert_eq!(name, "Spring");

    let r = o
        .api(Method::DELETE, &format!("/api/shows/{id}"), None)
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        o.api(Method::DELETE, &format!("/api/shows/{id}"), None)
            .await
            .status,
        404
    );
    // Scripts stay.
    let n: i64 = app
        .db()
        .with(|c| c.query_row("SELECT count(*) FROM scripts", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 3);
}

#[tokio::test]
async fn archived_scripts_cannot_be_added() {
    let app = TestApp::new();
    let s = app.add_script("Old", "final", BODY);
    app.db()
        .with(|c| {
            c.execute(
                "UPDATE scripts SET archived_at = '2026-01-01T00:00:00Z' WHERE id = ?1",
                [s],
            )
        })
        .unwrap();
    let show = app.add_show("S", &[]);
    let r = app
        .owner()
        .api(
            Method::POST,
            &format!("/api/shows/{show}/scripts"),
            Some(json!({ "script_id": s })),
        )
        .await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn page_totals_and_unplaced() {
    let app = TestApp::new();
    let a = app.add_script("Alpha", "final", BODY);
    let _b = app.add_script("Beta", "middle", BODY);
    let _c = app.add_script("Gamma", "first", BODY);
    app.add_show("Winter", &[a]);
    let r = app.owner().get("/sketch/shows").await;
    assert_eq!(r.status, 200);
    let html = r.body;
    assert!(html.contains("Running time, about 1 minute"), "{html}");
    assert!(html.contains("1 page"));
    assert!(html.contains(">Ready<"));
    assert!(html.contains("Not in a show yet: 2 scripts"));
    assert!(html.contains("/sketch/shows/"));
}

#[tokio::test]
async fn owner_tech_view_shows_drafts_with_cues() {
    let app = TestApp::new();
    let a = app.add_script("Alpha", "final", BODY);
    let b = app.add_script("Beta", "first", "Just a draft line.");
    let show = app.add_show("Winter", &[a, b]);
    let r = app.owner().get(&format!("/sketch/shows/{show}/tech")).await;
    assert_eq!(r.status, 200);
    let html = r.body;
    assert!(html.contains("Alpha") && html.contains("Beta"));
    assert!(html.contains("Cue 1: Lights up"));
    assert!(html.contains("data-sketch=\"2\""));
    assert!(!html.contains("style=\""));
    assert_eq!(app.owner().get("/sketch/shows/999/tech").await.status, 404);
}

#[tokio::test]
async fn long_script_paginates_in_tech_view() {
    let app = TestApp::new();
    let body = (0..120)
        .map(|i| format!("Action line {i}."))
        .collect::<Vec<_>>()
        .join("\n\n");
    let a = app.add_script("Long", "final", &body);
    let show = app.add_show("S", &[a]);
    let html = app
        .owner()
        .get(&format!("/sketch/shows/{show}/tech"))
        .await
        .body;
    assert!(html.contains("data-page=\"2\""), "expected a second page");
    assert!(html.contains("data-pages=\""));
}

#[tokio::test]
async fn tech_guest_sees_only_finalized_of_own_show() {
    let app = TestApp::new();
    let a = app.add_script("Alpha", "final", BODY);
    let b = app.add_script("Draftish", "middle", BODY);
    let show = app.add_show("Winter", &[a, b]);
    let other = app.add_show("Other", &[a]);
    let g = app.guest(GuestKind::Tech, Some(show), &[]);

    let r = g.get(&format!("/g/shows/{show}/tech")).await;
    assert_eq!(r.status, 200);
    let html = r.body;
    assert!(html.contains("Alpha"));
    assert!(!html.contains("Draftish"));
    assert!(html.contains("Cue 1: Lights up"));

    assert!(g.get(&format!("/g/shows/{other}/tech")).await.is_denied());
    assert!(g
        .get(&format!("/sketch/shows/{show}/tech"))
        .await
        .is_denied());

    let v = g.get(&format!("/api/shows/{show}/versions")).await;
    assert_eq!(v.status, 200);
    let j = v.json();
    assert_eq!(j[a.to_string()], 1);
    assert!(j.get(b.to_string()).is_none());
    assert!(g
        .get(&format!("/api/shows/{other}/versions"))
        .await
        .is_denied());
}

#[tokio::test]
async fn versions_for_owner_and_change() {
    let app = TestApp::new();
    let a = app.add_script("Alpha", "first", BODY);
    let show = app.add_show("Winter", &[a]);
    let o = app.owner();
    let j = o.get(&format!("/api/shows/{show}/versions")).await.json();
    assert_eq!(j[a.to_string()], 1);
    app.db()
        .with(|c| c.execute("UPDATE scripts SET version = 2 WHERE id = ?1", [a]))
        .unwrap();
    let j = o.get(&format!("/api/shows/{show}/versions")).await.json();
    assert_eq!(j[a.to_string()], 2);
    assert_eq!(o.get("/api/shows/999/versions").await.status, 404);
}

#[tokio::test]
async fn cowriter_cast_anon_and_expired_are_refused() {
    let app = TestApp::new();
    let a = app.add_script("Alpha", "final", BODY);
    let show = app.add_show("Winter", &[a]);
    let tech = format!("/g/shows/{show}/tech");
    let versions = format!("/api/shows/{show}/versions");

    let cowriter = app.guest(GuestKind::Cowriter, None, &[a]);
    assert!(cowriter.get(&tech).await.is_denied());
    assert!(cowriter.get(&versions).await.is_denied());

    let cast = app.guest(GuestKind::Cast, Some(show), &[]);
    assert!(cast.get(&tech).await.is_denied());
    assert!(cast.get(&versions).await.is_denied());

    assert!(app.anon().get(&tech).await.is_denied());
    assert!(app.anon().get(&versions).await.is_denied());

    // Guests cannot use the owner API.
    let t = app.guest(GuestKind::Tech, Some(show), &[]);
    let r = t
        .api(Method::POST, "/api/shows", Some(json!({ "name": "Nope" })))
        .await;
    assert!(r.is_denied());
    assert!(t.get("/sketch/shows").await.is_denied());

    // Expired code.
    let (code_id, _) = app.guest_code(GuestKind::Tech, Some(show), &[], "2999-01-01T00:00:00Z");
    let expired = app.guest_client(comedy_is_art::core::auth::GuestCtx {
        code_id,
        kind: GuestKind::Tech,
    });
    assert_eq!(expired.get(&tech).await.status, 200);
    app.db()
        .with(|c| {
            c.execute(
                "UPDATE guest_codes SET expires_at = '2000-01-01T00:00:00Z' WHERE id = ?1",
                [code_id],
            )
        })
        .unwrap();
    assert!(expired.get(&tech).await.is_denied());
    assert!(expired.get(&versions).await.is_denied());
}

// ------------------------------------------------------------------ bits (issue #103)

const BIT: &str = "MAUD\nSo I bought a plant.\n\n[[CUE: Lights down]]\nIt died.\n";

fn make_bit(app: &TestApp, title: &str, stage: &str) -> i64 {
    let id = app.add_script(title, stage, BIT);
    app.db().with(|c| {
        c.execute("UPDATE scripts SET is_bit = 1 WHERE id = ?1", [id])
            .unwrap()
    });
    id
}

#[tokio::test]
async fn a_bit_in_the_tech_view_is_regular_text_with_its_cues() {
    let app = TestApp::new();
    let a = app.add_script("Alpha", "final", BODY);
    let b = make_bit(&app, "Plants", "final");
    let show = app.add_show("Winter", &[a, b]);
    let shows = app.owner().get("/sketch/shows").await.body;
    assert!(shows.contains("Running time, about 2 minutes"), "{shows}");
    for c in [app.owner(), app.guest(GuestKind::Tech, Some(show), &[])] {
        let path = if c.guest.is_some() {
            format!("/g/shows/{show}/tech")
        } else {
            format!("/sketch/shows/{show}/tech")
        };
        let r = c.get(&path).await;
        assert_eq!(r.status, 200);
        let html = r.body;
        assert!(
            html.contains("<div class=\"page bit\" data-sketch=\"2\""),
            "{html}"
        );
        assert!(html.contains("data-variant=\"tech\" data-state=\"bit\""));
        assert!(html.contains("<div class=\"page\" data-sketch=\"1\""));
        assert!(html.contains("Cue 1: Lights down"));
        assert!(html.contains(
            "<p class=\"action\" data-ui=\"script-line\" data-ui-kind=\"shared\" data-variant=\"action\">MAUD</p>"
        ));
        assert!(html.contains("css/script.css"));
    }
}

#[tokio::test]
async fn a_tech_guest_keeps_the_last_ready_form() {
    let app = TestApp::new();
    let b = make_bit(&app, "Plants", "final");
    let show = app.add_show("Winter", &[b]);
    let g = app.guest(GuestKind::Tech, Some(show), &[]);
    let r = app
        .owner()
        .api(
            Method::POST,
            &format!("/api/scripts/{b}/move"),
            Some(json!({ "col": "drafts" })),
        )
        .await;
    assert_eq!(r.status, 200);
    let v: i64 = app.db().with(|c| {
        c.query_row("SELECT version FROM scripts WHERE id = ?1", [b], |r| {
            r.get(0)
        })
        .unwrap()
    });
    let r = app
        .owner()
        .api(
            Method::POST,
            &format!("/api/scripts/{b}/bit"),
            Some(json!({ "on": false, "base_version": v })),
        )
        .await;
    assert_eq!(r.status, 200);
    let html = g.get(&format!("/g/shows/{show}/tech")).await.body;
    assert!(html.contains("data-state=\"bit\""), "{html}");
    let html = app
        .owner()
        .get(&format!("/sketch/shows/{show}/tech"))
        .await
        .body;
    assert!(!html.contains("data-state=\"bit\""));
    assert!(html.contains("class=\"who\""));
}
