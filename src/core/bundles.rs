//! Bundles: a way of grouping a board column by date so old cards take little room.
//!
//! With the grouping set to **Bundles** (the default; `?group=all` turns it off for a view,
//! remembered on this device in the `cia_flat` cookie like the Starred filter, and
//! `?group=bundles` turns it back on), a column holding more than
//! [`THRESHOLD`] cards shows today's cards in full, one pile per earlier day of this
//! month and one pile per earlier month. A pile is a button carrying only a label and a
//! count; its cards are fetched when it is opened (a month opens into day piles, a day
//! into cards), so the page never loads what nobody asked to see. A column at or under
//! the threshold, and every column under **Show all**, is the plain paged list.
//!
//! Both board tables (`stickies`, `scripts`) have `col`, `position`, `starred` and
//! `archived_at`; the date a card is filed under is given by the caller as a SQL
//! expression (`day_expr`), a `YYYY-MM-DD` local date.

use askama::Template;
use axum::http::{header, HeaderValue};
use axum::response::Response;
use axum_extra::extract::cookie::CookieJar;
use chrono::{Datelike, NaiveDate};
use serde::Deserialize;

use crate::core::paging::{self, Cursor};

/// Lists the views set to Show all. Bundles is the default, so no cookie means every
/// board is bundled. (The older `cia_group` cookie listed the bundled views; it is ignored.)
pub const COOKIE: &str = "cia_flat";

/// The views that have the grouping choice.
pub const VIEWS: [&str; 2] = ["standup", "sketch"];

/// A column is bundled only when it holds more cards than this.
pub const THRESHOLD: i64 = 10;

/// Cards of one day per page, and the most a client may ask for.
pub const DAY_PAGE: i64 = 100;
pub const DAY_MAX: i64 = 100;

/// The most month piles one column lists (twenty years).
const MONTHS_MAX: i64 = 240;

/// `?group=bundles` or `?group=all` on a board page.
#[derive(Deserialize, Default)]
pub struct GroupQuery {
    pub group: Option<String>,
}

/// Whether one board groups by date, and the cookie to send if that changed.
pub struct Grouping {
    pub on: bool,
    set: Option<String>,
}

impl Grouping {
    pub fn read(jar: &CookieJar, view: &'static str, q: &GroupQuery) -> Grouping {
        let stored = jar.get(COOKIE).map(|c| c.value()).unwrap_or("");
        // The cookie names the views set to Show all.
        let mut flat: Vec<&str> = VIEWS
            .into_iter()
            .filter(|v| stored.split('.').any(|s| s == *v))
            .collect();
        let was = !flat.contains(&view);
        let on = match q.group.as_deref() {
            Some("bundles") => true,
            Some("all") => false,
            _ => was,
        };
        if on == was {
            return Grouping { on, set: None };
        }
        if on {
            flat.retain(|v| *v != view);
        } else {
            flat.push(view);
        }
        Grouping {
            on,
            set: Some(format!(
                "{COOKIE}={}; Path=/; Max-Age=157680000; SameSite=Lax",
                flat.join(".")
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

/// Which cards of a column a request is for.
#[derive(Clone, Debug, PartialEq)]
pub enum Span {
    /// Today's cards (and any dated later): `from=YYYY-MM-DD`.
    From(NaiveDate),
    /// One earlier day: `day=YYYY-MM-DD`.
    Day(NaiveDate),
    /// One earlier month, as its first day: `month=YYYY-MM`.
    Month(NaiveDate),
}

/// `?day=…`, `?month=…` or `?from=…` on a bundle URL.
#[derive(Deserialize, Default)]
pub struct SpanQuery {
    day: Option<String>,
    month: Option<String>,
    from: Option<String>,
}

impl SpanQuery {
    pub fn span(&self) -> Option<Span> {
        let date = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
        if let Some(d) = self.day.as_deref() {
            return date(d).map(Span::Day);
        }
        if let Some(m) = self.month.as_deref() {
            return date(&format!("{m}-01")).map(Span::Month);
        }
        self.from.as_deref().and_then(date).map(Span::From)
    }
}

/// A closed pile: what the button shows and where its contents come from.
pub struct Pile {
    /// `2026-12-02` for a day, `2026-11` for a month.
    pub key: String,
    /// "Wed 2 Dec", "November", or "November 2025" for another year.
    pub label: String,
    pub count: i64,
    /// The number of days with cards, for a month pile.
    pub days: Option<i64>,
    pub url: String,
    /// What colour the pile is, as a `data-variant` word: the kind of card it holds
    /// (`observation`, `joke`, `pitch`, `script`), or `mixed` (see [`tone`]).
    pub tone: &'static str,
}

/// The colour word for a pile whose cards' kinds run from `min` to `max`. All one kind:
/// that kind. Two kinds of the same colour (observation and joke are yellow, pitch and
/// script are blue): the colour's plain kind. Yellow and blue together: `mixed`.
pub fn tone(min: &str, max: &str) -> &'static str {
    fn known(kind: &str) -> Option<&'static str> {
        ["observation", "joke", "pitch", "script"]
            .into_iter()
            .find(|k| *k == kind)
    }
    fn blue(kind: &str) -> bool {
        matches!(kind, "pitch" | "script")
    }
    match (known(min), known(max)) {
        (Some(a), Some(b)) if a == b => a,
        (Some(a), Some(b)) if blue(a) != blue(b) => "mixed",
        (Some(a), Some(_)) if blue(a) => "pitch",
        _ => "observation",
    }
}

/// The piles a fetched month opens into (HTML fragment).
#[derive(Template)]
#[template(path = "_bundles.html")]
pub struct PilesTpl {
    pub piles: Vec<Pile>,
}

impl Pile {
    pub fn is_month(&self) -> bool {
        self.days.is_some()
    }

    /// "1 note" / "3 notes", for the button's accessible name.
    pub fn count_label(&self) -> String {
        plural(self.count, "note")
    }

    /// "1 day" / "5 days".
    pub fn days_label(&self) -> String {
        plural(self.days.unwrap_or(0), "day")
    }
}

fn plural(n: i64, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn ymd(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

fn month_start(d: NaiveDate) -> NaiveDate {
    d.with_day(1).unwrap_or(d)
}

fn next_month(first: NaiveDate) -> NaiveDate {
    let (y, m) = if first.month() == 12 {
        (first.year() + 1, 1)
    } else {
        (first.year(), first.month() + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1).unwrap_or(first)
}

/// "Wed 2 Dec".
pub fn day_label(d: NaiveDate) -> String {
    d.format("%a %-d %b").to_string()
}

fn month_label(first: NaiveDate, today: NaiveDate) -> String {
    if first.year() == today.year() {
        first.format("%B").to_string()
    } else {
        first.format("%B %Y").to_string()
    }
}

/// The board a set of piles belongs to: its table, the date its cards are filed under,
/// and the URL that serves a pile's contents.
pub struct Source<'a> {
    pub table: &'static str,
    pub day_expr: &'static str,
    /// SQL for a card's kind, which gives its colour: `observation`, `joke`, `pitch` or
    /// `script` (see [`tone`]).
    pub kind_expr: &'static str,
    /// `/standup/board/bundle`.
    pub path: &'a str,
    pub col: &'a str,
    pub starred: bool,
    pub today: NaiveDate,
}

impl Source<'_> {
    fn only(&self) -> &'static str {
        if self.starred {
            " AND starred = 1"
        } else {
            ""
        }
    }

    fn url(&self, param: &str, value: &str) -> String {
        let mut url = format!(
            "{}?col={}&{param}={value}",
            self.path,
            paging::encode(self.col)
        );
        if self.starred {
            url.push_str("&starred=1");
        }
        url
    }

    /// The cards of this column the current filter lets through.
    pub fn total(&self, conn: &rusqlite::Connection) -> rusqlite::Result<i64> {
        conn.query_row(
            &format!(
                "SELECT count(*) FROM {} WHERE col = ?1 AND archived_at IS NULL{}",
                self.table,
                self.only()
            ),
            [self.col],
            |r| r.get(0),
        )
    }

    /// One pile per day with cards in `[from, before)`, newest first.
    fn day_piles(
        &self,
        conn: &rusqlite::Connection,
        from: NaiveDate,
        before: NaiveDate,
    ) -> rusqlite::Result<Vec<Pile>> {
        let day = self.day_expr;
        let kind = self.kind_expr;
        let mut st = conn.prepare_cached(&format!(
            "SELECT {day} AS d, count(*), min({kind}), max({kind}) FROM {} WHERE col = ?1 AND archived_at IS NULL{}
               AND {day} >= ?2 AND {day} < ?3
             GROUP BY d ORDER BY d DESC",
            self.table,
            self.only()
        ))?;
        let rows = st
            .query_map(rusqlite::params![self.col, ymd(from), ymd(before)], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    tone(&r.get::<_, String>(2)?, &r.get::<_, String>(3)?),
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(key, count, tone)| {
                let date = NaiveDate::parse_from_str(&key, "%Y-%m-%d").ok()?;
                Some(Pile {
                    label: day_label(date),
                    url: self.url("day", &key),
                    key,
                    count,
                    days: None,
                    tone,
                })
            })
            .collect())
    }

    /// The piles under today's cards: the earlier days of this month, then the earlier
    /// months, newest first.
    pub fn piles(&self, conn: &rusqlite::Connection) -> rusqlite::Result<Vec<Pile>> {
        let first = month_start(self.today);
        let mut piles = self.day_piles(conn, first, self.today)?;
        let day = self.day_expr;
        let kind = self.kind_expr;
        let mut st = conn.prepare_cached(&format!(
            "SELECT substr({day}, 1, 7) AS m, count(*), count(DISTINCT {day}),
                    min({kind}), max({kind})
               FROM {} WHERE col = ?1 AND archived_at IS NULL{} AND {day} < ?2
             GROUP BY m ORDER BY m DESC LIMIT {MONTHS_MAX}",
            self.table,
            self.only()
        ))?;
        let months = st
            .query_map(rusqlite::params![self.col, ymd(first)], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    tone(&r.get::<_, String>(3)?, &r.get::<_, String>(4)?),
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (key, count, days, tone) in months {
            let Ok(date) = NaiveDate::parse_from_str(&format!("{key}-01"), "%Y-%m-%d") else {
                continue;
            };
            piles.push(Pile {
                label: month_label(date, self.today),
                url: self.url("month", &key),
                key,
                count,
                days: Some(days),
                tone,
            });
        }
        Ok(piles)
    }

    /// The day piles an opened month shows (never today or later).
    pub fn month(
        &self,
        conn: &rusqlite::Connection,
        first: NaiveDate,
    ) -> rusqlite::Result<Vec<Pile>> {
        let first = month_start(first);
        self.day_piles(conn, first, next_month(first).min(self.today))
    }

    /// One page of the cards of `span` (a day, or today onwards), ordered by
    /// `(position, id)` like the column itself, plus the next page's URL.
    pub fn cards<T>(
        &self,
        conn: &rusqlite::Connection,
        select: &str,
        span: &Span,
        after: Option<&Cursor>,
        limit: i64,
        map: impl FnMut(&rusqlite::Row) -> rusqlite::Result<(f64, i64, T)>,
    ) -> rusqlite::Result<(Vec<T>, Option<String>)> {
        let day = self.day_expr;
        let (clause, value, param) = match span {
            Span::From(d) => (format!("{day} >= ?5"), ymd(*d), "from"),
            Span::Day(d) | Span::Month(d) => (format!("{day} = ?5"), ymd(*d), "day"),
        };
        let (pos, id) = after
            .and_then(|c| c.key_f64(0).map(|p| (p, c.id)))
            .unwrap_or((f64::NEG_INFINITY, i64::MIN));
        let mut st = conn.prepare_cached(&format!(
            "{select} WHERE col = ?1 AND archived_at IS NULL{} AND {clause}
               AND (position > ?2 OR (position = ?2 AND id > ?3))
             ORDER BY position, id LIMIT ?4",
            self.only()
        ))?;
        let mut rows = st
            .query_map(rusqlite::params![self.col, pos, id, limit + 1, value], map)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = paging::trim(&mut rows, limit);
        let next = if more {
            rows.last().map(|(p, i, _)| {
                let c = Cursor::of(&[&paging::real(*p)], *i);
                format!("{}&after={}", self.url(param, &value), c.encode())
            })
        } else {
            None
        };
        Ok((rows.into_iter().map(|(_, _, t)| t).collect(), next))
    }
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

    fn group(s: &str) -> GroupQuery {
        GroupQuery {
            group: Some(s.to_string()),
        }
    }

    #[test]
    fn a_pile_takes_the_colour_of_its_cards() {
        assert_eq!(tone("joke", "joke"), "joke");
        assert_eq!(tone("script", "script"), "script");
        // two yellows, or two blues, stay that colour
        assert_eq!(tone("joke", "observation"), "observation");
        assert_eq!(tone("pitch", "script"), "pitch");
        // yellow and blue together
        assert_eq!(tone("joke", "pitch"), "mixed");
        assert_eq!(tone("observation", "script"), "mixed");
        assert_eq!(tone("?", "?"), "observation");
    }

    #[test]
    fn the_choice_is_kept_per_view() {
        // no cookie: every board is bundled
        let g = Grouping::read(&CookieJar::new(), "standup", &GroupQuery::default());
        assert!(g.on && g.set.is_none());
        let g = Grouping::read(&jar(""), "standup", &group("all"));
        assert!(!g.on);
        assert!(g.set.as_deref().unwrap().starts_with("cia_flat=standup;"));
        let g = Grouping::read(&jar("standup"), "sketch", &GroupQuery::default());
        assert!(g.on && g.set.is_none());
        let g = Grouping::read(&jar("standup"), "standup", &GroupQuery::default());
        assert!(!g.on && g.set.is_none());
        let g = Grouping::read(&jar("standup.sketch"), "standup", &group("bundles"));
        assert!(g.on);
        assert!(g.set.as_deref().unwrap().starts_with("cia_flat=sketch;"));
        let g = Grouping::read(&jar("standup"), "standup", &group("nonsense"));
        assert!(!g.on && g.set.is_none());
    }

    #[test]
    fn spans_parse_strictly() {
        let q = |day: Option<&str>, month: Option<&str>, from: Option<&str>| SpanQuery {
            day: day.map(String::from),
            month: month.map(String::from),
            from: from.map(String::from),
        };
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(
            q(Some("2026-12-02"), None, None).span(),
            Some(Span::Day(d(2026, 12, 2)))
        );
        assert_eq!(
            q(None, Some("2026-11"), None).span(),
            Some(Span::Month(d(2026, 11, 1)))
        );
        assert_eq!(
            q(None, None, Some("2026-12-17")).span(),
            Some(Span::From(d(2026, 12, 17)))
        );
        assert_eq!(q(Some("2026-13-02"), None, None).span(), None);
        assert_eq!(q(None, Some("x' OR 1=1"), None).span(), None);
        assert_eq!(q(None, None, None).span(), None);
    }

    #[test]
    fn labels() {
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(day_label(d(2026, 12, 2)), "Wed 2 Dec");
        assert_eq!(month_label(d(2026, 11, 1), d(2026, 12, 17)), "November");
        assert_eq!(
            month_label(d(2025, 11, 1), d(2026, 12, 17)),
            "November 2025"
        );
        assert_eq!(next_month(d(2026, 12, 1)), d(2027, 1, 1));
        assert_eq!(plural(1, "note"), "1 note");
        assert_eq!(plural(3, "note"), "3 notes");
    }
}
