//! Theming (docs/THEMING.md): the data-ui registry, the theme packages, theme selection
//! and `/theme/*` serving.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::testing::TestApp;
use comedy_is_art::core::theme::{self, ActiveTheme};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn files(dir: &str, ext: &str) -> Vec<PathBuf> {
    fn walk(p: &Path, ext: &str, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(p).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, ext, out);
            } else if p.extension().is_some_and(|x| x == ext) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&Path::new(ROOT).join(dir), ext, &mut out);
    out.sort();
    out
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap()
}

fn rel(p: &Path) -> String {
    p.strip_prefix(ROOT).unwrap().display().to_string()
}

/// `name -> kind` from the registry tables in docs/THEMING.md: rows `| `name` | kind | ...`.
fn registry() -> BTreeMap<String, String> {
    let doc = read(&Path::new(ROOT).join("docs/THEMING.md"));
    let mut out = BTreeMap::new();
    for line in doc.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() < 4 || !cells[1].starts_with('`') {
            continue;
        }
        let kind = cells[2];
        if !matches!(kind, "shared" | "region" | "unique") {
            continue;
        }
        let name = cells[1].trim_matches('`');
        assert!(
            out.insert(name.to_string(), kind.to_string()).is_none(),
            "{name} is listed twice in docs/THEMING.md"
        );
    }
    assert!(out.len() > 50, "registry not found in docs/THEMING.md");
    out
}

/// Every `--token` documented in docs/THEMING.md's token tables.
fn documented_tokens() -> BTreeSet<String> {
    let doc = read(&Path::new(ROOT).join("docs/THEMING.md"));
    let mut out = BTreeSet::new();
    for line in doc.lines() {
        if let Some(rest) = line.strip_prefix("| `--") {
            if let Some(end) = rest.find('`') {
                out.insert(format!("--{}", &rest[..end]));
            }
        }
    }
    out
}

/// Strips `{# ... #}` comments, then yields `(tag, attributes)` for each opening tag,
/// skipping over `{{ ... }}` and `{% ... %}` inside the tag.
fn open_tags(src: &str) -> Vec<(String, String)> {
    let mut s = String::new();
    let mut rest = src;
    while let Some(i) = rest.find("{#") {
        s.push_str(&rest[..i]);
        rest = rest[i..]
            .find("#}")
            .map(|j| &rest[i + j + 2..])
            .unwrap_or("");
    }
    s.push_str(rest);
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'<' && i + 1 < b.len() && b[i + 1].is_ascii_alphabetic() {
            let start = i + 1;
            let mut j = start;
            while j < b.len() && b[j].is_ascii_alphanumeric() {
                j += 1;
            }
            let tag = s[start..j].to_ascii_lowercase();
            let mut k = j;
            while k < b.len() && b[k] != b'>' {
                if b[k] == b'{' && k + 1 < b.len() && (b[k + 1] == b'{' || b[k + 1] == b'%') {
                    let close = if b[k + 1] == b'{' { "}}" } else { "%}" };
                    k = s[k..].find(close).map(|x| k + x + 2).unwrap_or(b.len());
                    continue;
                }
                k += 1;
            }
            out.push((tag, s[j..k.min(b.len())].to_string()));
            i = k;
        } else {
            i += 1;
        }
    }
    out
}

/// Elements that render nothing a theme could style, or that only carry data.
const NOT_VISUAL: &[&str] = &[
    "html", "head", "meta", "title", "link", "script", "style", "option", "br",
];

fn attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let at = attrs.find(&key)? + key.len();
    let end = attrs[at..].find('"')?;
    Some(&attrs[at..at + end])
}

#[test]
fn every_template_element_is_tagged_from_the_registry() {
    let reg = registry();
    let mut problems = Vec::new();
    let mut used = BTreeSet::new();
    for p in files("templates", "html") {
        for (tag, attrs) in open_tags(&read(&p)) {
            if NOT_VISUAL.contains(&tag.as_str()) {
                continue;
            }
            let (Some(name), Some(kind)) = (attr(&attrs, "data-ui"), attr(&attrs, "data-ui-kind"))
            else {
                problems.push(format!(
                    "{}: <{tag}{attrs}> has no data-ui and data-ui-kind",
                    rel(&p)
                ));
                continue;
            };
            used.insert(name.to_string());
            match reg.get(name) {
                None => problems.push(format!(
                    "{}: data-ui=\"{name}\" is not in the registry",
                    rel(&p)
                )),
                Some(k) if k != kind => problems.push(format!(
                    "{}: data-ui=\"{name}\" says kind {kind}, the registry says {k}",
                    rel(&p)
                )),
                _ => {}
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert!(used.contains("nav") && used.contains("sticky"));
}

/// `'name', 'kind'` pairs as the JS passes them to `ui(...)`.
fn js_pairs(src: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for kind in ["shared", "region", "unique"] {
        let needle = format!("', '{kind}'");
        let mut from = 0;
        while let Some(i) = src[from..].find(&needle) {
            let end = from + i;
            if let Some(start) = src[..end].rfind('\'') {
                let name = &src[start + 1..end];
                if !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                {
                    out.push((name.to_string(), kind.to_string()));
                }
            }
            from = end + needle.len();
        }
    }
    out
}

#[test]
fn every_script_element_is_tagged_from_the_registry() {
    let reg = registry();
    let mut problems = Vec::new();
    for p in files("static/js", "js") {
        let src = read(&p);
        for (name, kind) in js_pairs(&src) {
            match reg.get(&name) {
                None => problems.push(format!("{}: '{name}' is not in the registry", rel(&p))),
                Some(k) if *k != kind => problems.push(format!(
                    "{}: '{name}' is {kind}, the registry says {k}",
                    rel(&p)
                )),
                _ => {}
            }
        }
        for (n, line) in src.lines().enumerate() {
            let at = format!("{}:{}", rel(&p), n + 1);
            // document.createElement('x') with a literal tag is wrapped in ui(...) on the same line.
            let mut rest = line;
            while let Some(i) = rest.find("createElement('") {
                let tag = rest[i + 15..].split('\'').next().unwrap_or("");
                if !matches!(tag, "br" | "script" | "template") && !line.contains("ui(") {
                    problems.push(format!(
                        "{at}: createElement('{tag}') is not tagged with ui(...)"
                    ));
                }
                rest = &rest[i + 15..];
            }
            // Local el('x', ...) helpers: every call on the line is wrapped in ui(...).
            let calls = line.matches(" el('").count() + line.matches("(el('").count();
            let wrapped = line.matches("ui(el('").count();
            if calls > wrapped {
                problems.push(format!("{at}: an el('...') call is not wrapped in ui(...)"));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn rust_markup_uses_registered_names() {
    let reg = registry();
    let mut problems = Vec::new();
    for p in files("src", "rs") {
        let src = read(&p);
        for piece in src.split("data-ui=\\\"").skip(1) {
            let name = piece.split('\\').next().unwrap_or("");
            if !reg.contains_key(name) {
                problems.push(format!(
                    "{}: data-ui \"{name}\" is not in the registry",
                    rel(&p)
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Custom properties a stylesheet defines (`--x:`) and uses (`var(--x`).
fn props(css: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut defined, mut used) = (BTreeSet::new(), BTreeSet::new());
    let name = |s: &str| -> String {
        s.chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect()
    };
    for (i, _) in css.match_indices("--") {
        let n = name(&css[i..]);
        let after = css[i + n.len()..].trim_start();
        if css[..i].ends_with("var(") {
            used.insert(n);
        } else if after.starts_with(':') {
            defined.insert(n);
        }
    }
    (defined, used)
}

#[test]
fn structure_css_uses_only_theme_tokens() {
    let (theme_defs, _) = props(&read(&Path::new(ROOT).join("themes/minimal/theme.css")));
    let mut pinned = BTreeSet::new();
    for p in files("static/pinned", "css") {
        pinned.extend(props(&read(&p)).0);
    }
    let mut problems = Vec::new();
    for p in files("static/css", "css") {
        let css = read(&p);
        let (own, used) = props(&css);
        for t in used {
            if !theme_defs.contains(&t) && !own.contains(&t) && !pinned.contains(&t) {
                problems.push(format!(
                    "{}: var({t}) is not a Minimal theme token",
                    rel(&p)
                ));
            }
        }
        // No colours or font names: those belong to themes.
        let lower = css.to_ascii_lowercase();
        for (i, _) in css.match_indices('#') {
            let hex: String = css[i + 1..]
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            let next = css[i + 1 + hex.len()..].chars().next().unwrap_or(' ');
            if matches!(hex.len(), 3 | 4 | 6 | 8) && !next.is_ascii_alphanumeric() && next != '-' {
                problems.push(format!("{}: hex colour #{hex}", rel(&p)));
            }
        }
        for word in [
            "rgb(",
            "rgba(",
            "hsl(",
            "courier",
            "helvetica",
            "arial",
            "noto",
            "system-ui",
            "monospace",
            "sans-serif",
            "serif;",
        ] {
            if lower.contains(word) {
                problems.push(format!("{}: `{word}` belongs in a theme", rel(&p)));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_minimal_token_is_documented_and_light_comes_first() {
    let css = read(&Path::new(ROOT).join("themes/minimal/theme.css"));
    let (defined, _) = props(&css);
    let doc = documented_tokens();
    let missing: Vec<_> = defined.difference(&doc).collect();
    assert!(missing.is_empty(), "undocumented tokens: {missing:?}");
    let stale: Vec<_> = doc.difference(&defined).collect();
    assert!(
        stale.is_empty(),
        "documented but not defined by Minimal: {stale:?}"
    );
    // The light block outside any media query defines every token, so a theme without a
    // dark palette still renders completely in a dark system.
    let light = &css[..css.find("@media").unwrap_or(css.len())];
    let (light_defs, _) = props(light);
    assert_eq!(light_defs, defined, "every token has a light value");
}

#[test]
fn theme_packages_are_complete() {
    for dir in fs::read_dir(Path::new(ROOT).join("themes")).unwrap() {
        let dir = dir.unwrap().path();
        let name = dir.file_name().unwrap().to_str().unwrap().to_string();
        let json: serde_json::Value =
            serde_json::from_str(&read(&dir.join("theme.json"))).expect("theme.json parses");
        assert_eq!(
            json["name"],
            name.as_str(),
            "{name}: name matches the folder"
        );
        for key in ["label", "description"] {
            assert!(
                json[key].as_str().is_some_and(|s| !s.is_empty()),
                "{name}: {key}"
            );
        }
        assert!(json["dark"].is_boolean(), "{name}: dark");
        for f in json["preload"].as_array().into_iter().flatten() {
            let f = f.as_str().expect("preload entries are file names");
            assert!(
                f.ends_with(".woff2") && dir.join("assets").join(f).is_file(),
                "{name}: preload {f} is a font in assets/"
            );
        }
        assert!(dir.join("theme.css").is_file(), "{name}: theme.css");
        if let Ok(assets) = fs::read_dir(dir.join("assets")) {
            for a in assets {
                let a = a.unwrap().path();
                let ext = a.extension().and_then(|e| e.to_str()).unwrap_or("");
                assert!(
                    matches!(ext, "svg" | "woff2" | "png" | "webp"),
                    "{name}: {} is not a servable asset",
                    a.display()
                );
            }
        }
    }
    assert!(theme::list().iter().any(|t| t.name == "minimal" && t.dark));
}

/// Every `url(...)` in a theme's CSS points at a file in its own `assets/`. A relative
/// `url()` inside a custom property resolves against the stylesheet that *uses* the
/// property (structure CSS under /static/css/), so token values must be absolute
/// (`/theme/assets/x`); plain rules in theme.css may use `assets/x`.
#[test]
fn theme_urls_point_at_their_own_assets() {
    for dir in fs::read_dir(Path::new(ROOT).join("themes")).unwrap() {
        let dir = dir.unwrap().path();
        let name = dir.file_name().unwrap().to_str().unwrap().to_string();
        let raw = read(&dir.join("theme.css"));
        let mut css = String::new();
        let mut rest = raw.as_str();
        while let Some(i) = rest.find("/*") {
            css.push_str(&rest[..i]);
            rest = rest[i..].split_once("*/").map_or("", |(_, r)| r);
        }
        css.push_str(rest);
        for decl in css.split([';', '{', '}']) {
            let mut rest = decl;
            while let Some(i) = rest.find("url(") {
                let after = &rest[i + 4..];
                let end = after.find(')').expect("closed url(");
                let url = after[..end].trim().trim_matches(['"', '\'']);
                rest = &after[end..];
                let is_token = decl.trim_start().starts_with("--");
                let file = if let Some(f) = url.strip_prefix("/theme/assets/") {
                    f
                } else if let Some(f) = url.strip_prefix("assets/") {
                    assert!(
                        !is_token,
                        "{name}: token {decl:?} needs url(/theme/assets/...)"
                    );
                    f
                } else {
                    panic!("{name}: {url:?} is not a theme asset");
                };
                assert!(
                    dir.join("assets").join(file).is_file(),
                    "{name}: {url} does not exist"
                );
            }
        }
    }
}

#[test]
fn notebook_is_a_light_only_theme() {
    let nb = theme::list()
        .into_iter()
        .find(|t| t.name == "notebook")
        .expect("notebook is built in");
    assert!(!nb.dark);
    let css = read(&Path::new(ROOT).join("themes/notebook/theme.css"));
    assert!(!css.contains("prefers-color-scheme"), "no dark palette");
    // It defines every documented token in its one light block.
    let (defined, _) = props(&css);
    let missing: Vec<_> = documented_tokens().difference(&defined).cloned().collect();
    assert!(missing.is_empty(), "notebook misses tokens: {missing:?}");
    // Fonts and drawings stay small (it runs on a Pi Zero).
    let total: u64 = fs::read_dir(Path::new(ROOT).join("themes/notebook/assets"))
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum();
    assert!(total < 300 * 1024, "notebook assets are {total} bytes");
}

// ------------------------------------------------------------------ selection and serving

#[tokio::test]
async fn pages_load_the_active_theme() {
    let app = TestApp::new();
    let v = ActiveTheme::resolve("notebook");
    let href = format!("href=\"/theme/theme.css?v={}\"", v.version);
    let owner = app.owner();
    for path in ["/", "/settings", "/standup/board", "/calendar"] {
        let res = owner.get(path).await;
        assert!(
            res.body
                .contains("<html lang=\"en\" data-theme=\"notebook\">"),
            "{path}"
        );
        assert!(res.body.contains(&href), "{path}");
        let base = res.body.find("css/base.css").unwrap();
        assert!(
            res.body.find(&href).unwrap() > base,
            "{path}: theme after structure"
        );
    }
    let anon = app.anon();
    for path in ["/signin", "/nope"] {
        let res = anon.get(path).await;
        assert!(res.body.contains("data-theme=\"notebook\""), "{path}");
        assert!(res.body.contains(&href), "{path}");
    }
    let guest = app.guest(GuestKind::Cowriter, None, &[]);
    assert!(guest.get("/g").await.body.contains(&href));
}

#[tokio::test]
async fn setup_page_is_themed() {
    let app = TestApp::empty();
    let res = app.anon().get("/setup").await;
    assert!(res.body.contains("data-theme=\"notebook\""));
    let css = app.anon().get("/theme/theme.css").await;
    assert_eq!(css.status, StatusCode::OK, "public before setup too");
}

#[tokio::test]
async fn settings_lists_themes_and_switches() {
    let app = TestApp::new();
    let owner = app.owner();
    let res = owner.get("/settings").await;
    for t in theme::list() {
        assert!(res
            .body
            .contains(&format!("data-theme-option=\"{}\"", t.name)));
        assert!(res.body.contains(&t.description));
    }
    assert!(res.body.contains("data-theme-option=\"notebook\" data-ui=\"theme-option\" data-ui-kind=\"unique\" data-state=\"current\""));

    for bad in ["", "nope", "../minimal", "Minimal", "minimal/../x"] {
        let r = owner.post_form("/settings/theme", &[("theme", bad)]).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad:?}");
    }
    let ok = owner
        .post_form("/settings/theme", &[("theme", "minimal")])
        .await;
    assert!(ok.redirects_to("/settings"));
    let stored: String = app
        .db()
        .with(|c| {
            c.query_row("SELECT value FROM settings WHERE key = 'theme'", [], |r| {
                r.get(0)
            })
        })
        .unwrap();
    assert_eq!(stored, "minimal");
}

#[tokio::test]
async fn only_the_owner_picks_the_theme() {
    let app = TestApp::new();
    let r = app
        .anon()
        .post_form("/settings/theme", &[("theme", "minimal")])
        .await;
    assert!(r.redirects_to("/signin"));
    let g = app.guest(GuestKind::Tech, None, &[]);
    assert!(g
        .post_form("/settings/theme", &[("theme", "minimal")])
        .await
        .redirects_to("/g"));
}

#[tokio::test]
async fn an_unknown_stored_theme_falls_back_to_the_default() {
    let app = TestApp::new();
    app.db().with(|c| theme::store(c, "gone")).unwrap();
    comedy_is_art::app::startup(&app.state);
    assert_eq!(app.state.theme.get().name, "notebook");
    let res = app.owner().get("/").await;
    assert!(res.body.contains("data-theme=\"notebook\""));
}

#[tokio::test]
async fn theme_css_is_public_cached_and_typed() {
    let app = TestApp::new();
    let anon = app.anon();
    let v = app.state.theme.get().version;
    let res = anon.get(&format!("/theme/theme.css?v={v}")).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.header("content-type"), Some("text/css; charset=utf-8"));
    assert_eq!(
        res.header("cache-control"),
        Some("public, max-age=31536000, immutable")
    );
    assert!(res.body.contains("--color-page"));
    let etag = res.header("etag").unwrap().to_string();

    // Without the current version the file is revalidated, not cached blind.
    let plain = anon.get("/theme/theme.css").await;
    assert_eq!(plain.status, StatusCode::OK);
    assert_eq!(
        plain.header("cache-control"),
        Some("public, max-age=0, must-revalidate")
    );
    let stale = anon.get("/theme/theme.css?v=minimal-00000000").await;
    assert_eq!(
        stale.header("cache-control"),
        Some("public, max-age=0, must-revalidate")
    );
    let req = axum::http::Request::builder()
        .uri("/theme/theme.css")
        .header("if-none-match", &etag)
        .body(axum::body::Body::empty())
        .unwrap();
    let again = anon.request(req).await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    assert!(again.body.is_empty());
}

#[tokio::test]
async fn theme_assets_resolve_only_against_the_active_theme() {
    let app = TestApp::new();
    let anon = app.anon();
    // Path tricks never leave the active theme's assets/ folder.
    for path in [
        "/theme/assets/..%2Ftheme.css",
        "/theme/assets/..%2F..%2Fminimal%2Ftheme.json",
        "/theme/assets/%2E%2E%2Ftheme.json",
        "/theme/assets/..",
        "/theme/assets/.hidden.png",
        "/theme/assets/theme.json",
        "/theme/assets/x.html",
        "/theme/assets/x.css",
        "/theme/assets/missing.png",
        "/theme/minimal/theme.css",
        "/theme/theme.json",
        "/theme/../static/css/base.css",
    ] {
        let res = anon.get(path).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{path}");
    }
}

/// Only built-in themes resolve. That an inactive theme's files are unreachable is tested
/// with two fixture themes in `core::theme`'s unit tests (tests/fixtures/themes).
#[test]
fn inactive_or_unknown_themes_are_not_reachable() {
    for name in ["", "x", "../minimal", "minimal/assets", "MINIMAL"] {
        assert!(!theme::exists(name), "{name:?}");
        assert_eq!(ActiveTheme::resolve(name).name, "notebook");
    }
    let v = ActiveTheme::resolve("minimal");
    assert!(v.version.starts_with("minimal-") && v.version.len() == "minimal-".len() + 8);
    assert_eq!(v.css_url(), format!("/theme/theme.css?v={}", v.version));
}

#[tokio::test]
async fn print_and_stage_pin_their_look_after_the_theme() {
    let app = TestApp::new();
    let owner = app.owner();
    let script = app.add_script("T", "final", "INT. A - DAY");
    let id = app
        .db()
        .with(|c| {
            c.execute("INSERT INTO sets (name, created_at) VALUES ('S', 'x')", [])?;
            Ok::<_, rusqlite::Error>(c.last_insert_rowid())
        })
        .unwrap();
    let print = owner
        .get(&format!("/sketch/scripts/{script}/print"))
        .await
        .body;
    let stage = owner.get(&format!("/standup/sets/{id}/stage")).await.body;
    for (body, pin) in [(&print, "pinned/print.css"), (&stage, "pinned/stage.css")] {
        let t = body.find("/theme/theme.css?v=").expect("loads the theme");
        let p = body.find(pin).expect("loads its pinned tokens");
        assert!(p > t, "pinned tokens come after the theme");
        assert!(body.contains("data-theme=\"notebook\""));
    }
}

// ------------------------------------------------------------------ font preload

/// The `<link rel="preload">` hrefs of a page, in order.
fn preload_hrefs(body: &str) -> Vec<String> {
    body.split("<link ")
        .skip(1)
        .map(|t| &t[..t.find('>').unwrap()])
        .filter(|t| t.contains("rel=\"preload\""))
        .map(|t| {
            assert!(
                t.contains("as=\"font\"") && t.contains("type=\"font/woff2\""),
                "{t}"
            );
            assert!(t.contains(" crossorigin "), "crossorigin is required: {t}");
            let i = t.find("href=\"").unwrap() + 6;
            t[i..i + t[i..].find('"').unwrap()].to_string()
        })
        .collect()
}

/// The `url(assets/<file>?v=...)` references of a served stylesheet, resolved against
/// `/theme/` the way the browser does, restricted to woff2 files.
fn css_font_urls(css: &str) -> Vec<String> {
    css.split("url(")
        .skip(1)
        .map(|r| &r[..r.find(')').unwrap()])
        .filter(|u| u.contains(".woff2"))
        .map(|u| format!("/theme/{u}"))
        .collect()
}

#[tokio::test]
async fn notebook_pages_preload_the_fonts_the_stylesheet_requests() {
    let app = TestApp::new();
    let css = app.anon().get("/theme/theme.css").await.body;
    let mut want = css_font_urls(&css);
    want.sort();
    assert_eq!(want.len(), 2);
    let v = ActiveTheme::resolve("notebook").version;
    assert!(
        want.iter().all(|u| u.ends_with(&format!("?v={v}"))),
        "{want:?}"
    );

    let owner = app.owner();
    let guest = app.guest(GuestKind::Cowriter, None, &[]);
    for (who, path, body) in [
        ("owner", "/", owner.get("/").await.body),
        ("owner", "/settings", owner.get("/settings").await.body),
        ("guest", "/g", guest.get("/g").await.body),
        ("anon", "/signin", app.anon().get("/signin").await.body),
    ] {
        let mut got = preload_hrefs(&body);
        // before the stylesheets, so the fetch starts early
        let first_link = body.find("<link rel=\"preload\"").unwrap();
        assert!(
            first_link < body.find("css/base.css").unwrap(),
            "{who} {path}"
        );
        got.sort();
        assert_eq!(
            got, want,
            "{who} {path}: byte-identical to the stylesheet's URLs"
        );
    }
    // and each of them is served, as an immutable font
    for u in &want {
        let r = app.anon().get(u).await;
        assert_eq!(r.status, StatusCode::OK, "{u}");
        assert_eq!(r.header("content-type"), Some("font/woff2"));
        assert!(r.header("cache-control").unwrap().contains("immutable"));
    }
}

#[tokio::test]
async fn a_theme_without_preload_emits_no_preload_links() {
    let app = TestApp::new();
    for t in ["minimal", "bw"] {
        if !theme::exists(t) {
            continue;
        }
        app.state.theme.set(ActiveTheme::resolve(t));
        assert!(ActiveTheme::resolve(t).preload.is_empty(), "{t}");
        let owner = app.owner();
        let guest = app.guest(GuestKind::Cowriter, None, &[]);
        for body in [owner.get("/").await.body, guest.get("/g").await.body] {
            assert!(!body.contains("rel=\"preload\""), "{t}");
        }
    }
    assert!(theme::exists("minimal"));
}

#[test]
fn csp_lets_a_preloaded_font_load_from_the_theme_folder() {
    use comedy_is_art::app::Config;
    for url in ["http://localhost:8188", "https://example.org/writing"] {
        let c = Config {
            data_dir: std::env::temp_dir(),
            bind: "127.0.0.1:0".into(),
            public_url: url.into(),
            android_certs: Vec::new(),
        };
        let csp = c.csp(None);
        // no font-src falls back to default-src, which is 'self' on a plain-http root
        let dir = |name: &str| {
            csp.split("; ")
                .find(|d| d.starts_with(name))
                .map(str::to_string)
        };
        let font = dir("font-src").or_else(|| dir("default-src")).unwrap();
        let base = c.base_path();
        assert!(
            font.contains("'self'") || font.ends_with(&format!("{base}/theme/")),
            "{url}: {font}"
        );
    }
}
