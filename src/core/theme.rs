//! Themes: swappable look packages under `themes/<name>/` (see `docs/THEMING.md`).
//!
//! Every built-in theme is embedded in the binary with `rust-embed`. Exactly one theme is
//! active for the whole install (`settings.theme`, default [`DEFAULT`]); the app keeps its
//! name and version in [`AppState`]. `GET /theme/theme.css` and `GET /theme/assets/{file}`
//! resolve only against the active theme and hand out the embedded bytes as they are: no
//! copies, no cache, and nothing of an inactive theme's stylesheet or assets is ever read.
//! The Settings list reads each theme's small `theme.json`.

use std::sync::{Arc, RwLock};

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use rusqlite::{Connection, OptionalExtension};
use rust_embed::{Embed, RustEmbed};
use serde::Deserialize;

use crate::app::AppState;
use crate::core::auth::Public;

/// The theme a fresh install uses.
pub const DEFAULT: &str = "notebook";

/// The `settings` key holding the active theme's name.
pub const SETTING_KEY: &str = "theme";

#[derive(Embed)]
#[folder = "themes/"]
struct ThemeFiles;

/// The active theme: its name and the version string its URLs carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveTheme {
    /// Directory name under `themes/`, used as `data-theme` on `<html>`.
    pub name: String,
    /// `<name>-<8 hex digits hashed from every file of the theme>`: changes on a switch or
    /// an edit to the stylesheet or any asset.
    pub version: String,
    /// Font files (in `assets/`) the page preloads, from `theme.json`'s `preload`.
    /// Only plain `.woff2` names of files that exist; anything else is dropped.
    pub preload: Vec<String>,
}

impl ActiveTheme {
    /// The theme `name`, or the default theme when `name` is not a built-in theme.
    pub fn resolve(name: &str) -> ActiveTheme {
        resolve_in::<ThemeFiles>(name, DEFAULT)
    }

    /// `/theme/theme.css?v=<version>`.
    pub fn css_url(&self) -> String {
        format!("/theme/theme.css?v={}", self.version)
    }

    /// `/theme/assets/<file>?v=<version>` for each preloaded font: the URL the stylesheet
    /// requests for the same file after [`stamp_assets`], so the preload is used, not repeated.
    pub fn preload_urls(&self) -> Vec<String> {
        self.preload
            .iter()
            .map(|f| format!("/theme/assets/{f}?v={}", self.version))
            .collect()
    }
}

fn resolve_in<E: RustEmbed>(name: &str, default: &str) -> ActiveTheme {
    let name = if exists_in::<E>(name) { name } else { default };
    // Every file of the theme goes into the hash (name and content hash, in name order),
    // so a changed font or doodle changes the version too. Its stylesheet stamps that
    // version on the asset URLs it references (`stamp_assets`), which lets browsers keep
    // them without asking again on every page.
    let hash = if E::get(&format!("{name}/theme.css")).is_some() {
        use sha2::Digest;
        let prefix = format!("{name}/");
        let mut files: Vec<_> = E::iter().filter(|f| f.starts_with(&prefix)).collect();
        files.sort();
        let mut hasher = sha2::Sha256::new();
        for f in files {
            if let Some(file) = E::get(&f) {
                hasher.update(f.as_bytes());
                hasher.update([0]);
                hasher.update(file.metadata.sha256_hash());
            }
        }
        let h = hasher.finalize();
        format!("{:02x}{:02x}{:02x}{:02x}", h[0], h[1], h[2], h[3])
    } else {
        "00000000".into()
    };
    let preload = E::get(&format!("{name}/theme.json"))
        .and_then(|f| serde_json::from_slice::<ThemeInfo>(&f.data).ok())
        .map(|info| {
            info.preload
                .into_iter()
                .filter(|f| {
                    safe_asset_name(f)
                        && f.ends_with(".woff2")
                        && E::get(&format!("{name}/assets/{f}")).is_some()
                })
                .collect()
        })
        .unwrap_or_default();
    ActiveTheme {
        name: name.to_string(),
        version: format!("{name}-{hash}"),
        preload,
    }
}

impl Default for ActiveTheme {
    fn default() -> Self {
        ActiveTheme::resolve(DEFAULT)
    }
}

/// Shared, switchable handle on the active theme (lives in `AppState`).
#[derive(Clone, Debug, Default)]
pub struct ThemeHandle(Arc<RwLock<ActiveTheme>>);

impl ThemeHandle {
    pub fn get(&self) -> ActiveTheme {
        self.0.read().map(|t| t.clone()).unwrap_or_default()
    }

    pub fn set(&self, theme: ActiveTheme) {
        if let Ok(mut t) = self.0.write() {
            *t = theme;
        }
    }
}

/// What the Settings page lists for a theme (from its `theme.json`).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ThemeInfo {
    pub name: String,
    pub label: String,
    pub description: String,
    /// Whether the theme defines a dark palette.
    #[serde(default)]
    pub dark: bool,
    /// Font files in `assets/` to preload on every page (optional).
    #[serde(default)]
    pub preload: Vec<String>,
}

/// True when `themes/<name>/theme.css` is embedded. Checks file names only.
pub fn exists(name: &str) -> bool {
    exists_in::<ThemeFiles>(name)
}

fn exists_in<E: RustEmbed>(name: &str) -> bool {
    valid_name(name) && {
        let want = format!("{name}/theme.css");
        E::iter().any(|p| p == want)
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Every built-in theme, sorted with the default first, then by label.
pub fn list() -> Vec<ThemeInfo> {
    list_in::<ThemeFiles>()
}

fn list_in<E: RustEmbed>() -> Vec<ThemeInfo> {
    let mut out: Vec<ThemeInfo> = E::iter()
        .filter_map(|p| {
            let name = p.strip_suffix("/theme.json")?.to_string();
            if !exists_in::<E>(&name) {
                return None;
            }
            let file = E::get(&p)?;
            let info: ThemeInfo = serde_json::from_slice(&file.data).ok()?;
            (info.name == name).then_some(info)
        })
        .collect();
    out.sort_by(|a, b| {
        (a.name != DEFAULT, a.label.to_lowercase())
            .cmp(&(b.name != DEFAULT, b.label.to_lowercase()))
    });
    out
}

/// The theme stored in `settings.theme` (the default when unset or unknown).
pub fn load(conn: &Connection) -> ActiveTheme {
    let name: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [SETTING_KEY],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    ActiveTheme::resolve(name.as_deref().unwrap_or(DEFAULT))
}

/// Stores `name` as the active theme. The caller checks [`exists`] first.
pub fn store(conn: &Connection, name: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [SETTING_KEY, name],
    )
    .map(|_| ())
}

// ------------------------------------------------------------------ serving

#[derive(Deserialize)]
pub(crate) struct VersionQuery {
    v: Option<String>,
}

/// Content type for a servable theme file, by extension. `None`: not served.
fn content_type(file: &str) -> Option<&'static str> {
    let ext = file.rsplit_once('.')?.1;
    Some(match ext {
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "png" => "image/png",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// A plain asset file name: `[A-Za-z0-9._-]`, no leading dot, no `..`.
fn safe_asset_name(file: &str) -> bool {
    !file.is_empty()
        && file.len() <= 100
        && !file.starts_with('.')
        && !file.contains("..")
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// `salt` is the base path for a stylesheet (its `url()`s are rewritten with it on the
/// way out, see `core::base`), so the ETag changes with it; `""` otherwise.
fn serve<E: RustEmbed>(
    path: &str,
    ct: &'static str,
    versioned: bool,
    headers: &HeaderMap,
    salt: &str,
    stamp: Option<&str>,
) -> Response {
    let Some(file) = E::get(path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let h = file.metadata.sha256_hash();
    let mut etag = format!(
        "\"{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]
    );
    if !salt.is_empty() {
        use sha2::Digest;
        let s = sha2::Sha256::digest(salt.as_bytes());
        etag.push_str(&format!(
            "-{:02x}{:02x}{:02x}{:02x}",
            s[0], s[1], s[2], s[3]
        ));
    }
    etag.push('"');
    // Versioned URLs never change content: cache for a year. Plain URLs (an asset
    // referenced from theme.css) are cached too but revalidated by ETag, so a theme
    // switch is picked up even when two themes share a file name.
    let cache = if versioned {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=0, must-revalidate"
    };
    let etag_value = HeaderValue::from_str(&etag).unwrap_or(HeaderValue::from_static("\"0\""));
    if headers
        .get(header::IF_NONE_MATCH)
        .is_some_and(|v| v.as_bytes() == etag.as_bytes())
    {
        return (
            StatusCode::NOT_MODIFIED,
            [
                (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
                (header::ETAG, etag_value),
            ],
        )
            .into_response();
    }
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(ct)),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
            (header::ETAG, etag_value),
        ],
        match stamp {
            Some(version) => {
                stamp_assets(&String::from_utf8_lossy(&file.data), version).into_bytes()
            }
            None => file.data.into_owned(),
        },
    )
        .into_response()
}

/// Adds `?v=<version>` to the stylesheet's references to its own assets (`url(assets/x)`
/// and `url(/theme/assets/x)`, bare or quoted, without a query of their own).
/// [`asset_response`] answers such a URL as immutable, so the theme's fonts and images
/// come straight from the browser cache. Without this each page load revalidated every
/// one of them, and text drawn in a fallback font jumped when the real font arrived.
fn stamp_assets(css: &str, version: &str) -> String {
    let mut out = String::with_capacity(css.len() + 1024);
    let mut rest = css;
    while let Some(i) = rest.find("url(") {
        out.push_str(&rest[..i + 4]);
        rest = &rest[i + 4..];
        let ws = rest.len() - rest.trim_start().len();
        out.push_str(&rest[..ws]);
        rest = &rest[ws..];
        if let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
            out.push(q);
            rest = &rest[1..];
        }
        if !(rest.starts_with("assets/") || rest.starts_with("/theme/assets/")) {
            continue;
        }
        let end = rest
            .find(|c: char| matches!(c, ')' | '"' | '\'') || c.is_whitespace())
            .unwrap_or(rest.len());
        let url = &rest[..end];
        out.push_str(url);
        if !url.contains(['?', '#']) {
            out.push_str("?v=");
            out.push_str(version);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// `GET /theme/theme.css[?v=<version>]`: the active theme's stylesheet.
pub(crate) async fn serve_css(
    _: Public,
    State(state): State<AppState>,
    Query(q): Query<VersionQuery>,
    headers: HeaderMap,
) -> Response {
    css_response::<ThemeFiles>(
        &state.theme.get(),
        q.v.as_deref(),
        &headers,
        state.config.base_path(),
    )
}

/// The active theme's `theme.css`. Only `theme`'s own folder is ever looked at.
fn css_response<E: RustEmbed>(
    theme: &ActiveTheme,
    v: Option<&str>,
    headers: &HeaderMap,
    base: &str,
) -> Response {
    let versioned = v == Some(theme.version.as_str());
    // The body carries the base path and the version, so both are part of the ETag.
    serve::<E>(
        &format!("{}/theme.css", theme.name),
        "text/css; charset=utf-8",
        versioned,
        headers,
        &format!("{base}|{}", theme.version),
        Some(&theme.version),
    )
}

/// `GET /theme/assets/{file}[?v=<version>]`: a file from the active theme's `assets/`.
pub(crate) async fn serve_asset(
    _: Public,
    State(state): State<AppState>,
    Path(file): Path<String>,
    Query(q): Query<VersionQuery>,
    headers: HeaderMap,
) -> Response {
    asset_response::<ThemeFiles>(&state.theme.get(), &file, q.v.as_deref(), &headers)
}

/// A file from `theme`'s `assets/` folder. Only that folder is ever looked at.
fn asset_response<E: RustEmbed>(
    theme: &ActiveTheme,
    file: &str,
    v: Option<&str>,
    headers: &HeaderMap,
) -> Response {
    if !safe_asset_name(file) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(ct) = content_type(file).filter(|ct| *ct != "text/css; charset=utf-8") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let versioned = v == Some(theme.version.as_str());
    serve::<E>(
        &format!("{}/assets/{file}", theme.name),
        ct,
        versioned,
        headers,
        "",
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two fixture themes: `alpha` (light and dark, with assets) and `beta` (light only).
    #[derive(Embed)]
    #[folder = "tests/fixtures/themes/"]
    struct Fixtures;

    fn status(r: &Response) -> StatusCode {
        r.status()
    }

    fn header_of(r: &Response, h: header::HeaderName) -> Option<String> {
        r.headers().get(h).map(|v| v.to_str().unwrap().to_string())
    }

    #[test]
    fn fixture_list_and_resolve() {
        let list = list_in::<Fixtures>();
        let names: Vec<_> = list.iter().map(|t| (t.name.as_str(), t.dark)).collect();
        assert_eq!(names, [("alpha", true), ("beta", false)]);
        assert_eq!(resolve_in::<Fixtures>("beta", "alpha").name, "beta");
        assert_eq!(resolve_in::<Fixtures>("gamma", "alpha").name, "alpha");
        assert_eq!(resolve_in::<Fixtures>("../beta", "alpha").name, "alpha");
        let a = resolve_in::<Fixtures>("alpha", "alpha");
        let b = resolve_in::<Fixtures>("beta", "alpha");
        assert_ne!(a.version, b.version, "a switch changes the URL");
    }

    #[test]
    fn only_the_active_theme_is_reachable() {
        let alpha = resolve_in::<Fixtures>("alpha", "alpha");
        let beta = resolve_in::<Fixtures>("beta", "alpha");
        let h = HeaderMap::new();
        // alpha active: its assets are served, beta's are not reachable by any name.
        let ok = asset_response::<Fixtures>(&alpha, "dot.svg", None, &h);
        assert_eq!(status(&ok), StatusCode::OK);
        assert_eq!(
            header_of(&ok, header::CONTENT_TYPE).as_deref(),
            Some("image/svg+xml")
        );
        for file in [
            "only-beta.svg",
            "../beta/assets/only-beta.svg",
            "..%2Fbeta%2Fassets%2Fonly-beta.svg",
            "beta/assets/only-beta.svg",
        ] {
            let r = asset_response::<Fixtures>(&alpha, file, None, &h);
            assert_eq!(status(&r), StatusCode::NOT_FOUND, "{file}");
        }
        // beta active: the reverse.
        assert_eq!(
            status(&asset_response::<Fixtures>(
                &beta,
                "only-beta.svg",
                None,
                &h
            )),
            StatusCode::OK
        );
        assert_eq!(
            status(&asset_response::<Fixtures>(&beta, "dot.svg", None, &h)),
            StatusCode::NOT_FOUND
        );
        // theme.css follows the active theme.
        let css = css_response::<Fixtures>(&beta, Some(&beta.version), &h, "");
        assert_eq!(status(&css), StatusCode::OK);
        assert_eq!(
            header_of(&css, header::CACHE_CONTROL).as_deref(),
            Some("public, max-age=31536000, immutable")
        );
        // An old version (the theme before a switch) is not served as immutable.
        let old = css_response::<Fixtures>(&beta, Some(&alpha.version), &h, "");
        assert_eq!(
            header_of(&old, header::CACHE_CONTROL).as_deref(),
            Some("public, max-age=0, must-revalidate")
        );
    }

    #[test]
    fn stylesheet_asset_urls_carry_the_version() {
        let css = "a{src:url(assets/f.woff2) format(\"woff2\")} b{x:url( '/theme/assets/p.svg' )} \
                   c{x:url(\"assets/q.svg?v=1\")} d{x:url(/static/x.png)} e{x:url(data:image/png;base64,AA)}";
        let out = stamp_assets(css, "t-12345678");
        assert!(out.contains("url(assets/f.woff2?v=t-12345678) format(\"woff2\")"));
        assert!(out.contains("url( '/theme/assets/p.svg?v=t-12345678' )"));
        assert!(out.contains("url(\"assets/q.svg?v=1\")"));
        assert!(out.contains("url(/static/x.png)"));
        assert!(out.contains("url(data:image/png;base64,AA)"));
    }

    #[test]
    fn css_etag_varies_with_the_base_path() {
        let alpha = resolve_in::<Fixtures>("alpha", "alpha");
        let h = HeaderMap::new();
        let root = css_response::<Fixtures>(&alpha, None, &h, "");
        let sub = css_response::<Fixtures>(&alpha, None, &h, "/writing");
        let (root, sub) = (
            header_of(&root, header::ETAG).unwrap(),
            header_of(&sub, header::ETAG).unwrap(),
        );
        // file hash, then a salt from the base path and the theme version (the body
        // carries both: rewritten url()s and stamped asset URLs)
        assert_eq!(root.len(), 27, "hash-salt: {root}");
        assert_ne!(root, sub);
        assert!(sub.starts_with(&root[..17]) && sub.ends_with('"'));
        // Each base path revalidates with its own ETag only.
        let mut inm = HeaderMap::new();
        inm.insert(header::IF_NONE_MATCH, HeaderValue::from_str(&sub).unwrap());
        assert_eq!(
            status(&css_response::<Fixtures>(&alpha, None, &inm, "/writing")),
            StatusCode::NOT_MODIFIED
        );
        inm.insert(header::IF_NONE_MATCH, HeaderValue::from_str(&root).unwrap());
        assert_eq!(
            status(&css_response::<Fixtures>(&alpha, None, &inm, "/writing")),
            StatusCode::OK
        );
    }

    #[test]
    fn fixture_content_types_and_refusals() {
        let alpha = resolve_in::<Fixtures>("alpha", "alpha");
        let h = HeaderMap::new();
        for (file, ct) in [
            ("dot.svg", "image/svg+xml"),
            ("face.woff2", "font/woff2"),
            ("tile.png", "image/png"),
            ("tile.webp", "image/webp"),
        ] {
            let r = asset_response::<Fixtures>(&alpha, file, Some(&alpha.version), &h);
            assert_eq!(status(&r), StatusCode::OK, "{file}");
            assert_eq!(
                header_of(&r, header::CONTENT_TYPE).as_deref(),
                Some(ct),
                "{file}"
            );
            assert_eq!(
                header_of(&r, header::CACHE_CONTROL).as_deref(),
                Some("public, max-age=31536000, immutable")
            );
        }
        // Present in the folder but not a servable type.
        assert_eq!(
            status(&asset_response::<Fixtures>(&alpha, "notes.txt", None, &h)),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn preload_names_are_validated() {
        // alpha lists its font plus names that must be dropped
        let alpha = resolve_in::<Fixtures>("alpha", "alpha");
        assert_eq!(alpha.preload, ["face.woff2"]);
        assert_eq!(
            alpha.preload_urls(),
            [format!("/theme/assets/face.woff2?v={}", alpha.version)]
        );
        assert!(resolve_in::<Fixtures>("beta", "alpha").preload.is_empty());
    }

    #[test]
    fn asset_names() {
        for ok in ["paper.png", "a-b_c.woff2", "x.svg"] {
            assert!(safe_asset_name(ok), "{ok}");
        }
        for bad in [
            "", "../x.png", ".x.png", "a/b.png", "a\\b.png", "a..b.png", "%2e.png",
        ] {
            assert!(!safe_asset_name(bad), "{bad}");
        }
    }

    #[test]
    fn content_types() {
        assert_eq!(content_type("a.svg"), Some("image/svg+xml"));
        assert_eq!(content_type("a.woff2"), Some("font/woff2"));
        assert_eq!(content_type("a.png"), Some("image/png"));
        assert_eq!(content_type("a.webp"), Some("image/webp"));
        assert_eq!(content_type("a.json"), None);
        assert_eq!(content_type("a.html"), None);
        assert_eq!(content_type("noext"), None);
    }

    #[test]
    fn default_theme_is_embedded() {
        assert!(exists(DEFAULT));
        assert!(!exists("../minimal"));
        assert!(!exists("Minimal"));
        let t = ActiveTheme::resolve("no-such-theme");
        assert_eq!(t.name, DEFAULT);
        assert!(t.version.starts_with(&format!("{DEFAULT}-")));
        assert!(list().iter().any(|i| i.name == DEFAULT));
    }
}
