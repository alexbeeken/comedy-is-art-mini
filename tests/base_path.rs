//! Hosting under a URL sub-path (`core::base`): an empty base changes nothing, scripts
//! build every URL through `CIA.url`, and origin, CSRF and cookies behave behind a
//! prefix-stripping proxy. The crawl of every page under a base is in `security.rs`.

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use comedy_is_art::app::Config;
use comedy_is_art::core::testing::{TestApp, TEST_ORIGIN};
use serde_json::json;

const BASE: &str = "/writing";

// ------------------------------------------------------------------ empty base

#[tokio::test]
async fn without_a_base_responses_are_unchanged() {
    let app = TestApp::new();
    assert_eq!(app.base(), "");
    let owner = app.owner();
    let anon = app.anon();

    let res = owner.get("/").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res
        .body
        .starts_with("<!doctype html>\n<html lang=\"en\" data-theme=\"notebook\">"));
    assert!(!res.body.contains("data-base"));
    assert!(res
        .body
        .contains("<a href=\"/settings\" data-ui=\"nav-link\""));
    assert!(res
        .body
        .contains("<script defer src=\"/static/js/core.js?v="));
    assert!(res.body.contains("href=\"/theme/theme.css?v=notebook-"));

    assert_eq!(anon.get("/").await.location(), Some("/signin"));
    let res = owner.get("/mode/sketch").await;
    assert_eq!(res.location(), Some("/sketch/board"));
    assert_eq!(
        res.header("set-cookie"),
        Some("cia_mode=sketch; Path=/; Max-Age=157680000; SameSite=Lax")
    );
    let res = owner.post_form("/signout", &[]).await;
    assert_eq!(res.location(), Some("/signin"));
    assert!(res.header("set-cookie").unwrap().contains("Path=/;"));

    // Theme stylesheets go out unchanged apart from the version stamped on their own
    // asset URLs (so fonts and images cache for good).
    for theme in ["notebook", "minimal"] {
        let active = comedy_is_art::core::theme::ActiveTheme::resolve(theme);
        let stamp = format!("?v={}", active.version);
        app.state.theme.set(active);
        let res = anon.get("/theme/theme.css").await;
        let file = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("themes/{theme}/theme.css")),
        )
        .unwrap();
        assert_eq!(res.body.replace(&stamp, ""), file, "{theme}");
        if theme == "notebook" {
            assert!(res.body.contains(&format!("patrick-hand.woff2{stamp})")));
        }
        assert_eq!(res.header("etag").unwrap().len(), 27);
    }
    let res = anon.get("/static/css/base.css").await;
    let file = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("static/css/base.css"),
    )
    .unwrap();
    assert_eq!(res.body, file);

    // Error pages.
    let res = anon.get("/no/such").await;
    assert!(res.body.contains("<html lang=\"en\" data-theme="));
    assert!(res.body.contains("<a href=\"/\""));
}

// ------------------------------------------------------------------ config

#[test]
fn base_path_comes_from_the_public_url() {
    let cfg = |url: &str| Config {
        data_dir: std::env::temp_dir(),
        bind: "127.0.0.1:0".into(),
        public_url: url.into(),
    };
    for (url, base, origin, host) in [
        (
            "https://example.org",
            "",
            "https://example.org",
            "example.org",
        ),
        (
            "https://example.org/writing",
            "/writing",
            "https://example.org",
            "example.org",
        ),
        (
            "http://127.0.0.1:9000/a/b",
            "/a/b",
            "http://127.0.0.1:9000",
            "127.0.0.1",
        ),
    ] {
        let c = cfg(url);
        assert!(c.validate().is_ok(), "{url}");
        assert_eq!(c.base_path(), base, "{url}");
        assert_eq!(c.public_origin(), origin, "{url}");
        assert_eq!(c.public_host(), host, "{url}");
    }
    for bad in [
        "https://example.org/a b",
        "https://example.org/../x",
        "https://example.org/x?y",
        "example.org/x",
    ] {
        assert!(cfg(bad).validate().is_err(), "{bad}");
    }
}

// ------------------------------------------------------------------ origin, CSRF, cookies

#[tokio::test]
async fn csrf_and_origin_ignore_the_base_path() {
    let app = TestApp::with_base(BASE);
    let owner = app.owner();
    // The browser's Origin is scheme://host:port only: accepted.
    let res = owner
        .api(Method::POST, "/api/sets", Some(json!({"name": "A"})))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    // An Origin carrying the path, another origin, or a sibling app's page is refused.
    for origin in [
        format!("{TEST_ORIGIN}{BASE}"),
        "http://evil.example".to_string(),
        "http://localhost:9999".to_string(),
    ] {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/sets")
            .header(header::ORIGIN, &origin)
            .header("x-cia", "1")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"name":"B"}"#))
            .unwrap();
        let res = owner.request(req).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{origin}");
    }
    // With a plain-http public URL (development), `http://<Host>` also works, but not
    // another scheme for that host.
    for (origin, want) in [
        ("http://example.org", StatusCode::OK),
        ("https://example.org", StatusCode::FORBIDDEN),
    ] {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/sets")
            .header(header::ORIGIN, origin)
            .header(header::HOST, "example.org")
            .header("x-cia", "1")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"name":"C"}"#))
            .unwrap();
        assert_eq!(owner.request(req).await.status, want, "{origin}");
    }
    // A form post without Origin but with Sec-Fetch-Site: same-origin.
    let req = Request::builder()
        .method(Method::POST)
        .uri("/settings/theme")
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("theme=notebook"))
        .unwrap();
    let res = owner.request(req).await;
    assert_eq!(res.location(), Some("/writing/settings"));
}

#[tokio::test]
async fn cookies_are_scoped_to_the_base_path() {
    let app = TestApp::with_base(BASE);
    // Sign in with the long code: the session cookie is path-scoped, flags unchanged.
    let code = comedy_is_art::features::auth::new_long_code();
    app.db().with(|c| {
        c.execute(
            "UPDATE auth_owner SET code_hash = ?1",
            [comedy_is_art::core::auth::hash_token(&code)],
        )
        .unwrap();
    });
    let res = app.anon().post_form("/signin", &[("code", &code)]).await;
    assert_eq!(res.location(), Some("/writing/"));
    let c = res.header("set-cookie").unwrap();
    assert!(c.starts_with("cia_session="), "{c}");
    assert!(c.contains("Path=/writing/"), "{c}");
    assert!(c.contains("HttpOnly") && c.contains("SameSite=Lax"), "{c}");
    assert!(!c.contains("Secure"), "http public URL: {c}");
    // Signing out clears the same path.
    let res = app.owner().post_form("/signout", &[]).await;
    assert_eq!(res.location(), Some("/writing/signin"));
    let c = res.header("set-cookie").unwrap();
    assert!(
        c.starts_with("cia_session=;") && c.contains("Path=/writing/"),
        "{c}"
    );
    // Mode cookies too.
    for path in ["/mode/sketch", "/inspiration/words"] {
        let res = app.owner().get(path).await;
        for c in res.headers.get_all(header::SET_COOKIE) {
            assert!(c.to_str().unwrap().contains("Path=/writing/;"), "{path}");
        }
    }
}

#[tokio::test]
async fn https_with_a_base_keeps_secure_cookies_and_host_only_rp_id() {
    let cfg = Config {
        data_dir: std::env::temp_dir(),
        bind: "127.0.0.1:0".into(),
        public_url: "https://example.org/writing".into(),
    };
    assert!(cfg.secure_cookies());
    assert_eq!(cfg.public_origin(), "https://example.org");
    assert_eq!(cfg.public_host(), "example.org");
    assert_eq!(cfg.base_path(), "/writing");
}

// ------------------------------------------------------------------ scripts

/// A string literal in a JS file: its text and what precedes it on its line.
struct Lit {
    line: usize,
    before: String,
    text: String,
}

/// String literals of a JS source, skipping comments and regex literals.
fn js_literals(src: &str) -> Vec<Lit> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let (mut i, mut line, mut line_start) = (0, 1, 0);
    // The last significant (non-space) character, to tell a regex from a division.
    let mut prev: Option<char> = None;
    let mut prev_word = String::new();
    while i < b.len() {
        let c = b[i];
        if c == '\n' {
            line += 1;
            line_start = i + 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                if b[i] == '\n' {
                    line += 1;
                    line_start = i + 1;
                }
                i += 1;
            }
            i += 2;
            continue;
        }
        let regex_ok = match prev {
            None => true,
            Some(p) => "(,=:[!&|?{};+-*%<>~^".contains(p) || prev_word == "return",
        };
        if c == '/' && regex_ok {
            i += 1;
            let mut class = false;
            while i < b.len() && (b[i] != '/' || class) && b[i] != '\n' {
                match b[i] {
                    '\\' => i += 1,
                    '[' => class = true,
                    ']' => class = false,
                    _ => {}
                }
                i += 1;
            }
            i += 1;
            while i < b.len() && b[i].is_ascii_alphabetic() {
                i += 1;
            }
            prev = Some('/');
            prev_word.clear();
            continue;
        }
        if c == '\'' || c == '"' || c == '`' {
            let start = i;
            let before: String = b[line_start..start].iter().collect();
            i += 1;
            let mut text = String::new();
            while i < b.len() && b[i] != c {
                if b[i] == '\\' {
                    text.push(b[i]);
                    i += 1;
                }
                if b[i] == '\n' {
                    line += 1;
                    line_start = i + 1;
                }
                text.push(b[i]);
                i += 1;
            }
            i += 1;
            out.push(Lit { line, before, text });
            prev = Some('"');
            prev_word.clear();
            continue;
        }
        if c.is_alphanumeric() || c == '_' || c == '$' {
            let mut w = String::new();
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_' || b[i] == '$') {
                w.push(b[i]);
                i += 1;
            }
            prev = Some('a');
            prev_word = w;
            continue;
        }
        prev = Some(c);
        prev_word.clear();
        i += 1;
    }
    out
}

/// True when a literal starting with `/` is fed straight into the URL helper: the
/// first argument of `CIA.url(` / `CIA.openModal(`, the path argument of
/// `CIA.api(<method>, ` or of a file-local wrapper in `wrappers` that forwards to it, a
/// `data-modal` value (opened by `CIA.openModal`), or a continuation of such a
/// concatenation (`... + '/move'`).
fn goes_through_helper(before: &str, wrappers: &[&str]) -> bool {
    let t = before.trim_end();
    // data-modal and data-star hold app paths: core.js opens them with openModal / api.
    if t.ends_with('+') || t.ends_with("dataset.modal =") || t.ends_with("dataset.star =") {
        return true;
    }
    if t.ends_with("CIA.url(") || t.ends_with("CIA.openModal(") {
        return true;
    }
    // CIA.api('GET', <here>  /  CIA.api(method, <here>  /  call('PUT', <here>
    let Some(rest) = t.strip_suffix(',') else {
        return false;
    };
    let rest = rest.trim_end();
    let (method_ok, call) = if let Some(r) = rest.strip_suffix('\'') {
        match r.rfind('\'') {
            Some(q) => (
                r[q + 1..].chars().all(|c| c.is_ascii_uppercase()),
                r[..q].trim_end(),
            ),
            None => return false,
        }
    } else {
        let ident = rest
            .rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .map(|i| i + 1)
            .unwrap_or(0);
        (ident < rest.len(), rest[..ident].trim_end())
    };
    method_ok
        && (call.ends_with("CIA.api(")
            || wrappers.iter().any(|w| {
                call.strip_suffix('(').is_some_and(|c| {
                    c.ends_with(w)
                        && !c[..c.len() - w.len()]
                            .ends_with(|x: char| x.is_alphanumeric() || x == '.')
                })
            }))
}

/// File-local `function name(method, url, body) { ... CIA.api(method, url, body) ...}`
/// wrappers, which pass their path to the helper untouched.
fn api_wrappers(src: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (i, _) in src.match_indices("function ") {
        let rest = &src[i + 9..];
        let Some(paren) = rest.find('(') else {
            continue;
        };
        let name = &rest[..paren];
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.is_empty() {
            continue;
        }
        let sig = "(method, url, body) {";
        if !rest[paren..].starts_with(sig) {
            continue;
        }
        let body = &rest[paren + sig.len()..];
        let body = &body[..body.find("\n  }").unwrap_or(body.len())];
        if body.contains("CIA.api(method, url, body)") && !body.contains("url =") {
            out.push(name);
        }
    }
    out
}

#[test]
fn scripts_build_every_url_through_the_helper() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("static/js");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "js"))
        .collect();
    files.sort();
    assert!(files.len() > 15);
    let mut bad = Vec::new();
    let mut checked = 0;
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let src = std::fs::read_to_string(f).unwrap();
        let wrappers = api_wrappers(&src);
        // The helper itself (`function url(path)` in core.js) is allowed its '/' checks.
        let helper_lines = (name == "core.js").then(|| {
            let at = src
                .find("  function url(path) {")
                .expect("CIA.url helper in core.js");
            let first = src[..at].lines().count() + 1;
            let len = src[at..]
                .find("\n  }\n")
                .map(|e| src[at..at + e].lines().count())
                .unwrap();
            first..first + len
        });
        for lit in js_literals(&src) {
            let t = &lit.text;
            if !(t.starts_with('/') && !t.starts_with("//")) {
                continue;
            }
            checked += 1;
            if helper_lines.as_ref().is_some_and(|r| r.contains(&lit.line)) {
                continue;
            }
            // `.replace(/_/g, '/')`: a separator, not a URL.
            if t == "/" && lit.before.trim_end().ends_with(',') && lit.before.contains("replace(") {
                continue;
            }
            if !goes_through_helper(&lit.before, &wrappers) {
                bad.push(format!(
                    "{name}:{}: '{t}' after `{}`",
                    lit.line,
                    lit.before.trim()
                ));
            }
        }
    }
    assert!(checked > 50, "{checked}");
    assert!(
        bad.is_empty(),
        "root-absolute URLs must go through CIA.url / CIA.api / CIA.openModal:\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_literal_scanner_sees_what_it_should() {
    let src = r#"
/* '/in/comment' */ // '/also/comment'
var a = CIA.url('/ok');
var r = s.replace(/'/g, "x"), q = /"[a-z]"/.test(s);
CIA.api('POST', '/api/x/' + id + '/move');
window.location.href = '/bad';
function call(method, url, body) {
    return CIA.api(method, url, body);
  }
call('PUT', '/api/y'); x.href = '/z'; recall('DELETE', '/api/w');
"#;
    let lits = js_literals(src);
    let texts: Vec<&str> = lits.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "/ok", "x", "POST", "/api/x/", "/move", "/bad", "PUT", "/api/y", "/z", "DELETE",
            "/api/w"
        ]
    );
    let wrappers = api_wrappers(src);
    assert_eq!(wrappers, ["call"]);
    let ok: Vec<bool> = lits
        .iter()
        .map(|l| goes_through_helper(&l.before, &wrappers))
        .collect();
    assert_eq!(
        ok,
        [true, false, false, true, true, false, false, true, false, false, false]
    );
}

#[tokio::test]
async fn font_preloads_carry_the_base_path() {
    let app = TestApp::with_base(BASE);
    let v = comedy_is_art::core::theme::ActiveTheme::resolve("notebook").version;
    let owner = app.owner();
    let guest = app.guest(comedy_is_art::core::auth::GuestKind::Cowriter, None, &[]);
    for body in [owner.get("/").await.body, guest.get("/g").await.body] {
        for f in ["patrick-hand.woff2", "kalam-bold.woff2"] {
            let link = format!(
                "<link rel=\"preload\" as=\"font\" type=\"font/woff2\" crossorigin href=\"{BASE}/theme/assets/{f}?v={v}\">"
            );
            assert!(body.contains(&link), "{link}");
        }
    }
}
