//! What every page template gets: `page: Page`, the mode, the active nav item, the
//! title and the daily goal, plus static asset URLs and rendering helpers.
//!
//! The owner nav is one list: Home and the shared pages, then a folder per mode. The
//! "current mode" (timer focus, the mode doodle) is the mode of the last mode page
//! visited: [`remember_mode`] stores it in `cia_mode`. Which folders are open is kept by
//! `static/js/nav.js` in `cia_nav`, so the server renders them open.
//!
//! Handler pattern:
//!
//! ```ignore
//! async fn index(_: Owner, page: Page) -> PageResult {
//!     render(&IndexTpl { page: page.at("/tape", "Tape") })
//! }
//! ```

use askama::Template;
use axum::extract::{FromRequestParts, Path, Request};
use axum::http::request::Parts;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum_extra::extract::cookie::CookieJar;
use rust_embed::Embed;

use crate::app::AppState;
use crate::core::auth::{Owner, Viewer};
use crate::core::db;
use crate::core::error::{PageError, PageResult};
use crate::core::theme::ActiveTheme;
use crate::features::timer;

pub const MODE_COOKIE: &str = "cia_mode";
/// Open nav folders, e.g. `standup.improv` (written by `static/js/nav.js`).
pub const NAV_COOKIE: &str = "cia_nav";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Standup,
    Sketch,
    Improv,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Standup, Mode::Sketch, Mode::Improv];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Standup => "standup",
            Mode::Sketch => "sketch",
            Mode::Improv => "improv",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Standup => "Stand-up",
            Mode::Sketch => "Sketch",
            Mode::Improv => "Improv",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.as_str() == s)
    }

    /// The mode a path belongs to (`/sketch/...` → Sketch), if any.
    pub fn for_path(path: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| {
            path.strip_prefix('/')
                .and_then(|p| p.strip_prefix(m.as_str()))
                .is_some_and(|r| r.is_empty() || r.starts_with('/'))
        })
    }

    /// The mode's own nav items, in order. The first one is where `/mode/{m}` goes.
    pub fn nav(self) -> &'static [NavItem] {
        match self {
            Mode::Standup => STANDUP_NAV,
            Mode::Sketch => SKETCH_NAV,
            Mode::Improv => IMPROV_NAV,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavItem {
    pub href: &'static str,
    pub label: &'static str,
}

const fn item(href: &'static str, label: &'static str) -> NavItem {
    NavItem { href, label }
}

pub const STANDUP_NAV: &[NavItem] = &[
    item("/standup/board", "Board"),
    item("/standup/sets", "Sets"),
    item("/standup/archive", "Archive"),
];
pub const SKETCH_NAV: &[NavItem] = &[
    item("/sketch/board", "Board"),
    item("/sketch/shows", "Shows"),
    item("/sketch/portfolio", "Portfolio"),
    item("/sketch/guests", "Guest codes"),
    item("/sketch/archive", "Archive"),
];
pub const IMPROV_NAV: &[NavItem] = &[
    item("/improv/games", "Games"),
    item("/improv/warmups", "Warm-ups"),
    item("/improv/suggestions", "Suggestions"),
];
/// Above the folders, Home first.
pub const SHARED_NAV: &[NavItem] = &[
    item("/", "Home"),
    item("/ideas", "Ideas"),
    item("/inspiration", "Inspiration"),
    item("/calendar", "Calendar"),
    item("/tape", "Tape"),
];
pub const SETTINGS_HREF: &str = "/settings";

/// Every owner nav route (mode items, shared items, settings).
pub fn all_nav_routes() -> Vec<&'static str> {
    let mut v: Vec<&str> = Mode::ALL
        .into_iter()
        .flat_map(|m| m.nav().iter().map(|i| i.href))
        .collect();
    v.extend(SHARED_NAV.iter().map(|i| i.href));
    v.push(SETTINGS_HREF);
    v
}

/// Page context for templates. Extract it in a handler, then call [`Page::at`].
#[derive(Clone, Debug)]
pub struct Page {
    pub mode: Mode,
    /// The `href` of the active nav item ("" for none).
    pub active: &'static str,
    pub title: String,
    /// `settings.daily_goal_minutes` (30 or 60).
    pub goal_minutes: u32,
    /// The timer's first state for `#timer-slot` (`data-timer`): the JSON `GET /api/timer`
    /// returns. Only owner pages have it; guest pages and `Page::new` have `None`, and the
    /// timer script then asks the server itself.
    pub timer_json: Option<String>,
    /// The install's active theme (`data-theme` and `/theme/theme.css`).
    pub theme: ActiveTheme,
    /// Folders this browser left open (`cia_nav`); `None` if it never chose.
    pub open_folders: Option<Vec<Mode>>,
}

/// A mode's folder in the nav.
#[derive(Clone, Debug)]
pub struct Folder {
    pub mode: Mode,
    pub items: &'static [NavItem],
    /// Rendered `<details open>`.
    pub open: bool,
    /// Holds the current page.
    pub current: bool,
}

impl Page {
    /// A page context with the given mode and no active item (mostly for tests).
    pub fn new(mode: Mode) -> Page {
        Page {
            mode,
            active: "",
            title: String::new(),
            goal_minutes: 30,
            timer_json: None,
            theme: ActiveTheme::default(),
            open_folders: None,
        }
    }

    /// A page for the guest layout (no nav, default mode) with the active theme.
    pub fn guest(state: &AppState, title: impl Into<String>) -> Page {
        let mut p = Page::new(Mode::default()).at("", title);
        p.theme = state.theme.get();
        p
    }

    /// `/theme/theme.css?v=<version>` for the active theme.
    pub fn theme_css(&self) -> String {
        self.theme.css_url()
    }

    /// Sets the active nav item (its href) and the page title. A path under
    /// `/standup`, `/sketch` or `/improv` also switches the mode to match (and
    /// [`remember_mode`] keeps it for the next page).
    pub fn at(mut self, active: &'static str, title: impl Into<String>) -> Page {
        self.active = active;
        self.title = title.into();
        if let Some(m) = Mode::for_path(active) {
            self.mode = m;
        }
        self
    }

    /// The three mode folders. The one holding the current page is always open; the
    /// others as this browser left them, or only the current mode's if it never chose.
    pub fn folders(&self) -> Vec<Folder> {
        let here = Mode::for_path(self.active);
        Mode::ALL
            .into_iter()
            .map(|m| {
                let current = here == Some(m);
                let open = current
                    || match &self.open_folders {
                        Some(list) => list.contains(&m),
                        None => m == self.mode,
                    };
                Folder {
                    mode: m,
                    items: m.nav(),
                    open,
                    current,
                }
            })
            .collect()
    }

    pub fn shared_nav(&self) -> &'static [NavItem] {
        SHARED_NAV
    }

    pub fn is_active(&self, href: &str) -> bool {
        self.active == href
    }

    /// `/static/<path>?v=<hash>` for an embedded file.
    pub fn asset(&self, path: &str) -> String {
        asset(path)
    }
}

impl FromRequestParts<AppState> for Page {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let jar = CookieJar::from_headers(&parts.headers);
        let mode = jar
            .get(MODE_COOKIE)
            .and_then(|c| Mode::parse(c.value()))
            .unwrap_or_default();
        // Owner pages carry the timer snapshot, which holds the goal, so the goal is read
        // once. The viewer is already resolved when a handler lists `Owner` or `Viewer`
        // before `Page`; anyone else (a guest, a public page) pays for no snapshot.
        let owner = parts.extensions.get::<Viewer>() == Some(&Viewer::Owner);
        let snap = owner.then(|| state.db.with(timer::snapshot_now)).flatten();
        let (goal_minutes, timer_json) = match snap {
            Some(v) => (
                v["goal_minutes"].as_u64().unwrap_or(30) as u32,
                Some(v.to_string()),
            ),
            None => {
                let goal: Option<String> = state.db.with(|conn| {
                    db::one(
                        conn,
                        "SELECT value FROM settings WHERE key = 'daily_goal_minutes'",
                        [],
                        |r| r.get(0),
                    )
                    .ok()
                });
                (goal.and_then(|g| g.parse().ok()).unwrap_or(30), None)
            }
        };
        let open_folders = jar
            .get(NAV_COOKIE)
            .map(|c| c.value().split('.').filter_map(Mode::parse).collect());
        Ok(Page {
            mode,
            active: "",
            title: String::new(),
            goal_minutes,
            timer_json,
            theme: state.theme.get(),
            open_folders,
        })
    }
}

/// Renders a template into an HTML response (500 on template errors).
pub fn render<T: Template>(t: &T) -> PageResult {
    Ok(Html(t.render()?).into_response())
}

// ------------------------------------------------------------------ static files

#[derive(Embed)]
#[folder = "static/"]
pub struct Static;

/// `/static/<path>?v=<first 8 hex of its SHA-256>`. Panics in debug builds if the file
/// is not embedded, so typos show up in tests.
pub fn asset(path: &str) -> String {
    match Static::get(path) {
        Some(f) => {
            let h = f.metadata.sha256_hash();
            format!(
                "/static/{path}?v={:02x}{:02x}{:02x}{:02x}",
                h[0], h[1], h[2], h[3]
            )
        }
        None => {
            debug_assert!(false, "missing static file {path}");
            format!("/static/{path}")
        }
    }
}

pub(crate) async fn serve_static(Path(path): Path<String>) -> Response {
    let Some(file) = Static::get(&path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let ext = path.rsplit('.').next().unwrap_or("");
    let ct = match ext {
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    (
        [
            (header::CONTENT_TYPE, ct),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        file.data,
    )
        .into_response()
}

// ------------------------------------------------------------------ current mode

fn mode_cookie(mode: Mode) -> String {
    format!(
        "{MODE_COOKIE}={}; Path=/; Max-Age=157680000; SameSite=Lax",
        mode.as_str()
    )
}

/// `GET /mode/{mode}` (old bookmarks of the removed mode picker): makes it the current
/// mode and opens its first page.
pub(crate) async fn switch_mode(_: Owner, Path(mode): Path<String>) -> Response {
    let Some(mode) = Mode::parse(&mode) else {
        return PageError::not_found().into_response();
    };
    (
        [(header::SET_COOKIE, mode_cookie(mode))],
        Redirect::to(mode.nav()[0].href),
    )
        .into_response()
}

/// Middleware: a successful HTML `GET` under `/standup`, `/sketch` or `/improv` makes
/// that mode the current one (`cia_mode`). Shared pages leave it alone.
pub(crate) async fn remember_mode(req: Request, next: Next) -> Response {
    let mode = Mode::for_path(req.uri().path())
        .filter(|_| req.method() == Method::GET)
        .filter(|m| {
            let jar = CookieJar::from_headers(req.headers());
            jar.get(MODE_COOKIE).and_then(|c| Mode::parse(c.value())) != Some(*m)
        });
    let mut res = next.run(req).await;
    if let Some(m) = mode {
        let html = res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/html"));
        if res.status().is_success() && html {
            if let Ok(v) = HeaderValue::from_str(&mode_cookie(m)) {
                res.headers_mut().append(header::SET_COOKIE, v);
            }
        }
    }
    res
}

// ------------------------------------------------------------------ stubs

#[derive(Template)]
#[template(path = "stub.html")]
struct StubTpl {
    page: Page,
}

#[derive(Template)]
#[template(path = "guest_stub.html")]
struct GuestStubTpl {
    page: Page,
}

/// The "Not built yet" owner page. Feature issues replace calls to this.
pub fn not_built(page: Page) -> PageResult {
    render(&StubTpl { page })
}

/// The "Not built yet" guest page (guest layout).
pub fn not_built_guest(title: &str) -> PageResult {
    render(&GuestStubTpl {
        page: Page::new(Mode::default()).at("", title),
    })
}

/// The "Not built yet" modal fragment.
pub fn not_built_fragment(title: &str) -> Response {
    Html(format!(
        "<div class=\"mhead\" data-ui=\"modal-head\" data-ui-kind=\"shared\"><h4 data-ui=\"modal-title\" data-ui-kind=\"shared\">{}</h4><button type=\"button\" class=\"btn\" data-close data-ui=\"button\" data-ui-kind=\"shared\">Close</button></div><p class=\"meta\" data-ui=\"meta\" data-ui-kind=\"shared\">Not built yet.</p>",
        crate::core::error::escape(title)
    ))
    .into_response()
}
