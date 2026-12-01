//! Settings: daily goal, sign out everywhere, the page's sections, and access.

use axum::http::StatusCode;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::TestApp;

fn goal(app: &TestApp) -> Option<String> {
    app.db().with(|c| {
        c.query_row(
            "SELECT value FROM settings WHERE key = 'daily_goal_minutes'",
            [],
            |r| r.get(0),
        )
        .ok()
    })
}

#[tokio::test]
async fn settings_page_has_its_sections() {
    let app = TestApp::new();
    let res = app.owner().get("/settings").await;
    assert_eq!(res.status, StatusCode::OK);
    for needle in [
        "action=\"/settings/goal\"",
        "value=\"30\" aria-pressed=\"true\"",
        "value=\"60\" aria-pressed=\"false\"",
        "href=\"/settings/google\"",
        "action=\"/settings/sign-out-everywhere\"",
        "Sign out everywhere",
        "action=\"/signout\"",
    ] {
        assert!(res.body.contains(needle), "missing {needle}");
    }
    assert!(!res.body.contains("style="), "no inline styles");
    assert!(!res.body.contains("<script>"), "no inline scripts");
}

#[tokio::test]
async fn daily_goal_is_30_or_60() {
    let app = TestApp::new();
    let owner = app.owner();
    let res = owner
        .post_form("/settings/goal", &[("minutes", "60")])
        .await;
    assert!(res.redirects_to("/settings"));
    assert_eq!(goal(&app).as_deref(), Some("60"));
    let res = owner.get("/settings").await;
    assert!(res.body.contains("value=\"60\" aria-pressed=\"true\""));
    assert!(res.body.contains("data-goal=\"60\""), "timer sees the goal");

    for bad in ["45", "", "600", "30; DROP TABLE settings"] {
        let res = owner.post_form("/settings/goal", &[("minutes", bad)]).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    assert_eq!(goal(&app).as_deref(), Some("60"));

    owner
        .post_form("/settings/goal", &[("minutes", "30")])
        .await;
    assert_eq!(goal(&app).as_deref(), Some("30"));
}

#[tokio::test]
async fn sign_out_everywhere_ends_all_owner_sessions() {
    let app = TestApp::new();
    let here = app.owner();
    let phone = app.owner();
    let guest = app.guest(GuestKind::Cowriter, None, &[]);
    let res = here.post_form("/settings/sign-out-everywhere", &[]).await;
    assert!(res.redirects_to("/signin"));
    assert!(res
        .header("set-cookie")
        .unwrap()
        .starts_with("cia_session="));
    assert!(here.get("/settings").await.redirects_to("/signin"));
    assert!(phone.get("/").await.redirects_to("/signin"));
    assert_eq!(guest.get("/g").await.status, StatusCode::OK, "guests stay");
    let owners: i64 = app
        .db()
        .with(|c| {
            c.query_row(
                "SELECT count(*) FROM sessions WHERE role = 'owner'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(owners, 0);
}

#[tokio::test]
async fn settings_routes_need_the_owner() {
    let app = TestApp::new();
    let anon = app.anon();
    let guest = app.guest(GuestKind::Tech, None, &[]);
    assert!(anon.get("/settings").await.redirects_to("/signin"));
    assert!(guest.get("/settings").await.redirects_to("/g"));
    for path in ["/settings/goal", "/settings/sign-out-everywhere"] {
        let fields = [("minutes", "60")];
        assert!(
            anon.post_form(path, &fields).await.redirects_to("/signin"),
            "{path}"
        );
        assert!(
            guest.post_form(path, &fields).await.redirects_to("/g"),
            "{path}"
        );
    }
    assert_eq!(goal(&app), None);
}
