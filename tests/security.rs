//! Security review checks (issue #27) that cut across features:
//!
//! - every registered route, walked as anonymous, as each guest kind and as revoked and
//!   expired guests: nothing owner-only answers 2xx, and guest routes answer only the
//!   right kind for the right script or show;
//! - the route table here matches the routes registered in `src/`, so a new route
//!   cannot skip the walk;
//! - hostile CBOR/COSE input to the WebAuthn parser;
//! - rate limiter keying and memory bound, `X-Forwarded-For` trust;
//! - `/dev/signin` guard, cookie attributes, cache headers, escaping of script text;
//! - under a base path (`/writing`), every GET page as owner, guest and anonymous sends
//!   no root-absolute URL without the base (HTML attributes, `Location`, cookie paths,
//!   served CSS).

use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use ciborium::value::Value as Cbor;
use comedy_is_art::core::auth::{client_ip, GuestCtx, GuestKind};
use comedy_is_art::core::testing::{Client, TestApp, TestResponse, TEST_ORIGIN};
use comedy_is_art::core::time;
use comedy_is_art::features::auth::passkeys::{
    cose_es256_key, parse_auth_data, Ceremony, MAX_CHALLENGES,
};
use comedy_is_art::features::auth::{limiter_key, AuthState, FREE_FAILURES};
use serde_json::json;

// ------------------------------------------------------------------ route table

/// Who a route is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum For {
    /// Anyone, signed in or not.
    Public,
    /// Only the owner.
    Owner,
    /// The owner and guests of these kinds (each handler then checks the script/show).
    Guests(&'static [GuestKind]),
}

use GuestKind::{Cast, Cowriter, Tech};

/// Every route the app registers: method, path template, who it is for.
const ROUTES: &[(&str, &str, For)] = &[
    // core
    ("GET", "/healthz", For::Public),
    ("GET", "/.well-known/assetlinks.json", For::Public),
    ("GET", "/static/{*path}", For::Public),
    ("GET", "/theme/theme.css", For::Public),
    ("GET", "/theme/assets/{file}", For::Public),
    ("GET", "/mode/{mode}", For::Owner),
    // auth
    ("GET", "/signin", For::Public),
    ("POST", "/signin", For::Public),
    ("GET", "/setup", For::Public),
    ("POST", "/setup", For::Public),
    ("POST", "/signout", For::Public),
    // The PIN and finish-setup steps: public routes that act only on a pending
    // session (tests/credentials.rs).
    ("GET", "/signin/pin", For::Public),
    ("POST", "/signin/pin", For::Public),
    ("GET", "/signin/finish", For::Public),
    ("POST", "/signin/finish", For::Public),
    ("POST", "/api/auth/passkeys/register/start", For::Owner),
    ("POST", "/api/auth/passkeys/register/finish", For::Owner),
    ("POST", "/api/auth/passkeys/signin/start", For::Public),
    ("POST", "/api/auth/passkeys/signin/finish", For::Public),
    ("DELETE", "/api/auth/passkeys/{id}", For::Owner),
    // settings
    ("GET", "/settings", For::Owner),
    ("POST", "/settings/theme", For::Owner),
    ("POST", "/settings/sign-out-everywhere", For::Owner),
    ("GET", "/settings/password", For::Owner),
    ("POST", "/settings/password", For::Owner),
    ("GET", "/settings/pin", For::Owner),
    ("POST", "/settings/pin", For::Owner),
    // home
    ("GET", "/", For::Owner),
    // questions
    ("GET", "/inspiration", For::Owner),
    ("GET", "/inspiration/questions", For::Owner),
    ("GET", "/inspiration/words", For::Owner),
    ("GET", "/api/inspiration/words", For::Owner),
    ("GET", "/questions", For::Owner),
    ("GET", "/inspiration/questions/manage", For::Owner),
    ("GET", "/inspiration/questions/manage/more", For::Owner),
    ("GET", "/inspiration/questions/groups", For::Owner),
    ("GET", "/inspiration/questions/day", For::Owner),
    ("GET", "/questions/manage", For::Owner),
    ("POST", "/api/questions", For::Owner),
    ("GET", "/api/questions/next", For::Owner),
    ("POST", "/api/questions/answers", For::Owner),
    ("POST", "/api/questions/answers/{id}/promote", For::Owner),
    ("POST", "/api/questions/{id}/retire", For::Owner),
    ("POST", "/api/questions/{id}/restore", For::Owner),
    // journal
    ("GET", "/journal", For::Owner),
    ("GET", "/journal/{day}", For::Owner),
    ("GET", "/api/journal", For::Owner),
    ("PUT", "/api/journal/{day}", For::Owner),
    // tape
    ("GET", "/tape", For::Owner),
    ("GET", "/tape/groups", For::Owner),
    ("GET", "/tape/day", For::Owner),
    ("GET", "/tape/{id}", For::Owner),
    ("POST", "/api/tape", For::Owner),
    ("DELETE", "/api/tape/{id}", For::Owner),
    ("POST", "/api/tape/{id}/notes", For::Owner),
    ("PATCH", "/api/tape/{id}/notes/{note_id}", For::Owner),
    ("DELETE", "/api/tape/{id}/notes/{note_id}", For::Owner),
    // calendar
    ("GET", "/calendar", For::Owner),
    ("GET", "/calendar/day/{day}", For::Owner),
    ("GET", "/calendar/routine", For::Owner),
    ("POST", "/api/calendar/events", For::Owner),
    ("PATCH", "/api/calendar/events/{id}", For::Owner),
    ("DELETE", "/api/calendar/events/{id}", For::Owner),
    ("POST", "/api/calendar/routine", For::Owner),
    ("PATCH", "/api/calendar/routine/{id}", For::Owner),
    ("DELETE", "/api/calendar/routine/{id}", For::Owner),
    // google
    ("GET", "/settings/google", For::Owner),
    ("POST", "/settings/google/credentials", For::Owner),
    ("GET", "/settings/google/connect", For::Owner),
    ("GET", "/settings/google/callback", For::Owner),
    ("POST", "/settings/google/sync", For::Owner),
    ("POST", "/settings/google/disconnect", For::Owner),
    // timer
    // standup
    ("GET", "/ideas", For::Owner),
    ("GET", "/standup/ideas", For::Owner),
    ("GET", "/standup/board", For::Owner),
    ("GET", "/standup/board/more", For::Owner),
    ("GET", "/standup/board/filter", For::Owner),
    ("GET", "/standup/board/filter/modal", For::Owner),
    ("GET", "/standup/board/bundle", For::Owner),
    ("GET", "/ideas/more", For::Owner),
    ("GET", "/ideas/earlier", For::Owner),
    ("GET", "/standup/stickies/{id}/modal", For::Owner),
    ("POST", "/api/standup/stickies", For::Owner),
    ("POST", "/api/standup/stickies/{id}/move", For::Owner),
    ("POST", "/api/standup/stickies/{id}/archive", For::Owner),
    ("POST", "/api/standup/stickies/{id}/star", For::Owner),
    ("PUT", "/api/standup/stickies/{id}/text", For::Owner),
    ("PUT", "/api/standup/stickies/{id}/tags", For::Owner),
    // scripts (the sketch board)
    ("GET", "/sketch/board", For::Owner),
    ("GET", "/sketch/board/more", For::Owner),
    ("GET", "/sketch/board/bundle", For::Owner),
    ("GET", "/sketch/pitches", For::Owner),
    ("GET", "/sketch/scripts", For::Owner),
    ("GET", "/sketch/notes/{id}/modal", For::Owner),
    ("POST", "/api/sketch/notes", For::Owner),
    ("PUT", "/api/sketch/notes/{id}", For::Owner),
    ("POST", "/api/scripts/{id}/move", For::Owner),
    ("POST", "/api/scripts/{id}/portfolio", For::Owner),
    ("POST", "/api/scripts/{id}/archive", For::Owner),
    ("POST", "/api/scripts/{id}/star", For::Owner),
    ("POST", "/api/scripts/{id}/bit", For::Owner),
    ("GET", "/api/scripts/{id}/card", For::Owner),
    // editor
    ("GET", "/sketch/scripts/{id}/modal", For::Owner),
    ("GET", "/sketch/scripts/{id}/print", For::Owner),
    ("GET", "/sketch/scripts/{id}/export.fountain", For::Owner),
    ("PUT", "/api/scripts/{id}", For::Owner),
    // shows
    ("GET", "/sketch/shows", For::Owner),
    ("GET", "/sketch/shows/more", For::Owner),
    ("GET", "/api/shows/{id}/candidates", For::Owner),
    ("GET", "/sketch/shows/{id}/tech", For::Owner),
    ("GET", "/g/shows/{id}/tech", For::Guests(&[Tech])),
    ("POST", "/api/shows", For::Owner),
    ("PATCH", "/api/shows/{id}", For::Owner),
    ("DELETE", "/api/shows/{id}", For::Owner),
    ("POST", "/api/shows/{id}/scripts", For::Owner),
    ("DELETE", "/api/shows/{id}/scripts/{script_id}", For::Owner),
    ("POST", "/api/shows/{id}/reorder", For::Owner),
    ("GET", "/api/shows/{id}/versions", For::Guests(&[Tech])),
    // guests
    ("GET", "/sketch/guests", For::Owner),
    ("GET", "/sketch/guests/codes", For::Owner),
    ("GET", "/sketch/guests/scripts", For::Owner),
    ("POST", "/api/guests", For::Owner),
    ("POST", "/api/guests/{id}/revoke", For::Owner),
    ("DELETE", "/api/guests/{id}", For::Owner),
    ("GET", "/g", For::Guests(&[Tech, Cowriter, Cast])),
    (
        "GET",
        "/g/scripts/{id}",
        For::Guests(&[Tech, Cowriter, Cast]),
    ),
    // comments
    ("GET", "/sketch/scripts/{id}/comments", For::Owner),
    ("GET", "/sketch/scripts/{id}/comments/more", For::Owner),
    ("GET", "/g/scripts/{id}/comment", For::Guests(&[Cowriter])),
    ("POST", "/api/g/comments", For::Guests(&[Cowriter])),
    ("GET", "/api/scripts/{id}/comments/count", For::Owner),
    ("POST", "/api/comments/{id}/resolve", For::Owner),
    ("DELETE", "/api/comments/{id}", For::Owner),
    // memorizer
    ("GET", "/sketch/scripts/{id}/memorize", For::Owner),
    ("GET", "/g/scripts/{id}/memorize", For::Guests(&[Cast])),
    ("GET", "/api/memorizer/{id}/lines", For::Guests(&[Cast])),
    ("PUT", "/api/memorizer/{id}/progress", For::Owner),
    // improv
    ("GET", "/improv/games", For::Owner),
    ("GET", "/improv/warmups", For::Owner),
    ("GET", "/improv/suggestions", For::Owner),
    ("GET", "/api/improv/deck", For::Owner),
    // sets
    ("GET", "/standup/sets", For::Owner),
    ("GET", "/api/sets", For::Owner),
    ("GET", "/api/sets/jokes", For::Owner),
    ("POST", "/api/sets", For::Owner),
    ("PUT", "/api/sets/{id}", For::Owner),
    ("DELETE", "/api/sets/{id}", For::Owner),
    ("POST", "/api/sets/{id}/items", For::Owner),
    ("DELETE", "/api/sets/{id}/items/{sticky_id}", For::Owner),
    ("PUT", "/api/sets/{id}/order", For::Owner),
    ("PUT", "/api/sets/stickies/{id}/shorthand", For::Owner),
    ("GET", "/standup/sets/{id}/stage", For::Owner),
    // archive
    ("GET", "/standup/archive", For::Owner),
    ("GET", "/sketch/archive", For::Owner),
    ("GET", "/standup/archive/list", For::Owner),
    ("GET", "/sketch/archive/list", For::Owner),
    ("GET", "/api/archive", For::Owner),
    ("POST", "/api/archive/{kind}/{id}/restore", For::Owner),
    ("DELETE", "/api/archive/{kind}/{id}", For::Owner),
    // portfolio
    ("GET", "/sketch/portfolio", For::Owner),
    ("GET", "/sketch/portfolio/more", For::Owner),
    ("GET", "/sketch/portfolio/{id}", For::Owner),
];

/// Route paths registered in `src/` (string literals, or a `const` of the same file,
/// passed to `.route(`). `/dev/signin` is debug-only and checked on its own.
fn registered_paths() -> BTreeSet<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![root.join("app.rs")];
    let mut stack = vec![root.join("features")];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                files.push(p);
            }
        }
    }
    let mut out = BTreeSet::new();
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap();
        for (i, _) in src.match_indices(".route(") {
            let rest = src[i + 7..].trim_start();
            let path = if let Some(lit) = rest.strip_prefix('"') {
                lit[..lit.find('"').unwrap()].to_string()
            } else {
                let ident: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                let decl = format!("const {ident}: &str = \"");
                let at = src
                    .find(&decl)
                    .unwrap_or_else(|| panic!("{}: route path {ident}", f.display()));
                let lit = &src[at + decl.len()..];
                lit[..lit.find('"').unwrap()].to_string()
            };
            if path != "/dev/signin" {
                out.insert(path);
            }
        }
    }
    out
}

#[test]
fn route_table_matches_the_router() {
    let table: BTreeSet<String> = ROUTES.iter().map(|r| r.1.to_string()).collect();
    let registered = registered_paths();
    let missing: Vec<_> = registered.difference(&table).collect();
    let stale: Vec<_> = table.difference(&registered).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "add new routes to ROUTES in tests/security.rs (missing {missing:?}, stale {stale:?})"
    );
}

// ------------------------------------------------------------------ the walk

struct World {
    app: TestApp,
    /// Finalized, in the show.
    final_in_show: i64,
    /// First draft, in the show.
    draft_in_show: i64,
    /// Finalized, in another show.
    final_elsewhere: i64,
    show: i64,
    other_show: i64,
}

fn world() -> World {
    world_at("")
}

/// The same world, served under the base path `base`.
fn world_at(base: &str) -> World {
    let app = TestApp::with_base(base);
    let body = "MAUD\nHello there.\n\nRON\nHi.\n";
    let final_in_show = app.add_script("In the show", "final", body);
    let draft_in_show = app.add_script("Still a draft", "first", body);
    let final_elsewhere = app.add_script("Other show", "final", body);
    let show = app.add_show("Ours", &[final_in_show, draft_in_show]);
    let other_show = app.add_show("Theirs", &[final_elsewhere]);
    World {
        app,
        final_in_show,
        draft_in_show,
        final_elsewhere,
        show,
        other_show,
    }
}

fn fill(template: &str, script: i64, show: i64) -> String {
    let is_show = template.contains("/shows/");
    let id = if is_show { show } else { script };
    template
        .replace("{*path}", "css/base.css")
        .replace("{mode}", "sketch")
        .replace("{file}", "none.png")
        .replace("{day}", &time::today())
        .replace("{kind}", "script")
        .replace("{note_id}", "1")
        .replace("{sticky_id}", "1")
        .replace("{script_id}", &script.to_string())
        .replace("{id}", &id.to_string())
}

async fn send(c: &Client, method: &str, path: &str, body: serde_json::Value) -> TestResponse {
    let m = Method::from_bytes(method.as_bytes()).unwrap();
    if path.starts_with("/api/") {
        let body = (m != Method::GET && m != Method::DELETE).then_some(body);
        c.api(m, path, body).await
    } else if m == Method::GET {
        c.get(path).await
    } else {
        c.post_form(path, &[("code", "x"), ("minutes", "30")]).await
    }
}

fn comment_body(script: i64) -> serde_json::Value {
    json!({ "comments": [{ "script_id": script, "quote": "Hello there.",
        "start_offset": 0, "end_offset": 12, "text": "Nice" }] })
}

fn check_headers(res: &TestResponse, what: &str) {
    assert!(
        res.header("content-security-policy").is_some_and(
            |c| c.contains("default-src 'self'") && c.contains("frame-ancestors 'none'")
        ),
        "{what}: CSP"
    );
    assert_eq!(
        res.header("x-content-type-options"),
        Some("nosniff"),
        "{what}"
    );
    assert_eq!(res.header("referrer-policy"), Some("same-origin"), "{what}");
    assert_eq!(
        res.header("cross-origin-opener-policy"),
        Some("same-origin"),
        "{what}"
    );
    assert_eq!(
        res.header("cross-origin-resource-policy"),
        Some("same-origin"),
        "{what}"
    );
}

#[tokio::test]
async fn anonymous_and_dead_guests_reach_nothing_private() {
    let w = world();
    let anon = w.app.anon();
    // A revoked and an expired guest session behave like no session at all.
    let (revoked_id, _) = w.app.guest_code(
        Tech,
        Some(w.show),
        &[],
        &time::fmt_utc(chrono::Utc::now() + chrono::Duration::days(5)),
    );
    w.app.db().with(|c| {
        c.execute(
            "UPDATE guest_codes SET revoked_at = ?1 WHERE id = ?2",
            (time::now_utc(), revoked_id),
        )
        .unwrap();
    });
    let revoked = w.app.guest_client(GuestCtx {
        code_id: revoked_id,
        kind: Tech,
    });
    let (expired_id, _) = w.app.guest_code(
        Cast,
        Some(w.show),
        &[],
        &time::fmt_utc(chrono::Utc::now() - chrono::Duration::minutes(1)),
    );
    let expired = w.app.guest_client(GuestCtx {
        code_id: expired_id,
        kind: Cast,
    });

    for (who, c) in [
        ("anon", &anon),
        ("revoked", &revoked),
        ("expired", &expired),
    ] {
        for (method, template, for_) in ROUTES {
            if *for_ == For::Public {
                continue;
            }
            let path = fill(template, w.final_in_show, w.show);
            let res = send(c, method, &path, comment_body(w.final_in_show)).await;
            let what = format!("{who} {method} {path}");
            check_headers(&res, &what);
            assert!(
                res.redirects_to("/signin") || res.status == StatusCode::UNAUTHORIZED,
                "{what}: {} {:?}",
                res.status,
                res.location()
            );
        }
    }
}

#[tokio::test]
async fn guests_reach_only_their_own_routes_and_rows() {
    let w = world();
    let tech = w.app.guest(Tech, Some(w.show), &[]);
    let cast = w.app.guest(Cast, Some(w.show), &[]);
    let cowriter = w.app.guest(Cowriter, None, &[w.draft_in_show]);

    for (kind, c) in [(Tech, &tech), (Cast, &cast), (Cowriter, &cowriter)] {
        // What this guest may open, as (script, show).
        let (mine_script, mine_show) = match kind {
            Tech | Cast => (w.final_in_show, w.show),
            Cowriter => (w.draft_in_show, w.show),
        };
        let not_mine_scripts: Vec<i64> = match kind {
            Tech | Cast => vec![w.draft_in_show, w.final_elsewhere, 9999],
            Cowriter => vec![w.final_in_show, w.final_elsewhere, 9999],
        };
        for (method, template, for_) in ROUTES {
            let what = |path: &str| format!("{kind:?} {method} {path}");
            match for_ {
                For::Public => {}
                For::Owner => {
                    for script in [mine_script, w.final_elsewhere] {
                        let path = fill(template, script, mine_show);
                        let res = send(c, method, &path, comment_body(script)).await;
                        check_headers(&res, &what(&path));
                        assert!(
                            res.is_denied(),
                            "{}: owner-only route answered {} {:?}",
                            what(&path),
                            res.status,
                            res.location()
                        );
                    }
                }
                For::Guests(kinds) => {
                    let allowed = kinds.contains(&kind);
                    // Its own script or show.
                    let path = fill(template, mine_script, mine_show);
                    let res = send(c, method, &path, comment_body(mine_script)).await;
                    check_headers(&res, &what(&path));
                    let own_show_ok = !template.contains("/shows/") || kind == Tech;
                    if allowed && own_show_ok {
                        assert!(
                            res.status.is_success(),
                            "{}: should be allowed, got {} {}",
                            what(&path),
                            res.status,
                            res.body
                        );
                    } else {
                        assert!(
                            !res.status.is_success(),
                            "{}: wrong guest kind answered {}",
                            what(&path),
                            res.status
                        );
                    }
                    // Anything else.
                    if template == &"/g" {
                        continue;
                    }
                    for script in &not_mine_scripts {
                        let path = fill(template, *script, w.other_show);
                        let res = send(c, method, &path, comment_body(*script)).await;
                        assert!(
                            !res.status.is_success(),
                            "{}: someone else's row answered {}",
                            what(&path),
                            res.status
                        );
                    }
                }
            }
        }
    }
    // Comments posted by the walk all went to the cowriter's own script.
    let n: i64 = w.app.db().with(|c| {
        c.query_row(
            "SELECT count(*) FROM comments WHERE script_id != ?1",
            [w.draft_in_show],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(n, 0);
}

#[tokio::test]
async fn guest_pages_never_carry_owner_navigation() {
    let w = world();
    let tech = w.app.guest(Tech, Some(w.show), &[]);
    let cast = w.app.guest(Cast, Some(w.show), &[]);
    let cowriter = w.app.guest(Cowriter, None, &[w.draft_in_show]);
    let s = w.final_in_show;
    for (c, path) in [
        (&tech, "/g".to_string()),
        (&tech, format!("/g/scripts/{s}")),
        (&tech, format!("/g/shows/{}/tech", w.show)),
        (&cast, format!("/g/scripts/{s}/memorize")),
        (&cowriter, format!("/g/scripts/{}/comment", w.draft_in_show)),
    ] {
        let res = c.get(&path).await;
        assert_eq!(res.status, StatusCode::OK, "{path}");
        for owner_link in [
            "href=\"/settings\"",
            "href=\"/sketch/guests\"",
            "id=\"timer-slot\"",
        ] {
            assert!(!res.body.contains(owner_link), "{path} has {owner_link}");
        }
    }
}

// ------------------------------------------------------------------ escaping

#[tokio::test]
async fn script_text_is_escaped_everywhere_it_is_rendered() {
    let app = TestApp::new();
    let evil = "<img src=x onerror=alert(1)>";
    let body = format!("INT. {evil}\n\n{evil}\n\nMAUD {evil}\n{evil}\n\n[[CUE: {evil}]]\n");
    let s = app.add_script(evil, "final", &body);
    let show = app.add_show(evil, &[s]);
    let note = app.add_note(&format!("{evil}\n{evil}\n{evil}"));
    app.db().with(|c| {
        c.execute("UPDATE scripts SET in_portfolio = 1 WHERE id = ?1", [s])
            .unwrap();
    });
    let owner = app.owner();
    let tech = app.guest(Tech, Some(show), &[]);
    let cast = app.guest(Cast, Some(show), &[]);
    let cowriter = app.guest(Cowriter, None, &[s]);
    // The owner also comments-views a session with an evil quote and author.
    let r = cowriter
        .api(
            Method::POST,
            "/api/g/comments",
            Some(
                json!({ "author": evil, "comments": [{ "script_id": s, "quote": evil,
                "start_offset": 0, "end_offset": 3, "text": evil }] }),
            ),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    for (c, path) in [
        (&owner, format!("/sketch/scripts/{s}/modal")),
        (&owner, format!("/sketch/scripts/{s}/print")),
        (&owner, format!("/sketch/scripts/{s}/comments")),
        (&owner, format!("/sketch/shows/{show}/tech")),
        (&owner, format!("/sketch/portfolio/{s}")),
        (&owner, "/sketch/portfolio".to_string()),
        (&owner, "/sketch/board".to_string()),
        (&owner, format!("/sketch/notes/{note}/modal")),
        (&owner, "/ideas".to_string()),
        (&owner, "/sketch/shows".to_string()),
        (&owner, "/sketch/guests".to_string()),
        (&owner, format!("/sketch/scripts/{s}/memorize")),
        (&tech, "/g".to_string()),
        (&tech, format!("/g/scripts/{s}")),
        (&tech, format!("/g/shows/{show}/tech")),
        (&cast, format!("/g/scripts/{s}/memorize")),
        (&cowriter, format!("/g/scripts/{s}")),
        (&cowriter, format!("/g/scripts/{s}/comment")),
    ] {
        let res = c.get(&path).await;
        assert_eq!(res.status, StatusCode::OK, "{path}");
        assert!(!res.body.contains("<img src=x"), "{path} renders raw HTML");
    }
}

// ------------------------------------------------------------------ WebAuthn parser

/// Valid registration authenticator data around `cose` (a CBOR-encoded key).
fn reg_auth_data(cred_id: &[u8], cose: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 32];
    b.push(0x41); // UP | AT
    b.extend_from_slice(&[0, 0, 0, 0]);
    b.extend_from_slice(&[0u8; 16]); // AAGUID
    b.extend_from_slice(&(cred_id.len() as u16).to_be_bytes());
    b.extend_from_slice(cred_id);
    b.extend_from_slice(cose);
    b
}

fn cbor(v: &Cbor) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::ser::into_writer(v, &mut out).unwrap();
    out
}

fn real_cose_key() -> Cbor {
    let sk = p256::ecdsa::SigningKey::from_slice(&[7u8; 32]).unwrap();
    let point = sk.verifying_key().to_sec1_point(false);
    let b = point.as_bytes();
    Cbor::Map(vec![
        (Cbor::Integer(1.into()), Cbor::Integer(2.into())),
        (Cbor::Integer(3.into()), Cbor::Integer((-7).into())),
        (Cbor::Integer((-1).into()), Cbor::Integer(1.into())),
        (Cbor::Integer((-2).into()), Cbor::Bytes(b[1..33].to_vec())),
        (Cbor::Integer((-3).into()), Cbor::Bytes(b[33..65].to_vec())),
    ])
}

#[test]
fn a_valid_key_parses_and_every_truncation_is_refused() {
    let good = reg_auth_data(b"cred", &cbor(&real_cose_key()));
    assert!(parse_auth_data(&good, true).is_ok());
    for n in 0..good.len() {
        assert!(parse_auth_data(&good[..n], true).is_err(), "prefix {n}");
    }
    let mut trailing = good.clone();
    trailing.push(0);
    assert!(parse_auth_data(&trailing, true).is_err());
    // Credential id length pointing past the end.
    let mut long_id = good.clone();
    long_id[53] = 0xff;
    long_id[54] = 0xff;
    assert!(parse_auth_data(&long_id, true).is_err());
}

#[test]
fn hostile_cbor_is_refused_without_crashing() {
    let mut deep = vec![0x81u8; 200_000]; // [[[[ … 200k levels
    deep.push(0x00);
    let mut deep_map = Vec::new();
    for _ in 0..200_000 {
        deep_map.extend_from_slice(&[0xa1, 0x00]); // {0: {0: …
    }
    deep_map.push(0x00);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("deep array", deep),
        ("deep map", deep_map),
        ("indefinite never closed", vec![0x9f; 100_000]),
        (
            "huge map length",
            vec![0xbb, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        ),
        (
            "huge array length",
            vec![0x9b, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        ),
        (
            "huge byte string",
            vec![0x5b, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        ),
        (
            "huge text string",
            vec![0x7b, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00],
        ),
        ("lone break", vec![0xff]),
        ("tag loop", [0xd8u8, 0x18].repeat(50_000)),
        ("empty", vec![]),
    ];
    for (name, bytes) in cases {
        let ad = reg_auth_data(b"cred", &bytes);
        assert!(parse_auth_data(&ad, true).is_err(), "{name}");
        // The same garbage as a sign-in extension block.
        let mut ext = vec![0u8; 32];
        ext.push(0x81); // UP | ED
        ext.extend_from_slice(&[0, 0, 0, 1]);
        ext.extend_from_slice(&bytes);
        assert!(
            parse_auth_data(&ext, false).is_err(),
            "{name} as extensions"
        );
    }
}

#[test]
fn malformed_cose_keys_are_refused() {
    let Cbor::Map(good) = real_cose_key() else {
        unreachable!()
    };
    assert!(cose_es256_key(&Cbor::Map(good.clone())).is_ok());
    let with = |k: i64, v: Cbor| {
        let mut m = good.clone();
        for e in m.iter_mut() {
            if e.0 == Cbor::Integer(k.into()) {
                e.1 = v.clone();
            }
        }
        Cbor::Map(m)
    };
    let mut dup = good.clone();
    dup.push(good[0].clone());
    let mut text_key = good.clone();
    text_key[0].0 = Cbor::Text("1".into());
    let mut missing_y = good.clone();
    missing_y.pop();
    for (name, key) in [
        ("duplicate label", Cbor::Map(dup)),
        ("text label", Cbor::Map(text_key)),
        ("missing y", Cbor::Map(missing_y)),
        ("RSA kty", with(1, Cbor::Integer(3.into()))),
        ("EdDSA alg", with(3, Cbor::Integer((-8).into()))),
        ("P-384", with(-1, Cbor::Integer(2.into()))),
        ("short x", with(-2, Cbor::Bytes(vec![1; 31]))),
        ("long y", with(-3, Cbor::Bytes(vec![1; 33]))),
        ("x as text", with(-2, Cbor::Text("x".repeat(32)))),
        ("off-curve point", with(-3, Cbor::Bytes(vec![1; 32]))),
        ("not a map", Cbor::Array(vec![])),
    ] {
        assert!(cose_es256_key(&key).is_err(), "{name}");
    }
}

#[test]
fn anonymous_signin_starts_cannot_evict_a_registration_challenge() {
    let auth = AuthState::default();
    let ttl = std::time::Duration::from_secs(60);
    let reg = auth.issue_challenge(Ceremony::Register, ttl);
    for _ in 0..MAX_CHALLENGES * 4 {
        auth.issue_challenge(Ceremony::Signin, ttl);
    }
    assert!(auth.take_challenge(&reg, Ceremony::Register));
}

#[test]
fn a_flood_of_signin_starts_cannot_push_out_a_sign_in_in_progress() {
    // Sign-in challenges are derived from the asking browser's cookie, not pooled.
    let auth = AuthState::default();
    let ttl = std::time::Duration::from_secs(60);
    let (mine, my_cookie) = auth.issue_signin_challenge(ttl);
    let mut theirs = Vec::new();
    for _ in 0..10_000 {
        theirs.push(auth.issue_signin_challenge(ttl));
    }
    // Another browser's cookie does not answer for my challenge, nor mine for theirs.
    let (other, other_cookie) = &theirs[0];
    assert!(!auth.take_signin_challenge(&mine, Some(other_cookie)));
    assert!(!auth.take_signin_challenge(other, Some(&my_cookie)));
    assert!(!auth.take_signin_challenge(&mine, None));
    assert!(!auth.take_signin_challenge(&mine, Some("not base64 !")));
    // Mine still works after all of that, exactly once.
    assert!(auth.take_signin_challenge(&mine, Some(&my_cookie)));
    assert!(!auth.take_signin_challenge(&mine, Some(&my_cookie)));
    // Spending thousands of others does not make mine spendable again.
    for (challenge, cookie) in &theirs {
        assert!(auth.take_signin_challenge(challenge, Some(cookie)));
    }
    assert!(!auth.take_signin_challenge(&mine, Some(&my_cookie)));
    // An expired one is refused, and so is one from another process (another key).
    let (old, old_cookie) = auth.issue_signin_challenge(std::time::Duration::ZERO);
    assert!(!auth.take_signin_challenge(&old, Some(&old_cookie)));
    let (foreign, foreign_cookie) = AuthState::default().issue_signin_challenge(ttl);
    assert!(!auth.take_signin_challenge(&foreign, Some(&foreign_cookie)));
}

// ------------------------------------------------------------------ rate limiting

#[test]
fn limiter_memory_is_bounded() {
    let auth = AuthState::default();
    for i in 0..20_000u32 {
        auth.record_failure(IpAddr::from(i.to_be_bytes()));
    }
    assert!(auth.tracked_ips() <= 4096, "{}", auth.tracked_ips());
}

#[test]
fn ipv6_is_limited_per_64() {
    let auth = AuthState::default();
    let ip = |host: u16| IpAddr::from([0x2001, 0xdb8, 1, 2, 0, 0, 0, host]);
    for host in 0..FREE_FAILURES as u16 {
        auth.record_failure(ip(host));
    }
    assert!(
        auth.blocked_for(ip(999)).is_some(),
        "same /64 shares a budget"
    );
    let other = IpAddr::from([0x2001, 0xdb8, 1, 3, 0, 0, 0, 1]);
    assert!(auth.blocked_for(other).is_none());
    let mapped: IpAddr = "::ffff:192.0.2.1".parse().unwrap();
    assert_eq!(limiter_key(mapped), "192.0.2.1".parse::<IpAddr>().unwrap());
}

#[test]
fn forwarded_for_is_trusted_only_from_loopback() {
    let mut h = HeaderMap::new();
    h.insert(
        "x-forwarded-for",
        "198.51.100.7, 203.0.113.9".parse().unwrap(),
    );
    let caddy = SocketAddr::from(([127, 0, 0, 1], 5000));
    let direct = SocketAddr::from(([192, 0, 2, 50], 5000));
    // Caddy appends the real client last; anything before it is client-supplied.
    assert_eq!(
        client_ip(&h, caddy),
        "203.0.113.9".parse::<IpAddr>().unwrap()
    );
    assert_eq!(client_ip(&h, direct), direct.ip());
    h.insert("x-forwarded-for", "not an ip".parse().unwrap());
    assert_eq!(client_ip(&h, caddy), caddy.ip());
}

#[tokio::test]
async fn code_guessing_is_blocked_per_client_behind_the_proxy() {
    let app = TestApp::new();
    let post = |ip: &str| {
        Request::builder()
            .method(Method::POST)
            .uri("/signin")
            .header(header::ORIGIN, comedy_is_art::core::testing::TEST_ORIGIN)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("x-forwarded-for", ip)
            .body(Body::from("code=cia_wrong"))
            .unwrap()
    };
    for _ in 0..FREE_FAILURES {
        let r = app.anon().request(post("203.0.113.9")).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let r = app.anon().request(post("203.0.113.9")).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    // Even the right code is refused while blocked.
    let ok = Request::builder()
        .method(Method::POST)
        .uri("/signin")
        .header(header::ORIGIN, comedy_is_art::core::testing::TEST_ORIGIN)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "203.0.113.9")
        .body(Body::from(format!(
            "code={}",
            comedy_is_art::core::testing::TEST_PASSWORD
        )))
        .unwrap();
    assert_eq!(
        app.anon().request(ok).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    // Another client behind the same proxy is unaffected.
    let r = app.anon().request(post("203.0.113.10")).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

// ------------------------------------------------------------------ sessions, headers

#[tokio::test]
async fn session_cookie_attributes_and_private_caching() {
    let app = TestApp::new();
    let res = app
        .anon()
        .post_form(
            "/signin",
            &[("code", comedy_is_art::core::testing::TEST_PASSWORD)],
        )
        .await;
    assert!(res.redirects_to("/signin/pin"));
    let cookie = res.header("set-cookie").unwrap();
    for attr in [
        "cia_session=",
        "HttpOnly",
        "SameSite=Lax",
        "Path=/",
        "Max-Age=2592000",
    ] {
        assert!(cookie.contains(attr), "{attr}: {cookie}");
    }
    assert!(!cookie.contains("Secure"), "plain http test origin");
    // Private pages are not cached; static files are.
    assert_eq!(
        app.owner().get("/").await.header("cache-control"),
        Some("no-store")
    );
    assert_eq!(
        app.owner()
            .get("/api/shows/1/versions")
            .await
            .header("cache-control"),
        Some("no-store")
    );
    let css = app.anon().get("/static/css/base.css").await;
    assert!(css.header("cache-control").unwrap().contains("immutable"));
}

#[tokio::test]
async fn google_base_urls_are_not_settable_over_http() {
    let app = TestApp::new();
    let owner = app.owner();
    owner
        .post_form(
            "/settings/google/credentials",
            &[
                ("client_id", "id.apps.googleusercontent.com"),
                ("client_secret", "s3cret"),
                ("google_api_url", "http://evil.example"),
                ("google_token_url", "http://evil.example"),
            ],
        )
        .await;
    owner
        .post_form(
            "/settings/theme",
            &[("theme", "notebook"), ("google_auth_url", "x")],
        )
        .await;
    let n: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT count(*) FROM settings WHERE key LIKE 'google_%_url'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(n, 0);
    // The client secret is sealed, never rendered.
    let page = owner.get("/settings/google").await;
    assert!(!page.body.contains("s3cret"));
    let stored: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT count(*) FROM settings WHERE value LIKE '%s3cret%'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(stored, 0);
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn dev_signin_refuses_proxied_requests() {
    let app = TestApp::new();
    let req = Request::builder()
        .uri("/dev/signin")
        .header("x-forwarded-for", "203.0.113.9")
        .body(Body::empty())
        .unwrap();
    let res = app.anon().request(req).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(res.header("set-cookie").is_none());
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn dev_signin_refuses_under_a_base_path() {
    // A base path means a reverse proxy is in front, even if it sent no proxy header.
    let app = TestApp::with_base(BASE);
    let res = app.anon().get("/dev/signin").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(res.header("set-cookie").is_none());
}

// ------------------------------------------------------------------ base path

const BASE: &str = "/writing";

/// Every root-absolute URL in `body` that a browser would follow (URL attributes in
/// HTML, `url()` in CSS) and that does not start with `base/`.
fn stray_urls(body: &str, base: &str) -> Vec<String> {
    let mut out = Vec::new();
    let want = format!("{base}/");
    let mut check = |v: &str| {
        let v = v.split(['"', '\'', ')', ' ']).next().unwrap_or("");
        if v.starts_with('/') && !v.starts_with("//") && !v.starts_with(&want) {
            out.push(v.to_string());
        }
    };
    for attr in ["href", "src", "action", "formaction", "poster", "content"] {
        for q in ['"', '\''] {
            let pat = format!("{attr}={q}");
            for (i, _) in body.match_indices(&pat) {
                check(&body[i + pat.len()..]);
            }
        }
    }
    for (i, _) in body.match_indices("url(") {
        check(body[i + 4..].trim_start().trim_start_matches(['"', '\'']));
    }
    out
}

/// Checks one response under `BASE`; returns the stylesheet app paths it links to.
fn check_based(res: &TestResponse, what: &str) -> Vec<String> {
    let under = format!("{BASE}/");
    if let Some(loc) = res.location() {
        assert!(
            !loc.starts_with('/') || loc.starts_with("//") || loc.starts_with(&under),
            "{what}: Location {loc}"
        );
    }
    for c in res.headers.get_all(header::SET_COOKIE) {
        let c = c.to_str().unwrap();
        let path = c
            .split(';')
            .find_map(|p| p.trim().strip_prefix("Path="))
            .unwrap_or_else(|| panic!("{what}: cookie without Path: {c}"));
        assert!(path.starts_with(&under), "{what}: {c}");
    }
    let ct = res.header("content-type").unwrap_or("");
    if !(ct.starts_with("text/html") || ct.starts_with("text/css")) {
        return Vec::new();
    }
    let stray = stray_urls(&res.body, BASE);
    assert!(stray.is_empty(), "{what}: unprefixed {stray:?}");
    // The CSP is scoped to the base path, and every script the page loads is inside
    // the one folder it allows.
    let csp = res.header("content-security-policy").unwrap_or("");
    let script_dir = format!("{TEST_ORIGIN}{BASE}/static/js/");
    assert!(
        csp.contains(&format!("script-src {script_dir};")),
        "{what}: CSP {csp}"
    );
    for (i, _) in res.body.match_indices("<script") {
        let tag = &res.body[i..i + res.body[i..].find('>').unwrap()];
        let src = tag
            .split("src=\"")
            .nth(1)
            .unwrap_or_else(|| panic!("{what}: inline script {tag}"));
        assert!(
            src.starts_with(&format!("{BASE}/static/js/")),
            "{what}: script {src} outside script-src"
        );
    }
    for (i, _) in res.body.match_indices("rel=\"stylesheet\" href=\"") {
        let href = &res.body[i + "rel=\"stylesheet\" href=\"".len()..];
        assert!(
            href.starts_with(&format!("{BASE}/static/"))
                || href.starts_with(&format!("{BASE}/theme/")),
            "{what}: stylesheet outside style-src"
        );
    }
    if res.body.contains("<html") {
        assert!(
            res.body.contains(&format!("<html data-base=\"{BASE}\"")),
            "{what}: no data-base on <html>"
        );
    }
    let mut css = Vec::new();
    let pat = format!("rel=\"stylesheet\" href=\"{BASE}");
    for (i, _) in res.body.match_indices(&pat) {
        let rest = &res.body[i + pat.len()..];
        css.push(rest[..rest.find('"').unwrap()].replace("&amp;", "&"));
    }
    css
}

#[tokio::test]
async fn under_a_base_path_nothing_points_outside_it() {
    let w = world_at(BASE);
    assert_eq!(w.app.base(), BASE);
    // The notebook theme has url(/theme/assets/...) tokens.
    w.app
        .db()
        .with(|c| comedy_is_art::core::theme::store(c, "notebook").unwrap());
    w.app
        .state
        .theme
        .set(comedy_is_art::core::theme::ActiveTheme::resolve("notebook"));
    let owner = w.app.owner();
    let id = |r: TestResponse| -> i64 { r.json()["id"].as_i64().unwrap() };
    let tape = id(owner
        .api(
            Method::POST,
            "/api/tape",
            Some(json!({"url": "https://youtu.be/dQw4w9WgXcQ"})),
        )
        .await);
    let sticky = id(owner
        .api(
            Method::POST,
            "/api/standup/stickies",
            Some(json!({"kind": "joke", "text": "A joke"})),
        )
        .await);
    let set = id(owner
        .api(Method::POST, "/api/sets", Some(json!({"name": "Open mic"})))
        .await);
    w.app.db().with(|c| {
        c.execute(
            "UPDATE scripts SET in_portfolio = 1 WHERE id = ?1",
            [w.final_in_show],
        )
        .unwrap();
    });
    let fill_for = |template: &str, script: i64| {
        let own = if template.starts_with("/tape/") {
            tape
        } else if template.starts_with("/standup/stickies/") {
            sticky
        } else if template.starts_with("/standup/sets/") {
            set
        } else {
            script
        };
        fill(template, own, w.show)
    };

    let tech = w.app.guest(Tech, Some(w.show), &[]);
    let cast = w.app.guest(Cast, Some(w.show), &[]);
    let cowriter = w.app.guest(Cowriter, None, &[w.draft_in_show]);
    let anon = w.app.anon();
    let mut stylesheets = BTreeSet::new();
    let mut pages = 0;
    for (who, c, script) in [
        ("owner", &owner, w.final_in_show),
        ("tech", &tech, w.final_in_show),
        ("cast", &cast, w.final_in_show),
        ("cowriter", &cowriter, w.draft_in_show),
        ("anon", &anon, w.final_in_show),
    ] {
        for (method, template, _) in ROUTES {
            // The Google connect/callback steps need a configured client; checked below.
            if *method != "GET" || template.starts_with("/settings/google/c") {
                continue;
            }
            let path = fill_for(template, script);
            let res = c.get(&path).await;
            let what = format!("{who} GET {path} ({})", res.status);
            assert!(!res.status.is_server_error(), "{what}: {}", res.body);
            stylesheets.extend(check_based(&res, &what));
            pages += 1;
        }
        // Error pages (themed outside any handler) carry the base too.
        let res = c.get("/no/such/page").await;
        assert_eq!(res.status, StatusCode::NOT_FOUND);
        check_based(&res, &format!("{who} 404"));
    }
    assert!(pages > 150, "{pages}");
    // The redirects themselves.
    assert_eq!(anon.get("/").await.location(), Some("/writing/signin"));
    assert_eq!(
        tech.get("/sketch/scripts").await.location(),
        Some("/writing/g")
    );
    let res = owner.get("/mode/improv").await;
    assert_eq!(res.location(), Some("/writing/improv/games"));
    check_based(&res, "mode switch");
    let res = owner.get("/settings/google/callback?state=x&code=y").await;
    check_based(&res, "google callback");
    // Served stylesheets, including the theme's url(/theme/assets/...) tokens.
    assert!(stylesheets
        .iter()
        .any(|s| s.starts_with("/theme/theme.css")));
    assert!(stylesheets.iter().any(|s| s.starts_with("/static/pinned/")));
    for css in &stylesheets {
        let res = anon.get(css).await;
        assert_eq!(res.status, StatusCode::OK, "{css}");
        check_based(&res, css);
        if css.starts_with("/theme/") {
            assert!(res
                .body
                .contains("url(/writing/theme/assets/stars.svg?v=notebook-"));
        }
    }
    assert_eq!(
        anon.get("/theme/assets/stars.svg").await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn first_run_redirects_and_setup_stay_under_the_base_path() {
    let app = TestApp::empty_with_base(BASE);
    let res = app.anon().get("/").await;
    assert_eq!(res.location(), Some("/writing/setup"));
    let res = app.anon().get("/setup").await;
    assert_eq!(res.status, StatusCode::OK);
    check_based(&res, "setup");
    assert!(res.body.contains("action=\"/writing/setup\""));
}
