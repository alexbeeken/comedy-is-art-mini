//! Portfolio: listing rules, ordering, read view, removal, auth.

use axum::http::Method;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::fountain;
use comedy_is_art::core::testing::TestApp;
use serde_json::json;

fn exec(app: &TestApp, sql: &str, id: i64) {
    app.db().with(|c| c.execute(sql, [id]).unwrap());
}

fn flag_portfolio(app: &TestApp, id: i64) {
    exec(app, "UPDATE scripts SET in_portfolio = 1 WHERE id = ?1", id);
}

fn finalize_on(app: &TestApp, id: i64, day: &str) {
    app.db().with(|c| {
        c.execute(
            "UPDATE scripts SET stage = 'final', finalized_day = ?2, in_portfolio = 1 WHERE id = ?1",
            (id, day),
        )
        .unwrap()
    });
}

fn add_days(app: &TestApp, id: i64, days: &[&str]) {
    app.db().with(|c| {
        for d in days {
            c.execute(
                "INSERT INTO script_days (script_id, day) VALUES (?1, ?2)",
                (id, d),
            )
            .unwrap();
        }
    });
}

#[tokio::test]
async fn listing_only_shows_final_flagged_unarchived_scripts() {
    let app = TestApp::new();
    let ok = app.add_script("Shown", "final", "");
    flag_portfolio(&app, ok);
    app.add_script("Unflagged", "final", "");
    let draft = app.add_script("Draft", "middle", "");
    flag_portfolio(&app, draft);
    let archived = app.add_script("Archived", "final", "");
    flag_portfolio(&app, archived);
    exec(
        &app,
        "UPDATE scripts SET archived_at = '2026-11-30T00:00:00Z' WHERE id = ?1",
        archived,
    );

    let r = app.owner().get("/sketch/portfolio").await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("Shown"), "{}", r.body);
    for hidden in ["Unflagged", "Draft", "Archived"] {
        assert!(!r.body.contains(hidden), "{hidden} leaked into the list");
    }
}

#[tokio::test]
async fn listing_orders_newest_finalized_first() {
    let app = TestApp::new();
    let old = app.add_script("Old", "final", "");
    finalize_on(&app, old, "2026-10-01");
    let new = app.add_script("New", "final", "");
    finalize_on(&app, new, "2026-11-20");
    let mid = app.add_script("Mid", "final", "");
    finalize_on(&app, mid, "2026-11-01");

    let r = app.owner().get("/sketch/portfolio").await;
    let pos = |t: &str| r.body.find(t).unwrap_or_else(|| panic!("missing {t}"));
    assert!(pos("New") < pos("Mid"));
    assert!(pos("Mid") < pos("Old"));
    assert!(r.body.contains("finalized 11-20-26"));
}

#[tokio::test]
async fn list_shows_pages_days_and_links() {
    let app = TestApp::new();
    let id = app.add_script("Counted", "final", "INT. ROOM - DAY\n\nMAUD\nHello.");
    flag_portfolio(&app, id);
    add_days(&app, id, &["2026-11-01", "2026-11-02"]);

    let r = app.owner().get("/sketch/portfolio").await;
    assert!(r.body.contains("1 page"), "{}", r.body);
    assert!(r.body.contains("2 days"));
    assert!(r
        .body
        .contains(&format!("data-modal=\"/sketch/scripts/{id}/modal\"")));
    assert!(r
        .body
        .contains(&format!("href=\"/sketch/scripts/{id}/print\"")));
    assert!(r
        .body
        .contains(&format!("href=\"/sketch/scripts/{id}/export.fountain\"")));
    assert!(r.body.contains("Remove from portfolio"));
}

#[tokio::test]
async fn empty_portfolio_renders_message() {
    let app = TestApp::new();
    let r = app.owner().get("/sketch/portfolio").await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("No Ready scripts in the portfolio yet"));
}

#[tokio::test]
async fn read_view_renders_fountain_and_escapes() {
    let app = TestApp::new();
    let body = "INT. ROOM - DAY\n\nMAUD\nHello <b>there</b> & bye.";
    let id = app.add_script("Read me", "final", body);
    flag_portfolio(&app, id);

    let r = app.owner().get(&format!("/sketch/portfolio/{id}")).await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("Read me"));
    assert!(r.body.contains("class=\"speech\""), "{}", r.body);
    assert!(r.body.contains("&lt;b&gt;there&lt;/b&gt; &amp; bye."));
    assert!(!r.body.contains("<b>there</b>"));
    assert!(r
        .body
        .contains(&format!("href=\"/sketch/scripts/{id}/print\"")));
    assert!(!r.body.contains("data-remove"));
}

#[tokio::test]
async fn read_view_hides_cues_and_counts_pages() {
    let app = TestApp::new();
    let body = "INT. ROOM - DAY\n\n[[CUE: secret note]]\n\nMAUD\nHi.";
    let id = app.add_script("Cued", "final", body);
    flag_portfolio(&app, id);
    let r = app.owner().get(&format!("/sketch/portfolio/{id}")).await;
    assert!(!r.body.contains("secret note"));
    let pages = fountain::page_count(&fountain::parse(body));
    assert!(r.body.contains(&format!("{pages} page")));
}

#[tokio::test]
async fn read_view_404s_for_scripts_outside_the_portfolio() {
    let app = TestApp::new();
    let draft = app.add_script("Draft", "middle", "");
    flag_portfolio(&app, draft);
    let unflagged = app.add_script("Unflagged", "final", "");
    let archived = app.add_script("Archived", "final", "");
    flag_portfolio(&app, archived);
    exec(
        &app,
        "UPDATE scripts SET archived_at = '2026-11-30T00:00:00Z' WHERE id = ?1",
        archived,
    );
    for id in [draft, unflagged, archived, 9999] {
        let r = app.owner().get(&format!("/sketch/portfolio/{id}")).await;
        assert_eq!(r.status, 404, "script {id}");
    }
}

#[tokio::test]
async fn remove_takes_script_off_the_list() {
    let app = TestApp::new();
    let id = app.add_script("Leaving", "final", "");
    flag_portfolio(&app, id);
    let keep = app.add_script("Staying", "final", "");
    flag_portfolio(&app, keep);

    let r = app
        .owner()
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/portfolio"),
            Some(json!({ "on": false })),
        )
        .await;
    assert_eq!(r.status, 200);

    let list = app.owner().get("/sketch/portfolio").await;
    assert!(!list.body.contains("Leaving"));
    assert!(list.body.contains("Staying"));
    let view = app.owner().get(&format!("/sketch/portfolio/{id}")).await;
    assert_eq!(view.status, 404);
}

#[tokio::test]
async fn routes_reject_anon_and_guests() {
    let app = TestApp::new();
    let id = app.add_script("Secret", "final", "");
    flag_portfolio(&app, id);
    let guest = app.guest(GuestKind::Cowriter, None, &[id]);
    let tech = app.guest(GuestKind::Tech, None, &[id]);

    for path in [
        "/sketch/portfolio".to_string(),
        format!("/sketch/portfolio/{id}"),
    ] {
        assert_eq!(
            app.anon().get(&path).await.location(),
            Some("/signin"),
            "anon {path}"
        );
        assert!(guest.get(&path).await.is_denied(), "cowriter {path}");
        assert!(tech.get(&path).await.is_denied(), "tech {path}");
    }
}

#[tokio::test]
async fn a_bit_reads_as_regular_text() {
    let app = TestApp::new();
    let body = "MAUD\nSo I bought a plant.\n[[CUE: secret]]\nIt died.";
    let id = app.add_script("Plants", "final", body);
    flag_portfolio(&app, id);
    exec(&app, "UPDATE scripts SET is_bit = 1 WHERE id = ?1", id);
    let list = app.owner().get("/sketch/portfolio").await;
    assert!(list.body.contains("Plants") && list.body.contains("1 page"));
    let r = app.owner().get(&format!("/sketch/portfolio/{id}")).await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains(
        "<article class=\"script-read bit\" aria-label=\"Bit\" data-ui=\"script-reading\" data-ui-kind=\"unique\" data-state=\"bit\">"
    ));
    assert!(r.body.contains(
        "<p class=\"action\" data-ui=\"script-line\" data-ui-kind=\"shared\" data-variant=\"action\">MAUD</p>"
    ));
    assert!(!r.body.contains("class=\"who\"") && !r.body.contains("secret"));
    assert!(r.body.contains("1 page"));
    // a script is unmarked
    exec(&app, "UPDATE scripts SET is_bit = 0 WHERE id = ?1", id);
    let r = app.owner().get(&format!("/sketch/portfolio/{id}")).await;
    assert!(r
        .body
        .contains("<article class=\"script-read\" aria-label=\"Script\""));
    assert!(r.body.contains("class=\"who\""));
}
