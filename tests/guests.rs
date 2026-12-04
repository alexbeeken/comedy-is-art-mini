//! Guest codes: creating, listing, revoking, and what each kind of guest can see.

use axum::http::{Method, StatusCode};
use comedy_is_art::core::auth::{self, GuestCtx, GuestKind};
use comedy_is_art::core::testing::{Client, TestApp};
use serde_json::{json, Value};

const BODY: &str =
    "INT. COURT - DAY\n\nMAUD\nHello there.\n\nSTEWARD\nMy lady.\n\nSTEWRAD\nTypo line.\n";

async fn create(c: &Client, body: Value) -> Value {
    let r = c.api(Method::POST, "/api/guests", Some(body)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r.json()
}

fn row(app: &TestApp, id: i64) -> (String, String, Option<String>, Option<i64>, Vec<u8>) {
    app.db().with(|c| {
        c.query_row(
            "SELECT kind, expires_at, label, show_id, code_hash FROM guest_codes WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap()
    })
}

fn days_from_now(expires: &str) -> i64 {
    let t = comedy_is_art::core::time::parse_utc(expires).unwrap();
    (t - chrono::Utc::now()).num_hours() / 24
}

/// Signs in with a raw code through the real sign-in route and returns a client.
async fn sign_in(app: &TestApp, code: &str) -> Client {
    let r = app.anon().post_form("/signin", &[("code", code)]).await;
    assert!(r.redirects_to("/g"), "{:?} {}", r.status, r.body);
    let cookie = r.header("set-cookie").unwrap().to_string();
    let token = cookie
        .split(';')
        .next()
        .unwrap()
        .split('=')
        .nth(1)
        .unwrap()
        .to_string();
    let mut c = app.anon();
    c.cookie = Some(token);
    c
}

#[tokio::test]
async fn create_tech_code_stores_only_the_hash() {
    let app = TestApp::new();
    let s = app.add_script("A", "final", BODY);
    let show = app.add_show("Winter", &[s]);
    let res = create(&app.owner(), json!({"kind": "tech", "show_id": show})).await;
    let code = res["code"].as_str().unwrap();
    assert!(code.starts_with("cg_") && code.len() == 43);
    let (kind, exp, label, show_id, hash) = row(&app, res["id"].as_i64().unwrap());
    assert_eq!(kind, "tech");
    assert_eq!(show_id, Some(show));
    assert_eq!(label, None);
    assert_eq!(days_from_now(&exp), 29); // just under 30 days
    assert_eq!(hash, auth::hash_token(code));
    // The raw code appears nowhere in the database.
    let found: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT count(*) FROM guest_codes WHERE CAST(code_hash AS TEXT) = ?1 OR label = ?1",
            [code],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(found, 0);
    // And it signs in.
    sign_in(&app, code).await;
}

#[tokio::test]
async fn create_cowriter_code_has_picked_scripts_and_one_day() {
    let app = TestApp::new();
    let a = app.add_script("A", "first", BODY);
    let b = app.add_script("B", "final", BODY);
    app.add_script("C", "middle", BODY);
    let res = create(
        &app.owner(),
        json!({"kind": "cowriter", "script_ids": [a, b, a]}),
    )
    .await;
    let id = res["id"].as_i64().unwrap();
    let (kind, exp, _, show_id, _) = row(&app, id);
    assert_eq!((kind.as_str(), show_id), ("cowriter", None));
    assert_eq!(days_from_now(&exp), 0);
    let rows: Vec<i64> = app.db().with(|c| {
        let mut st = c
            .prepare("SELECT script_id FROM guest_code_scripts WHERE guest_code_id = ?1 ORDER BY 1")
            .unwrap();
        st.query_map([id], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    });
    assert_eq!(rows, vec![a, b]);

    let o = app.owner();
    let none = o
        .api(
            Method::POST,
            "/api/guests",
            Some(json!({"kind": "cowriter", "script_ids": []})),
        )
        .await;
    assert_eq!(none.status, StatusCode::UNPROCESSABLE_ENTITY);
    let bad = o
        .api(
            Method::POST,
            "/api/guests",
            Some(json!({"kind": "cowriter", "script_ids": [9999]})),
        )
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn create_cast_code_with_parts_label_and_validation() {
    let app = TestApp::new();
    let s1 = app.add_script("One", "final", BODY);
    let s2 = app.add_script("Two", "final", BODY);
    let other = app.add_script("Elsewhere", "final", BODY);
    let show = app.add_show("Winter", &[s1, s2]);
    let o = app.owner();
    let res = create(
        &o,
        json!({"kind": "cast", "show_id": show, "label": " Sam ",
               "parts": [{"script_id": s1, "part": "MAUD"}, {"script_id": s2, "part": null}]}),
    )
    .await;
    let id = res["id"].as_i64().unwrap();
    let (kind, exp, label, show_id, _) = row(&app, id);
    assert_eq!(
        (kind.as_str(), label.as_deref(), show_id),
        ("cast", Some("Sam"), Some(show))
    );
    assert_eq!(days_from_now(&exp), 29);
    let parts: Vec<(i64, Option<String>)> = app.db().with(|c| {
        let mut st = c
            .prepare("SELECT script_id, part FROM guest_code_scripts WHERE guest_code_id = ?1")
            .unwrap();
        st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    });
    assert_eq!(parts, vec![(s1, Some("MAUD".to_string()))]);

    let post = |b: Value| {
        let o = o.clone();
        async move { o.api(Method::POST, "/api/guests", Some(b)).await.status }
    };
    let bad = StatusCode::UNPROCESSABLE_ENTITY;
    assert_eq!(post(json!({"kind": "cast"})).await, bad);
    assert_eq!(post(json!({"kind": "cast", "show_id": 999})).await, bad);
    assert_eq!(post(json!({"kind": "wizard", "show_id": show})).await, bad);
    // A part that is not in the script, and a script outside the show.
    assert_eq!(
        post(
            json!({"kind": "cast", "show_id": show, "parts": [{"script_id": s1, "part": "KING"}]})
        )
        .await,
        bad
    );
    assert_eq!(
        post(json!({"kind": "cast", "show_id": show, "parts": [{"script_id": other, "part": "MAUD"}]})).await,
        bad
    );
    let long = "x".repeat(61);
    assert_eq!(
        post(json!({"kind": "cast", "show_id": show, "label": long})).await,
        bad
    );
}

#[tokio::test]
async fn guest_codes_api_needs_the_owner() {
    let app = TestApp::new();
    let s = app.add_script("A", "final", BODY);
    let show = app.add_show("W", &[s]);
    let (id, _) = app.guest_code(GuestKind::Tech, Some(show), &[], "2999-01-01T00:00:00Z");
    let body = json!({"kind": "tech", "show_id": show});
    let reqs: Vec<(Method, String, Option<Value>)> = vec![
        (Method::POST, "/api/guests".into(), Some(body)),
        (Method::POST, format!("/api/guests/{id}/revoke"), None),
        (Method::DELETE, format!("/api/guests/{id}"), None),
    ];
    for guest in [
        app.guest(GuestKind::Tech, Some(show), &[]),
        app.guest(GuestKind::Cowriter, None, &[s]),
        app.guest(GuestKind::Cast, Some(show), &[]),
    ] {
        for (m, p, b) in &reqs {
            let r = guest.api(m.clone(), p, b.clone()).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{m} {p}");
        }
    }
    for (m, p, b) in &reqs {
        let r = app.anon().api(m.clone(), p, b.clone()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p}");
    }
    // Nothing was created or changed by the refused calls.
    let n: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT count(*) FROM guest_codes WHERE revoked_at IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(n, 0);
}

#[tokio::test]
async fn revoke_kills_sessions_and_remove_needs_expiry_or_revoke() {
    let app = TestApp::new();
    let s = app.add_script("A", "final", BODY);
    let show = app.add_show("W", &[s]);
    let o = app.owner();
    let res = create(&o, json!({"kind": "tech", "show_id": show})).await;
    let id = res["id"].as_i64().unwrap();
    let guest = sign_in(&app, res["code"].as_str().unwrap()).await;
    let other = app.guest(GuestKind::Cast, Some(show), &[]); // a different code's session
    assert_eq!(guest.get("/g").await.status, StatusCode::OK);

    let r = o
        .api(Method::DELETE, &format!("/api/guests/{id}"), None)
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);

    let r = o
        .api(Method::POST, &format!("/api/guests/{id}/revoke"), None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(guest.get("/g").await.is_denied());
    assert_eq!(other.get("/g").await.status, StatusCode::OK);
    let (revoked, sessions): (Option<String>, i64) = app.db().with(|c| {
        (
            c.query_row(
                "SELECT revoked_at FROM guest_codes WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap(),
            c.query_row(
                "SELECT count(*) FROM sessions WHERE guest_code_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap(),
        )
    });
    assert!(revoked.is_some());
    assert_eq!(sessions, 0);
    // The revoked code no longer signs in.
    let again = app
        .anon()
        .post_form("/signin", &[("code", res["code"].as_str().unwrap())])
        .await;
    assert!(!again.redirects_to("/g"));

    let r = o.api(Method::POST, "/api/guests/9999/revoke", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = o
        .api(Method::DELETE, &format!("/api/guests/{id}"), None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let left: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT count(*) FROM guest_codes WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(left, 0);

    // An expired code can be removed without revoking.
    let (eid, _) = app.guest_code(GuestKind::Cowriter, None, &[s], "2000-01-01T00:00:00Z");
    let r = o
        .api(Method::DELETE, &format!("/api/guests/{eid}"), None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn owner_page_lists_codes_with_scope_parts_and_menus() {
    let app = TestApp::new();
    let s1 = app.add_script("Court sketch", "final", BODY);
    let s2 = app.add_script("Draft one", "first", "MOE\nHi.\n");
    let show = app.add_show("Winter showcase", &[s1]);
    let o = app.owner();
    create(
        &o,
        json!({"kind": "cast", "show_id": show, "label": "Sam", "parts": [{"script_id": s1, "part": "MAUD"}]}),
    )
    .await;
    create(&o, json!({"kind": "cowriter", "script_ids": [s2]})).await;
    let (xid, _) = app.guest_code(GuestKind::Cowriter, None, &[s1], "2000-01-01T00:00:00Z");
    app.db().with(|c| {
        c.execute("INSERT INTO comment_sessions (guest_code_id, submitted_at) VALUES (?1, '2000-01-01T00:00:00Z')", [xid]).unwrap();
    });
    let page = o.get("/sketch/guests").await;
    assert_eq!(page.status, StatusCode::OK);
    let b = &page.body;
    assert!(b.contains("Plays Maud"), "{b}");
    assert!(b.contains("Winter showcase · Sam"));
    assert!(b.contains("1 script"));
    assert!(b.contains("1 comment session received"));
    assert!(b.contains("data-revoke") && b.contains("data-remove"));
    // Casting menus list the script's parts, typo included.
    assert!(b.contains("3 parts: MAUD, STEWARD, STEWRAD"), "{b}");
    assert!(b.contains("<option value=\"STEWRAD\">"));
    // The raw hash or code is never rendered.
    assert!(!b.contains("cg_"));
    assert!(app.anon().get("/sketch/guests").await.is_denied());
}

#[tokio::test]
async fn guest_homes_per_kind() {
    let app = TestApp::new();
    let fin = app.add_script("Finalized one", "final", BODY);
    let draft = app.add_script("Still a draft", "middle", BODY);
    let out = app.add_script("Not in show", "final", BODY);
    let show = app.add_show("Winter", &[fin, draft]);

    let tech = app.guest(GuestKind::Tech, Some(show), &[]).get("/g").await;
    assert_eq!(tech.status, StatusCode::OK);
    assert!(tech.body.contains("Finalized one"));
    assert!(!tech.body.contains("Still a draft") && !tech.body.contains("Not in show"));
    assert!(tech.body.contains(&format!("/g/shows/{show}/tech")));
    assert!(!tech.body.contains("/memorize") && !tech.body.contains("/comment"));
    assert!(tech.body.contains("Sign out") && tech.body.contains("expires"));

    let cast = app.guest(GuestKind::Cast, Some(show), &[]).get("/g").await;
    assert!(cast.body.contains("Finalized one") && !cast.body.contains("Still a draft"));
    assert!(cast.body.contains(&format!("/g/scripts/{fin}/memorize")));
    assert!(!cast.body.contains("/tech"));

    let co = app
        .guest(GuestKind::Cowriter, None, &[draft])
        .get("/g")
        .await;
    assert!(co.body.contains("Still a draft"));
    assert!(!co.body.contains("Finalized one") && !co.body.contains("Not in show"));
    assert!(co.body.contains(&format!("/g/scripts/{draft}/comment")));
    assert!(!co.body.contains("/tech") && !co.body.contains("/memorize"));
    let _ = out;
}

#[tokio::test]
async fn owner_and_anonymous_visitors_to_g() {
    let app = TestApp::new();
    let s = app.add_script("A", "final", BODY);
    assert!(app.owner().get("/g").await.redirects_to("/"));
    assert!(app
        .owner()
        .get(&format!("/g/scripts/{s}"))
        .await
        .redirects_to("/"));
    assert!(app.anon().get("/g").await.redirects_to("/signin"));
    assert!(app
        .anon()
        .get(&format!("/g/scripts/{s}"))
        .await
        .redirects_to("/signin"));
}

#[tokio::test]
async fn read_view_follows_the_access_rules() {
    let app = TestApp::new();
    let fin = app.add_script("Finalized one", "final", "MAUD\nSay <b>hi</b>.\n");
    let draft = app.add_script("Still a draft", "middle", BODY);
    let out = app.add_script("Not in show", "final", BODY);
    let show = app.add_show("Winter", &[fin, draft]);
    let p = |id: i64| format!("/g/scripts/{id}");

    for kind in [GuestKind::Tech, GuestKind::Cast] {
        let g = app.guest(kind, Some(show), &[]);
        let ok = g.get(&p(fin)).await;
        assert_eq!(ok.status, StatusCode::OK);
        assert!(ok.body.contains("Finalized one"));
        assert!(ok.body.contains("Say &lt;b&gt;hi&lt;/b&gt;."), "escaped");
        assert!(!ok.body.contains("<b>hi</b>"));
        assert_eq!(g.get(&p(draft)).await.status, StatusCode::NOT_FOUND);
        assert_eq!(g.get(&p(out)).await.status, StatusCode::NOT_FOUND);
        assert_eq!(g.get(&p(99999)).await.status, StatusCode::NOT_FOUND);
    }

    // A script that leaves Finalized disappears.
    let g = app.guest(GuestKind::Tech, Some(show), &[]);
    assert_eq!(g.get(&p(fin)).await.status, StatusCode::OK);
    app.db().with(|c| {
        c.execute("UPDATE scripts SET stage = 'middle' WHERE id = ?1", [fin])
            .unwrap()
    });
    assert_eq!(g.get(&p(fin)).await.status, StatusCode::NOT_FOUND);
    assert!(!g.get("/g").await.body.contains("Finalized one"));
    // Archived scripts are hidden too.
    app.db().with(|c| c.execute("UPDATE scripts SET stage = 'final', archived_at = '2026-01-01T00:00:00Z' WHERE id = ?1", [fin]).unwrap());
    assert_eq!(g.get(&p(fin)).await.status, StatusCode::NOT_FOUND);

    // Cowriters: picked scripts at any stage, nothing else (even a finalized one in a show).
    let cw = app.guest(GuestKind::Cowriter, None, &[draft]);
    assert_eq!(cw.get(&p(draft)).await.status, StatusCode::OK);
    assert_eq!(cw.get(&p(out)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(cw.get(&p(fin)).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn expired_or_revoked_codes_see_nothing() {
    let app = TestApp::new();
    let s = app.add_script("A", "final", BODY);
    let show = app.add_show("W", &[s]);
    let (id, _) = app.guest_code(GuestKind::Tech, Some(show), &[], "2999-01-01T00:00:00Z");
    let g = app.guest_client(GuestCtx {
        code_id: id,
        kind: GuestKind::Tech,
    });
    assert_eq!(
        g.get(&format!("/g/scripts/{s}")).await.status,
        StatusCode::OK
    );
    app.db().with(|c| {
        c.execute(
            "UPDATE guest_codes SET expires_at = '2000-01-01T00:00:00Z' WHERE id = ?1",
            [id],
        )
        .unwrap()
    });
    assert!(g.get(&format!("/g/scripts/{s}")).await.is_denied());
    assert!(g.get("/g").await.is_denied());
}

#[tokio::test]
async fn guests_are_kept_off_owner_routes() {
    let app = TestApp::new();
    let s = app.add_script("A", "final", BODY);
    let show = app.add_show("W", &[s]);
    let pages = [
        "/".to_string(),
        "/sketch/guests".into(),
        "/sketch/scripts".into(),
        "/sketch/shows".into(),
        "/sketch/pitches".into(),
        "/sketch/board".into(),
        "/settings".into(),
    ];
    for guest in [
        app.guest(GuestKind::Tech, Some(show), &[]),
        app.guest(GuestKind::Cowriter, None, &[s]),
        app.guest(GuestKind::Cast, Some(show), &[]),
    ] {
        for p in &pages {
            let r = guest.get(p).await;
            assert!(r.is_denied(), "{p} gave {:?}", r.status);
            assert!(!r.body.contains("Guest codes</h1>"));
        }
        for p in ["/api/sketch/notes", "/api/guests"] {
            let r = guest.api(Method::POST, p, Some(json!({}))).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{p}");
        }
    }
}

#[tokio::test]
async fn guest_can_sign_out() {
    let app = TestApp::new();
    let g = app.guest(GuestKind::Cowriter, None, &[]);
    assert_eq!(g.get("/g").await.status, StatusCode::OK);
    let r = g.post_form("/signout", &[]).await;
    assert!(r.status.is_redirection());
    assert!(g.get("/g").await.is_denied());
}

// ------------------------------------------------------------------ bits (issue #103)

#[tokio::test]
async fn guests_read_a_bit_as_regular_text() {
    let app = TestApp::new();
    let body = "MAUD\nHello there.\n[[CUE: Lights]]\nIt died.\n";
    let id = app.add_script("Plants", "final", body);
    app.db().with(|c| {
        c.execute("UPDATE scripts SET is_bit = 1 WHERE id = ?1", [id])
            .unwrap()
    });
    let show = app.add_show("Show", &[id]);
    // the cast picker offers the one part, ME
    let html = app.owner().get("/sketch/guests").await.body;
    assert!(html.contains("ME"), "{html}");
    let res = create(
        &app.owner(),
        json!({"kind": "cowriter", "script_ids": [id]}),
    )
    .await;
    let cowriter = app.guest_client(GuestCtx {
        code_id: res["id"].as_i64().unwrap(),
        kind: GuestKind::Cowriter,
    });
    for g in [
        app.guest(GuestKind::Tech, Some(show), &[]),
        app.guest(GuestKind::Cast, Some(show), &[]),
        cowriter,
    ] {
        let r = g.get(&format!("/g/scripts/{id}")).await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains(
            "<div class=\"page bit\" data-ui=\"script-page\" data-ui-kind=\"shared\" data-variant=\"read\" data-state=\"bit\">"
        ), "{}", r.body);
        assert!(r.body.contains(
            "<p class=\"action\" data-ui=\"script-line\" data-ui-kind=\"shared\" data-variant=\"action\">MAUD</p>"
        ));
        assert!(!r.body.contains("class=\"who\""));
        assert!(r.body.contains("css/script.css"));
    }
}

#[tokio::test]
async fn a_cowriter_snapshot_keeps_the_form_it_was_shared_in() {
    let app = TestApp::new();
    let id = app.add_script("Court", "first", BODY);
    let res = create(
        &app.owner(),
        json!({"kind": "cowriter", "script_ids": [id]}),
    )
    .await;
    let g = app.guest_client(GuestCtx {
        code_id: res["id"].as_i64().unwrap(),
        kind: GuestKind::Cowriter,
    });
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
            Some(json!({ "on": true, "base_version": v })),
        )
        .await;
    assert_eq!(r.status, 200);
    let html = g.get(&format!("/g/scripts/{id}")).await.body;
    assert!(html.contains("class=\"who\""), "{html}");
    assert!(!html.contains("data-state=\"bit\""));
    // a new code shares the bit as a bit
    let res = create(
        &app.owner(),
        json!({"kind": "cowriter", "script_ids": [id]}),
    )
    .await;
    let g2 = app.guest_client(GuestCtx {
        code_id: res["id"].as_i64().unwrap(),
        kind: GuestKind::Cowriter,
    });
    let html = g2.get(&format!("/g/scripts/{id}")).await.body;
    assert!(html.contains("data-state=\"bit\""), "{html}");
    assert!(!html.contains("class=\"who\""));
}
