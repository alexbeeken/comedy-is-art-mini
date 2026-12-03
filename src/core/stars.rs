//! Starred stickies: the favourite mark and the per-view "Starred" filter.
//!
//! A star is the `starred` column of a `stickies` or `scripts` row. The filter is kept
//! per view on this device in the `cia_starred` cookie (the views it is on for, joined
//! with dots, like `cia_nav`), so the server renders the filtered page with no flash.
//! `?show=starred` and `?show=all` switch it; paged "Show more" URLs carry `starred=1`.

use axum::http::{header, HeaderValue};
use axum::response::Response;
use axum_extra::extract::cookie::CookieJar;
use serde::Deserialize;

use crate::core::error::{ApiError, ApiResult};

pub const COOKIE: &str = "cia_starred";

/// The views that have the filter.
pub const VIEWS: [&str; 3] = ["ideas", "standup", "sketch"];

/// `?show=starred` or `?show=all` on a page with the filter.
#[derive(Deserialize, Default)]
pub struct ShowQuery {
    pub show: Option<String>,
}

/// `?starred=1` on a "Show more" URL of a filtered list.
#[derive(Deserialize, Default)]
pub struct StarredQuery {
    #[serde(default)]
    starred: Option<String>,
}

impl StarredQuery {
    pub fn only(&self) -> bool {
        self.starred.as_deref() == Some("1")
    }
}

/// Whether one view shows only starred notes, and the cookie to send if that changed.
pub struct Filter {
    pub on: bool,
    set: Option<String>,
}

impl Filter {
    pub fn read(jar: &CookieJar, view: &'static str, q: &ShowQuery) -> Filter {
        let stored = jar.get(COOKIE).map(|c| c.value()).unwrap_or("");
        let mut views: Vec<&str> = VIEWS
            .into_iter()
            .filter(|v| stored.split('.').any(|s| s == *v))
            .collect();
        let was = views.contains(&view);
        let on = match q.show.as_deref() {
            Some("starred") => true,
            Some("all") => false,
            _ => was,
        };
        if on == was {
            return Filter { on, set: None };
        }
        if on {
            views.push(view);
        } else {
            views.retain(|v| *v != view);
        }
        Filter {
            on,
            set: Some(format!(
                "{COOKIE}={}; Path=/; Max-Age=157680000; SameSite=Lax",
                views.join(".")
            )),
        }
    }

    /// Adds the cookie to the page response when the choice changed.
    pub fn remember(&self, mut res: Response) -> Response {
        if let Some(v) = self
            .set
            .as_deref()
            .and_then(|c| HeaderValue::from_str(c).ok())
        {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
        res
    }
}

/// What a board column heading shows and what `CIA.board` needs to keep it true.
pub struct Counts {
    /// "12", or "3 of 12" when only starred cards are shown.
    pub label: String,
    /// Cards that match but are not on this page (`data-unloaded`).
    pub unloaded: i64,
    /// Cards the filter holds back (`data-hidden`); `None` when the filter is off.
    pub hidden: Option<i64>,
}

pub fn counts(total: i64, starred: i64, loaded: i64, only: bool) -> Counts {
    if only {
        Counts {
            label: format!("{starred} of {total}"),
            unloaded: (starred - loaded).max(0),
            hidden: Some((total - starred).max(0)),
        }
    } else {
        Counts {
            label: total.to_string(),
            unloaded: (total - loaded).max(0),
            hidden: None,
        }
    }
}

/// Sets or clears the star of a live row of `stickies` or `scripts`.
pub fn set(conn: &rusqlite::Connection, table: &'static str, id: i64, on: bool) -> ApiResult<()> {
    let n = conn.execute(
        &format!("UPDATE {table} SET starred = ?1 WHERE id = ?2 AND archived_at IS NULL"),
        (on, id),
    )?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;

    fn jar(value: &str) -> CookieJar {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("{COOKIE}={value}")).unwrap(),
        );
        CookieJar::from_headers(&h)
    }

    fn show(s: &str) -> ShowQuery {
        ShowQuery {
            show: Some(s.to_string()),
        }
    }

    #[test]
    fn the_filter_is_kept_per_view() {
        let f = Filter::read(&jar("ideas"), "standup", &ShowQuery::default());
        assert!(!f.on && f.set.is_none());
        let f = Filter::read(&jar("ideas"), "ideas", &ShowQuery::default());
        assert!(f.on && f.set.is_none());

        let f = Filter::read(&jar("ideas"), "standup", &show("starred"));
        assert!(f.on);
        assert!(f.set.unwrap().starts_with("cia_starred=ideas.standup;"));

        let f = Filter::read(&jar("ideas.standup"), "ideas", &show("all"));
        assert!(!f.on);
        assert!(f.set.unwrap().starts_with("cia_starred=standup;"));

        // Unknown names in the cookie are dropped; an unknown ?show changes nothing.
        let f = Filter::read(&jar("x.sketch"), "sketch", &show("maybe"));
        assert!(f.on && f.set.is_none());
    }

    #[test]
    fn column_counts() {
        let c = counts(12, 3, 3, false);
        assert_eq!((c.label.as_str(), c.unloaded, c.hidden), ("12", 9, None));
        let c = counts(12, 3, 2, true);
        assert_eq!(
            (c.label.as_str(), c.unloaded, c.hidden),
            ("3 of 12", 1, Some(9))
        );
    }
}
