//! Settings: daily goal, sign out everywhere, the page's sections, and access.

use axum::http::StatusCode;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::TestApp;

#[tokio::test]
async fn settings_page_has_its_sections() {
    let app = TestApp::new();
    let res = app.owner().get("/settings").await;
    assert_eq!(res.status, StatusCode::OK);
    for needle in [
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
    for path in ["/settings/theme", "/settings/sign-out-everywhere"] {
        let fields = [("theme", "minimal")];
        assert!(
            anon.post_form(path, &fields).await.redirects_to("/signin"),
            "{path}"
        );
        assert!(
            guest.post_form(path, &fields).await.redirects_to("/g"),
            "{path}"
        );
    }
}
