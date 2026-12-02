//! Hosting under a URL sub-path (`https://example.org/writing/`).
//!
//! The base path is the path part of `COMEDY_PUBLIC_URL` (`/writing`; empty at a domain
//! root). The reverse proxy strips it before the request reaches the app, so routes,
//! handlers and templates keep using root-absolute app paths (`/sketch/scripts`). Only
//! what the app *sends out* is prefixed, in one place, by [`layer`]:
//!
//! - `Location` headers that start with a single `/`;
//! - the `Path` of every `Set-Cookie` (`Path=/` → `Path=/writing/`), so the app's cookies
//!   never reach other apps on the same origin;
//! - `text/html` bodies: root-absolute `href`, `src`, `action`, `formaction` and `poster`
//!   attributes, plus `data-base="/writing"` on `<html>` for scripts (`CIA.url`);
//! - `text/css` bodies: root-absolute `url(...)`.
//!
//! With an empty base the layer returns the response untouched (byte-identical).
//!
//! The HTML rewrite only matches `<space>attr="/`. Text from users never contains a raw
//! `"` inside markup (askama escapes it as `&#34;`, Fountain rendering as `&quot;`, JSON
//! as `\"`), so user text can neither be altered nor used to plant a rewritten URL.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::app::AppState;

/// HTML attributes whose root-absolute values get the base path.
const URL_ATTRS: &[&str] = &["href", "src", "action", "formaction", "poster"];

/// The base path of a public URL (`https://h/writing` → `/writing`, `https://h` → ``).
/// Errors on anything but `http(s)://host[:port]` followed by zero or more segments of
/// `[A-Za-z0-9._-]` (no `.`/`..` segments, no query, no fragment). A trailing slash is
/// dropped.
pub fn base_path_of(public_url: &str) -> Result<String, String> {
    let rest = public_url
        .strip_prefix("https://")
        .or_else(|| public_url.strip_prefix("http://"))
        .ok_or_else(|| {
            format!("COMEDY_PUBLIC_URL must start with http:// or https:// (got {public_url:?})")
        })?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if host.is_empty() || host.contains(['?', '#', '@']) {
        return Err(format!(
            "COMEDY_PUBLIC_URL has no usable host (got {public_url:?})"
        ));
    }
    let path = path.trim_end_matches('/');
    if !valid_base(path) {
        return Err(format!(
            "COMEDY_PUBLIC_URL path must be segments of letters, digits, '.', '_' or '-' \
             (got {path:?})"
        ));
    }
    Ok(path.to_string())
}

/// `""` or `/seg[/seg...]` with segments of `[A-Za-z0-9._-]`, none `.` or `..`.
pub fn valid_base(base: &str) -> bool {
    if base.is_empty() {
        return true;
    }
    let Some(rest) = base.strip_prefix('/') else {
        return false;
    };
    rest.split('/').all(|seg| {
        !seg.is_empty()
            && seg != "."
            && seg != ".."
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    })
}

/// True for an app path that needs the base: `/x`, not `//host` or `/\host`.
fn root_absolute(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b[0] == b'/' && b.get(1).is_none_or(|c| *c != b'/' && *c != b'\\')
}

/// `/x` → `<base>/x`; anything else (absolute URLs, `//`, relative) unchanged.
pub fn prefix(base: &str, path: &str) -> String {
    if root_absolute(path) {
        format!("{base}{path}")
    } else {
        path.to_string()
    }
}

/// Prefixes root-absolute URL attributes and marks `<html>` with `data-base`.
pub fn rewrite_html(html: &str, base: &str) -> String {
    if base.is_empty() {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len() + 256);
    let mut rest = html;
    // `data-base` on the document element, if this is a whole page.
    if let Some(i) = find_html_tag(rest) {
        out.push_str(&rest[..i + 5]);
        out.push_str(" data-base=\"");
        out.push_str(base);
        out.push('"');
        rest = &rest[i + 5..];
    }
    while let Some(i) = rest.find("=\"/") {
        let value = &rest[i + 2..];
        let before = &rest[..i];
        let name_start = before
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .map(|j| j + 1)
            .unwrap_or(0);
        let name = &before[name_start..];
        let spaced = before[..name_start]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_whitespace());
        out.push_str(&rest[..i + 2]);
        if spaced && URL_ATTRS.contains(&name) && root_absolute(value) {
            out.push_str(base);
        }
        rest = value;
    }
    out.push_str(rest);
    out
}

/// Index of `<html` (followed by a space or `>`) if it opens the document.
fn find_html_tag(s: &str) -> Option<usize> {
    let head = &s[..s.len().min(512)];
    let i = head.find("<html")?;
    matches!(s.as_bytes().get(i + 5), Some(b' ' | b'>' | b'\n')).then_some(i)
}

/// Prefixes root-absolute `url(...)` references (bare or quoted).
pub fn rewrite_css(css: &str, base: &str) -> String {
    if base.is_empty() {
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len() + 256);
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
        if root_absolute(rest) {
            out.push_str(base);
        }
    }
    out.push_str(rest);
    out
}

/// Gives a `Set-Cookie` value's root-absolute `Path` the base (`Path=/` → `Path=/b/`).
pub fn rewrite_cookie(set_cookie: &str, base: &str) -> String {
    set_cookie
        .split(';')
        .map(|part| {
            let t = part.trim_start();
            let lead = &part[..part.len() - t.len()];
            match t.split_once('=') {
                Some((k, v)) if k.trim().eq_ignore_ascii_case("path") && root_absolute(v) => {
                    format!("{lead}{}={base}{v}", k.trim())
                }
                _ => part.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Response layer (outermost): applies the base path to everything the app sends out.
pub async fn layer(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let res = next.run(req).await;
    let base = state.config.base_path();
    if base.is_empty() {
        return res;
    }
    apply(res, base).await
}

/// The rewrite behind [`layer`], for a non-empty `base`.
pub async fn apply(mut res: Response, base: &str) -> Response {
    let h = res.headers_mut();
    if let Some(loc) = h.get(header::LOCATION).and_then(|v| v.to_str().ok()) {
        if root_absolute(loc) {
            if let Ok(v) = HeaderValue::from_str(&prefix(base, loc)) {
                h.insert(header::LOCATION, v);
            }
        }
    }
    let cookies: Vec<HeaderValue> = h
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| match v.to_str() {
            Ok(s) => HeaderValue::from_str(&rewrite_cookie(s, base)).unwrap_or_else(|_| v.clone()),
            Err(_) => v.clone(),
        })
        .collect();
    if !cookies.is_empty() {
        h.remove(header::SET_COOKIE);
        for c in cookies {
            h.append(header::SET_COOKIE, c);
        }
    }
    let ct = h
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let html = ct.starts_with("text/html");
    if !html && !ct.starts_with("text/css") {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(_) => return axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    let out = if html {
        rewrite_html(text, base)
    } else {
        rewrite_css(text, base)
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_paths() {
        for (url, want) in [
            ("https://example.org", ""),
            ("https://example.org/", ""),
            ("http://127.0.0.1:8087", ""),
            ("https://example.org/writing", "/writing"),
            ("https://example.org/writing/", "/writing"),
            ("https://example.org/a/b-c_d.e", "/a/b-c_d.e"),
            ("http://[::1]:9/w", "/w"),
        ] {
            assert_eq!(base_path_of(url).as_deref(), Ok(want), "{url}");
        }
        for bad in [
            "example.org/writing",
            "ftp://example.org",
            "https://",
            "https:///writing",
            "https://example.org/wri ting",
            "https://example.org/a//b",
            "https://example.org/../x",
            "https://example.org/./x",
            "https://example.org/w?x=1",
            "https://example.org/w#x",
            "https://example.org/w%20x",
            "https://example.org/w\"x",
            "https://user@example.org/w",
        ] {
            assert!(base_path_of(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn html_rewrite() {
        let b = "/writing";
        let src = "<!doctype html>\n<html lang=\"en\" data-theme=\"x\"><head>\
            <link rel=\"stylesheet\" href=\"/static/a.css?v=1\">\
            <script defer src=\"/static/js/core.js\"></script></head><body>\
            <a href=\"/\">Home</a><a href=\"//evil.example/\">x</a><a href=\"https://g.co/\">g</a>\
            <a href=\"#main\">s</a><a href=\"rel/x\">r</a>\
            <form method=\"post\" action=\"/signin\"><button formaction=\"/x\">b</button></form>\
            <button data-modal=\"/standup/stickies/1/modal\">m</button>\
            <a data-href=\"/x\">d</a><p>href=&#34;/x&#34; and xhref=\"/y\" and \\\"href=\\\"/z</p>\
            <a\thref=\"/tab\">t</a></body></html>";
        let out = rewrite_html(src, b);
        assert!(out.contains("<html data-base=\"/writing\" lang=\"en\""));
        for want in [
            "href=\"/writing/static/a.css?v=1\"",
            "src=\"/writing/static/js/core.js\"",
            "<a href=\"/writing/\">Home</a>",
            "href=\"//evil.example/\"",
            "href=\"https://g.co/\"",
            "href=\"#main\"",
            "href=\"rel/x\"",
            "action=\"/writing/signin\"",
            "formaction=\"/writing/x\"",
            // App paths for scripts stay app paths (CIA.openModal adds the base).
            "data-modal=\"/standup/stickies/1/modal\"",
            "data-href=\"/x\"",
            "href=&#34;/x&#34;",
            "xhref=\"/y\"",
            "\thref=\"/writing/tab\"",
        ] {
            assert!(out.contains(want), "{want} in {out}");
        }
        assert!(!out.contains("/writing/writing"));
        // A fragment has no <html>: no data-base.
        assert_eq!(
            rewrite_html("<p><a href=\"/x\">x</a></p>", b),
            "<p><a href=\"/writing/x\">x</a></p>"
        );
        // Text mentioning <html is escaped by askama; only a real tag near the top counts.
        assert!(!rewrite_html("<p>&lt;html lang</p>", b).contains("data-base"));
        assert_eq!(rewrite_html(src, ""), src);
    }

    #[test]
    fn css_rewrite() {
        let b = "/writing";
        let src = "a{background:url(/theme/assets/x.svg)} b{x:url( \"/y.png\" )} \
                   c{x:url('/z')} d{x:url(assets/r.svg)} e{x:url(//cdn/x)} f{x:url(data:image/png;base64,AA)}";
        let out = rewrite_css(src, b);
        assert!(out.contains("url(/writing/theme/assets/x.svg)"));
        assert!(out.contains("url( \"/writing/y.png\" )"));
        assert!(out.contains("url('/writing/z')"));
        assert!(out.contains("url(assets/r.svg)"));
        assert!(out.contains("url(//cdn/x)"));
        assert!(out.contains("url(data:image/png;base64,AA)"));
        assert_eq!(rewrite_css(src, ""), src);
    }

    #[test]
    fn cookie_rewrite() {
        let b = "/writing";
        assert_eq!(
            rewrite_cookie(
                "cia_session=abc; HttpOnly; SameSite=Lax; Secure; Path=/; Max-Age=10",
                b
            ),
            "cia_session=abc; HttpOnly; SameSite=Lax; Secure; Path=/writing/; Max-Age=10"
        );
        assert_eq!(
            rewrite_cookie("cia_mode=sketch; path=/; SameSite=Lax", b),
            "cia_mode=sketch; path=/writing/; SameSite=Lax"
        );
        assert_eq!(
            rewrite_cookie("a=/b; Path=/x", b),
            "a=/b; Path=/writing/x",
            "a value that looks like a path is left alone"
        );
    }

    #[test]
    fn prefixes() {
        assert_eq!(prefix("/w", "/"), "/w/");
        assert_eq!(prefix("/w", "/signin"), "/w/signin");
        assert_eq!(prefix("/w", "//evil"), "//evil");
        assert_eq!(prefix("/w", "/\\evil"), "/\\evil");
        assert_eq!(prefix("/w", "https://x/"), "https://x/");
    }
}
