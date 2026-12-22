//! Hardening for going public under a sub-path on an origin shared with other apps:
//!
//! - client IP and the shared proxy bucket (no `X-Forwarded-For` behind a proxy);
//! - the rate limiter never forgets a blocked address; the setup code burns after
//!   [`SETUP_MAX_FAILURES`] wrong tries from all clients;
//! - the CSP is limited to the app's own URL space under a base path or https;
//! - CSRF compares the full origin (scheme, host, port);
//! - COOP and CORP on every response.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use comedy_is_art::app::{same_origin, Config, CSP, YOUTUBE_FRAME};
use comedy_is_art::core::auth::{rate_client, RateClient};
use comedy_is_art::core::testing::{TestApp, TestResponse};
use comedy_is_art::features::auth::{
    AuthState, AUTH_BODY_LIMIT, FREE_FAILURES, SETUP_MAX_FAILURES,
};
use serde_json::json;

fn cfg(url: &str) -> Config {
    Config {
        data_dir: std::env::temp_dir(),
        bind: "127.0.0.1:0".into(),
        public_url: url.into(),
        android_certs: Vec::new(),
    }
}

const LOOPBACK: ([u8; 4], u16) = ([127, 0, 0, 1], 40000);

// ------------------------------------------------------------------ client IP

#[test]
fn shared_bucket_only_when_a_proxy_sent_no_usable_forwarded_for() {
    let peer = SocketAddr::from(LOOPBACK);
    let direct = SocketAddr::from(([192, 0, 2, 50], 5000));
    let mut xff = HeaderMap::new();
    xff.insert("x-forwarded-for", "203.0.113.9".parse().unwrap());
    let mut junk = HeaderMap::new();
    junk.insert("x-forwarded-for", "203.0.113.9, unknown".parse().unwrap());
    let none = HeaderMap::new();
    let ip = |s: &str| s.parse::<IpAddr>().unwrap();

    for url in [
        "https://example.org/writing",
        "https://localhost",
        "http://pi.local:8087",
    ] {
        let c = cfg(url);
        assert!(c.behind_proxy(), "{url}");
        assert_eq!(
            rate_client(&xff, peer, &c),
            RateClient {
                ip: ip("203.0.113.9"),
                shared: false
            }
        );
        // The last entry is not an IP: never fall back to an earlier, client-written one.
        assert_eq!(
            rate_client(&junk, peer, &c),
            RateClient {
                ip: peer.ip(),
                shared: true
            },
            "{url}"
        );
        assert!(rate_client(&none, peer, &c).shared, "{url}");
        // A direct (non-loopback) peer is its own bucket, header or not.
        assert_eq!(
            rate_client(&xff, direct, &c),
            RateClient {
                ip: direct.ip(),
                shared: false
            }
        );
    }
    // Local development: loopback really is the client.
    for url in [
        "http://localhost:8087",
        "http://127.0.0.1:8087/w",
        "http://[::1]:8087",
    ] {
        let c = cfg(url);
        assert!(!c.behind_proxy(), "{url}");
        assert!(!rate_client(&none, peer, &c).shared, "{url}");
    }
}

fn signin(code: &str, xff: Option<&str>) -> Request<Body> {
    let mut b = Request::builder()
        .method(Method::POST)
        .uri("/signin")
        .header(header::ORIGIN, "https://example.org")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if let Some(ip) = xff {
        b = b.header("x-forwarded-for", ip);
    }
    b.body(Body::from(format!("code={code}"))).unwrap()
}

#[tokio::test]
async fn without_forwarded_for_anonymous_guessing_cannot_lock_the_owner_out() {
    // Behind TLS, but the proxy forgets X-Forwarded-For: every visitor shares a bucket.
    let app = TestApp::with_public_url("https://example.org/writing");
    let anon = app.anon();
    for i in 0..FREE_FAILURES * 4 {
        let r = anon.request(signin("cia_wrong", None)).await;
        assert!(
            r.status == StatusCode::UNAUTHORIZED || r.status == StatusCode::TOO_MANY_REQUESTS,
            "{i}: {}",
            r.status
        );
    }
    // The shared bucket is backing off: wrong codes are told to wait...
    let r = anon.request(signin("cia_wrong", None)).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.body.contains("Too many attempts"));
    // ...but the owner's password still gets in, and so does a passkey start.
    let r = anon
        .request(signin(comedy_is_art::core::testing::TEST_PASSWORD, None))
        .await;
    assert_eq!(r.location(), Some("/writing/signin/pin"), "{}", r.body);
    let start = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/passkeys/signin/start")
        .header(header::ORIGIN, "https://example.org")
        .header("x-cia", "1")
        .body(Body::empty())
        .unwrap();
    assert_eq!(anon.request(start).await.status, StatusCode::OK);
    // Its success did not reset the shared bucket for the next wrong guess.
    let r = anon.request(signin("cia_wrong", None)).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);

    // With the header, clients are limited one by one as before.
    for _ in 0..FREE_FAILURES {
        anon.request(signin("cia_wrong", Some("203.0.113.9"))).await;
    }
    let r = anon
        .request(signin(
            comedy_is_art::core::testing::TEST_PASSWORD,
            Some("203.0.113.9"),
        ))
        .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    let r = anon
        .request(signin(
            comedy_is_art::core::testing::TEST_PASSWORD,
            Some("203.0.113.10"),
        ))
        .await;
    assert_eq!(r.location(), Some("/writing/signin/pin"));
}

// ------------------------------------------------------------------ request size

#[tokio::test]
async fn sign_in_routes_refuse_large_bodies() {
    let app = TestApp::with_public_url("https://example.org/writing");
    let anon = app.anon();
    let big = "a".repeat(AUTH_BODY_LIMIT + 1);
    let form = |uri: &str| {
        Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::ORIGIN, "https://example.org")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(format!("code={big}")))
            .unwrap()
    };
    assert_eq!(
        anon.request(form("/signin")).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        anon.request(form("/setup")).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    // Signing in is open to anyone; adding a passkey only to the signed-in owner (a stranger is
    // refused before the body is read at all).
    let owner = app.owner();
    for (client, uri) in [
        (&anon, "/api/auth/passkeys/signin/finish"),
        (&owner, "/api/auth/passkeys/register/finish"),
    ] {
        let req = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::ORIGIN, "https://example.org")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-cia", "1")
            .body(Body::from(json!({ "pad": big }).to_string()))
            .unwrap();
        assert_eq!(
            client.request(req).await.status,
            StatusCode::PAYLOAD_TOO_LARGE,
            "{uri}"
        );
    }
    // A normal-sized wrong code is still answered as before.
    assert_eq!(
        anon.request(signin("cia_wrong", None)).await.status,
        StatusCode::UNAUTHORIZED
    );
}

// ------------------------------------------------------------------ limiter, setup code

#[test]
fn a_flood_of_new_addresses_cannot_lift_a_block() {
    let auth = AuthState::default();
    let attacker: IpAddr = "198.51.100.1".parse().unwrap();
    // Long enough a block to outlast the flood below.
    for _ in 0..FREE_FAILURES + 12 {
        auth.record_failure(attacker);
    }
    let before = auth.blocked_for(attacker).expect("blocked");
    assert!(before > Duration::from_secs(60));
    for i in 0..20_000u32 {
        auth.record_failure(IpAddr::from((i | 0x0a00_0000).to_be_bytes()));
    }
    assert!(auth.tracked_ips() <= 4096, "{}", auth.tracked_ips());
    assert!(auth.blocked_for(attacker).is_some(), "block survived");
}

#[test]
fn a_limiter_full_of_blocked_addresses_stays_bounded() {
    let auth = AuthState::default();
    let ip = |i: u32| IpAddr::from((i | 0x0a00_0000).to_be_bytes());
    for i in 0..4096 {
        for _ in 0..FREE_FAILURES + 10 {
            auth.record_failure(ip(i));
        }
    }
    assert_eq!(auth.tracked_ips(), 4096);
    for i in 4096..5000 {
        auth.record_failure(ip(i));
    }
    assert!(auth.tracked_ips() <= 4096);
    assert!(auth.blocked_for(ip(0)).is_some());
    assert!(auth.blocked_for(ip(4095)).is_some());
}

#[test]
fn the_setup_code_burns_after_too_many_wrong_tries() {
    let auth = AuthState::default();
    let code = auth.issue_setup_code(Duration::from_secs(60));
    for _ in 0..SETUP_MAX_FAILURES - 1 {
        assert!(!auth.take_setup_code("000000000000"));
    }
    assert!(!auth.setup_burned());
    assert!(!auth.take_setup_code("000000000001"));
    assert!(auth.setup_burned());
    assert!(
        !auth.take_setup_code(&code),
        "burned: even the right code fails"
    );
}

#[tokio::test]
async fn setup_guesses_from_many_addresses_burn_the_code() {
    let app = TestApp::empty_with_url("https://example.org/writing");
    let code = app.state.auth.issue_setup_code(Duration::from_secs(60));
    let post = |code: &str, ip: String| {
        Request::builder()
            .method(Method::POST)
            .uri("/setup")
            .header(header::ORIGIN, "https://example.org")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("x-forwarded-for", ip)
            .body(Body::from(format!(
                "code={code}&password=long-enough-one&confirm=long-enough-one&pin=2468&pin_confirm=2468"
            )))
            .unwrap()
    };
    let anon = app.anon();
    // One wrong guess per address: no address is ever blocked on its own.
    for i in 0..SETUP_MAX_FAILURES {
        let r = anon
            .request(post("000000000000", format!("203.0.113.{}", i + 1)))
            .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let r = anon.request(post(&code, "192.0.2.1".into())).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(r.body.contains("restart the app"), "{}", r.body);
    assert!(!app.state.owner_exists());
}

// ------------------------------------------------------------------ CSP

#[test]
fn csp_is_limited_to_the_apps_own_url_space() {
    let scoped = |p: &str| {
        format!(
            "default-src {p}; script-src {p}static/js/; style-src {p}static/ {p}theme/; \
             img-src {p}static/ {p}theme/; font-src {p}theme/; connect-src {p}; \
             object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action {p}"
        )
    };
    for (url, want) in [
        (
            "https://example.org/writing",
            scoped("https://example.org/writing/"),
        ),
        ("https://example.org", scoped("https://example.org/")),
        (
            "http://localhost:8087/writing",
            scoped("http://localhost:8087/writing/"),
        ),
        (
            "https://example.org:8443/a/b",
            scoped("https://example.org:8443/a/b/"),
        ),
        // Plain http at a root (development, first setup on the LAN): 'self'.
        ("http://localhost:8087", CSP.to_string()),
        ("http://pi.local:8087", CSP.to_string()),
        // CSP cannot name an IPv6 literal.
        ("http://[::1]:8087/w", CSP.to_string()),
    ] {
        let c = cfg(url);
        assert_eq!(c.csp(None), want, "{url}");
        assert_eq!(
            c.csp(Some(YOUTUBE_FRAME)),
            format!("{want}; frame-src https://www.youtube-nocookie.com"),
            "{url}"
        );
    }
}

/// `(script src, stylesheet href)` URLs in a page.
fn page_urls(body: &str) -> (Vec<String>, Vec<String>) {
    let grab = |pat: &str| -> Vec<String> {
        body.match_indices(pat)
            .map(|(i, _)| {
                let rest = &body[i + pat.len()..];
                rest[..rest.find('"').unwrap()].to_string()
            })
            .collect()
    };
    (
        grab("<script defer src=\""),
        grab("rel=\"stylesheet\" href=\""),
    )
}

fn check_policy_headers(res: &TestResponse, what: &str) {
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
async fn every_script_and_stylesheet_is_allowed_by_the_scoped_csp() {
    let app = TestApp::with_public_url("https://example.org/writing");
    let owner = app.owner();
    let tape = owner
        .api(
            Method::POST,
            "/api/tape",
            Some(json!({"url": "https://youtu.be/dQw4w9WgXcQ"})),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    let script = app.add_script("S", "final", "MAUD\nHi.\n");
    let set = owner
        .api(Method::POST, "/api/sets", Some(json!({"name": "Open mic"})))
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    let mut scripts_seen = 0;
    for path in [
        "/".to_string(),
        "/settings".into(),
        "/settings/google".into(),
        "/tape".into(),
        format!("/tape/{tape}"),
        "/calendar".into(),
        "/ideas".into(),
        "/standup/board".into(),
        "/standup/sets".into(),
        format!("/standup/sets/{set}/stage"),
        "/sketch/board".into(),
        format!("/sketch/scripts/{script}/print"),
        format!("/sketch/scripts/{script}/memorize"),
        "/sketch/shows".into(),
        "/sketch/guests".into(),
        "/improv/games".into(),
        "/inspiration/questions".into(),
    ] {
        let res = owner.get(&path).await;
        assert_eq!(res.status, StatusCode::OK, "{path}");
        check_policy_headers(&res, &path);
        let csp = res.header("content-security-policy").unwrap();
        assert!(
            csp.contains("script-src https://example.org/writing/static/js/;"),
            "{path}: {csp}"
        );
        assert!(!csp.contains("'self'"), "{path}: {csp}");
        let (scripts, styles) = page_urls(&res.body);
        for s in &scripts {
            assert!(s.starts_with("/writing/static/js/"), "{path}: script {s}");
            scripts_seen += 1;
        }
        for s in &styles {
            assert!(
                s.starts_with("/writing/static/") || s.starts_with("/writing/theme/"),
                "{path}: stylesheet {s}"
            );
        }
    }
    assert!(scripts_seen > 20, "{scripts_seen}");
    // Anonymous pages too.
    for path in ["/signin", "/static/js/core.js", "/no/such/page"] {
        check_policy_headers(&app.anon().get(path).await, path);
    }
}

// ------------------------------------------------------------------ CSRF

#[test]
fn csrf_compares_scheme_host_and_port() {
    let host = |h: &str| {
        let mut m = HeaderMap::new();
        m.insert(header::HOST, h.parse().unwrap());
        m
    };
    let c = cfg("https://example.org/writing");
    let h = host("example.org");
    assert!(same_origin(&c, "https://example.org", &h));
    assert!(same_origin(&c, "HTTPS://Example.org", &h));
    for bad in [
        "http://example.org",
        "https://example.org:8443",
        "https://evil.example",
        "https://example.org.evil.example",
        "https://example.org/writing",
        "null",
    ] {
        assert!(!same_origin(&c, bad, &h), "{bad}");
    }
    // Even when the Host header names the attacker's host.
    assert!(!same_origin(
        &c,
        "https://evil.example",
        &host("evil.example")
    ));
    // Plain-http development: the public origin, or http://<Host>.
    let dev = cfg("http://localhost:8087");
    assert!(same_origin(
        &dev,
        "http://localhost:8087",
        &HeaderMap::new()
    ));
    assert!(same_origin(
        &dev,
        "http://127.0.0.1:8087",
        &host("127.0.0.1:8087")
    ));
    assert!(!same_origin(
        &dev,
        "https://127.0.0.1:8087",
        &host("127.0.0.1:8087")
    ));
    assert!(!same_origin(
        &dev,
        "http://127.0.0.1:9999",
        &host("127.0.0.1:8087")
    ));
}

#[tokio::test]
async fn https_app_refuses_writes_from_other_schemes_and_ports() {
    let app = TestApp::with_public_url("https://example.org/writing");
    let owner = app.owner();
    let post = |origin: Option<&str>, site: Option<&str>| {
        let mut b = Request::builder()
            .method(Method::POST)
            .uri("/api/sets")
            .header(header::HOST, "example.org")
            .header("x-cia", "1")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(o) = origin {
            b = b.header(header::ORIGIN, o);
        }
        if let Some(s) = site {
            b = b.header("sec-fetch-site", s);
        }
        b.body(Body::from(r#"{"name":"A"}"#)).unwrap()
    };
    for (origin, site, want) in [
        (Some("https://example.org"), None, StatusCode::OK),
        (Some("http://example.org"), None, StatusCode::FORBIDDEN),
        (Some("https://example.org:444"), None, StatusCode::FORBIDDEN),
        (
            Some("https://evil.example"),
            Some("same-origin"),
            StatusCode::FORBIDDEN,
        ),
        (None, Some("same-origin"), StatusCode::OK),
        (None, Some("same-site"), StatusCode::FORBIDDEN),
        (None, None, StatusCode::FORBIDDEN),
    ] {
        let r = owner.request(post(origin, site)).await;
        assert_eq!(r.status, want, "{origin:?} {site:?}");
    }
}
