//! Bounded lists (issue #85): limit parsing and clamping, keyset cursors and "Show more"
//! links. Every list a page or API returns goes through here, so no response carries an
//! unbounded number of rows.
//!
//! The pattern: the first page is server-rendered; a **Show more** button
//! (`templates/_more.html`, wired by `CIA.more` in `core.js`) fetches the next page from
//! `next` and appends it. Paging is keyset, never `OFFSET`: a list is ordered by a sort
//! key plus `id`, and the cursor holds the last row's values, so rows added or moved
//! while someone is paging cause no gaps and repeats are dropped by the client.
//!
//! ```ignore
//! let lim = paging::limit(q.limit, 30, 100);
//! let after = q.cursor();                               // Option<Cursor>
//! let mut rows = select(... WHERE (pos, id) > (?, ?) ORDER BY pos, id LIMIT lim + 1);
//! let more = paging::trim(&mut rows, lim);              // true when a next page exists
//! let next = more.then(|| paging::more_url("/x/more", &[("col", col)], &Cursor::of(&[..], id)));
//! ```

use serde::Deserialize;

use base64::Engine;

/// The query every paged endpoint takes: `?after=<cursor>&limit=<n>`.
#[derive(Deserialize, Default, Debug)]
pub struct PageQuery {
    pub after: Option<String>,
    pub limit: Option<i64>,
}

impl PageQuery {
    /// The decoded cursor (an unreadable one counts as none: the first page).
    pub fn cursor(&self) -> Option<Cursor> {
        self.after.as_deref().and_then(Cursor::decode)
    }

    /// The page size: `default` when absent, clamped to `1..=max`.
    pub fn limit(&self, default: i64, max: i64) -> i64 {
        limit(self.limit, default, max)
    }
}

/// A page size: `default` when the client sent none, never below 1 or above `max`.
pub fn limit(asked: Option<i64>, default: i64, max: i64) -> i64 {
    asked.unwrap_or(default).clamp(1, max.max(1))
}

/// Drops the extra row a query fetched with `LIMIT n + 1`; true when there was one
/// (so a next page exists).
pub fn trim<T>(rows: &mut Vec<T>, limit: i64) -> bool {
    let n = usize::try_from(limit).unwrap_or(0);
    if rows.len() > n {
        rows.truncate(n);
        true
    } else {
        false
    }
}

/// A keyset position: the sort key values of the last row shown, then its id.
#[derive(Clone, Debug, PartialEq)]
pub struct Cursor {
    pub keys: Vec<String>,
    pub id: i64,
}

impl Cursor {
    pub fn of(keys: &[&str], id: i64) -> Cursor {
        Cursor {
            keys: keys.iter().map(|k| k.to_string()).collect(),
            id,
        }
    }

    /// An opaque, URL-safe token.
    pub fn encode(&self) -> String {
        let mut raw = self.id.to_string();
        for k in &self.keys {
            raw.push('\u{1f}');
            raw.push_str(k);
        }
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
    }

    pub fn decode(token: &str) -> Option<Cursor> {
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(token)
            .ok()?;
        let raw = String::from_utf8(raw).ok()?;
        let mut parts = raw.split('\u{1f}');
        let id = parts.next()?.parse().ok()?;
        Some(Cursor {
            keys: parts.map(str::to_string).collect(),
            id,
        })
    }

    /// The `i`th sort key as text ("" when missing).
    pub fn key(&self, i: usize) -> &str {
        self.keys.get(i).map_or("", String::as_str)
    }

    /// The `i`th sort key as a number (for `position REAL` columns).
    pub fn key_f64(&self, i: usize) -> Option<f64> {
        self.key(i).parse().ok()
    }
}

/// Formats a REAL sort key so it parses back to the same value.
pub fn real(v: f64) -> String {
    format!("{v:?}")
}

/// Percent-encodes a query value.
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The app path of the next page: `path?k=v&…&after=<cursor>`. Templates put it in
/// `data-more` (app paths in `data-*`; `CIA.url` adds the base path).
pub fn more_url(path: &str, params: &[(&str, &str)], after: &Cursor) -> String {
    let mut url = String::from(path);
    let mut sep = if path.contains('?') { '&' } else { '?' };
    for (k, v) in params {
        url.push(sep);
        url.push_str(k);
        url.push('=');
        url.push_str(&encode(v));
        sep = '&';
    }
    url.push(sep);
    url.push_str("after=");
    url.push_str(&after.encode());
    url
}

/// Where a moved card lands in its target column, relative to cards the client has
/// loaded (a column may be only partly loaded, so "the end of what I see" is not the end
/// of the column; `CIA.board` sends the neighbour it can see).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// Just before this card.
    Before(i64),
    /// Just after this card, before whatever follows it (loaded or not).
    After(i64),
    /// Above every card in the column.
    Top,
    /// Below every card in the column.
    End,
}

impl Place {
    /// From a move request's `before_id`, `after_id` and `top` (in that order of
    /// precedence; none of them means the end, as before paging).
    pub fn from_request(before: Option<i64>, after: Option<i64>, top: bool) -> Place {
        match (before, after, top) {
            (Some(b), _, _) => Place::Before(b),
            (None, Some(a), _) => Place::After(a),
            (None, None, true) => Place::Top,
            _ => Place::End,
        }
    }
}

/// The `position` for card `moved` landing at `place` in column `col` of a board table
/// (`stickies` or `scripts`: both have `col`, `position`, `archived_at`). Board columns
/// are ordered by `(position, id)`; the result sits strictly between the neighbours in
/// that order, found with indexed single-row lookups, so it is right whether or not the
/// client has loaded them. `None` when the `Before`/`After` card is not in the column.
pub fn board_position(
    conn: &rusqlite::Connection,
    table: &'static str,
    col: &str,
    moved: i64,
    place: Place,
) -> rusqlite::Result<Option<f64>> {
    use rusqlite::OptionalExtension;
    let live = format!("FROM {table} WHERE col = ?1 AND archived_at IS NULL AND id <> ?2");
    let at = |id: i64| -> rusqlite::Result<Option<f64>> {
        conn.query_row(
            &format!("SELECT position {live} AND id = ?3"),
            rusqlite::params![col, moved, id],
            |r| r.get(0),
        )
        .optional()
    };
    Ok(match place {
        Place::Before(b) => {
            let Some(bpos) = at(b)? else { return Ok(None) };
            let prev: Option<f64> = conn
                .query_row(
                    &format!(
                        "SELECT position {live} AND (position < ?3 OR (position = ?3 AND id < ?4))
                         ORDER BY position DESC, id DESC LIMIT 1"
                    ),
                    rusqlite::params![col, moved, bpos, b],
                    |r| r.get(0),
                )
                .optional()?;
            Some(prev.map_or(bpos - 1.0, |p| (p + bpos) / 2.0))
        }
        Place::After(a) => {
            let Some(apos) = at(a)? else { return Ok(None) };
            let next: Option<f64> = conn
                .query_row(
                    &format!(
                        "SELECT position {live} AND (position > ?3 OR (position = ?3 AND id > ?4))
                         ORDER BY position, id LIMIT 1"
                    ),
                    rusqlite::params![col, moved, apos, a],
                    |r| r.get(0),
                )
                .optional()?;
            Some(next.map_or(apos + 1.0, |n| (apos + n) / 2.0))
        }
        Place::Top => Some(conn.query_row(
            &format!("SELECT COALESCE(MIN(position), 0) - 1 {live}"),
            rusqlite::params![col, moved],
            |r| r.get(0),
        )?),
        Place::End => Some(conn.query_row(
            &format!("SELECT COALESCE(MAX(position), 0) + 1 {live}"),
            rusqlite::params![col, moved],
            |r| r.get(0),
        )?),
    })
}

/// One page of a board column, ordered by `(position, id)`, after `after` (the last
/// card shown); with `starred`, only the starred cards. Returns the rows and the cursor
/// for the next page, if there is one.
pub fn board_page<T>(
    conn: &rusqlite::Connection,
    select: &str,
    col: &str,
    starred: bool,
    after: Option<&Cursor>,
    limit: i64,
    map: impl FnMut(&rusqlite::Row) -> rusqlite::Result<(f64, i64, T)>,
) -> rusqlite::Result<(Vec<T>, Option<Cursor>)> {
    let (pos, id) = after
        .and_then(|c| c.key_f64(0).map(|p| (p, c.id)))
        .unwrap_or((f64::NEG_INFINITY, i64::MIN));
    let only = if starred { " AND starred = 1" } else { "" };
    let mut st = conn.prepare_cached(&format!(
        "{select} WHERE col = ?1 AND archived_at IS NULL{only}
           AND (position > ?2 OR (position = ?2 AND id > ?3))
         ORDER BY position, id LIMIT ?4"
    ))?;
    let mut rows = st
        .query_map(rusqlite::params![col, pos, id, limit + 1], map)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = trim(&mut rows, limit);
    let next = if more {
        rows.last().map(|(p, i, _)| Cursor::of(&[&real(*p)], *i))
    } else {
        None
    };
    Ok((rows.into_iter().map(|(_, _, t)| t).collect(), next))
}

// ------------------------------------------------------------------ day groups

/// Day groups per page of a log, and the most a client may ask for.
pub const GROUPS_PAGE: i64 = 30;
pub const GROUPS_MAX: i64 = 100;
/// Entries rendered in one group's body before its own Show more.
pub const GROUP_BODY: i64 = 30;
pub const GROUP_BODY_MAX: i64 = 100;

/// One collapsed day group of a log (`details.day`): its true `count`, the first
/// entries, and `more` for the rest of that day.
pub struct DayGroup<T> {
    pub day: String,
    pub label: String,
    pub count: i64,
    pub entries: Vec<T>,
    pub more: Option<String>,
}

/// A log grouped by `day`, newest day first, entries newest (`id DESC`) first.
///
/// - `days_sql` lists days with counts: params `?1` = before this day, `?2` = limit;
///   e.g. `SELECT day, count(*) FROM answers WHERE day < ?1 GROUP BY day ORDER BY day DESC LIMIT ?2`.
/// - `rows_sql` gives each day's first entries: params `?1`/`?2` = oldest/newest day of
///   the page, `?3` = entries per day; its first two columns are `day` and `id`, e.g.
///   `SELECT day, id, … FROM (SELECT *, row_number() OVER (PARTITION BY day ORDER BY id DESC) AS rn
///   FROM answers WHERE day BETWEEN ?1 AND ?2) WHERE rn <= ?3 ORDER BY day DESC, id DESC`.
/// - `body_url` serves the rest of one day (`?day=…&after=…`, see [`day_entries`]);
///   `groups_url` the next groups (`?after=…`).
pub struct DayLog<'a> {
    pub days_sql: &'a str,
    pub rows_sql: &'a str,
    pub body_url: &'a str,
    pub groups_url: &'a str,
}

impl DayLog<'_> {
    /// One page of groups before `before` (the cursor's day), each with at most
    /// `per_group` entries, plus the URL of the next page.
    pub fn groups<T>(
        &self,
        conn: &rusqlite::Connection,
        before: Option<&Cursor>,
        groups: i64,
        per_group: i64,
        mut map: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<(Vec<DayGroup<T>>, Option<String>)> {
        let before = before.map_or("~", |c| c.key(0));
        let mut days: Vec<(String, i64)> = conn
            .prepare_cached(self.days_sql)?
            .query_map(rusqlite::params![before, groups + 1], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let more = trim(&mut days, groups);
        let (Some((newest, _)), Some((oldest, _))) = (days.first(), days.last()) else {
            return Ok((Vec::new(), None));
        };
        let mut out: Vec<DayGroup<T>> = days
            .iter()
            .map(|(d, n)| DayGroup {
                label: crate::core::time::fmt_day(d),
                day: d.clone(),
                count: *n,
                entries: Vec::new(),
                more: None,
            })
            .collect();
        let mut last_id: Vec<i64> = vec![0; out.len()];
        let mut st = conn.prepare_cached(self.rows_sql)?;
        let mut rows = st.query(rusqlite::params![oldest, newest, per_group + 1])?;
        while let Some(r) = rows.next()? {
            let day: String = r.get(0)?;
            let id: i64 = r.get(1)?;
            let Some(i) = out.iter().position(|g| g.day == day) else {
                continue;
            };
            if out[i].entries.len() as i64 >= per_group {
                out[i].more = Some(more_url(
                    self.body_url,
                    &[("day", &day)],
                    &Cursor::of(&[], last_id[i]),
                ));
                continue;
            }
            out[i].entries.push(map(r)?);
            last_id[i] = id;
        }
        let next = more.then(|| {
            let last = out.last().map_or("", |g| g.day.as_str());
            more_url(self.groups_url, &[], &Cursor::of(&[last], 0))
        });
        Ok((out, next))
    }
}

/// The rest of one day group: entries of `day` older than the cursor (`id DESC`).
/// `sql` takes `?1` = day, `?2` = before this id, `?3` = limit, and returns `id` first.
pub fn day_entries<T>(
    conn: &rusqlite::Connection,
    sql: &str,
    body_url: &str,
    day: &str,
    after: Option<&Cursor>,
    limit: i64,
    mut map: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
) -> rusqlite::Result<(Vec<T>, Option<String>)> {
    let before = after.map_or(i64::MAX, |c| c.id);
    let mut st = conn.prepare_cached(sql)?;
    let mut rows = st
        .query_map(rusqlite::params![day, before, limit + 1], |r| {
            Ok((r.get::<_, i64>(0)?, map(r)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = trim(&mut rows, limit);
    let next = match rows.last() {
        Some((id, _)) if more => Some(more_url(body_url, &[("day", day)], &Cursor::of(&[], *id))),
        _ => None,
    };
    Ok((rows.into_iter().map(|(_, t)| t).collect(), next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_clamped() {
        assert_eq!(limit(None, 30, 100), 30);
        assert_eq!(limit(Some(0), 30, 100), 1);
        assert_eq!(limit(Some(-5), 30, 100), 1);
        assert_eq!(limit(Some(5000), 30, 100), 100);
    }

    #[test]
    fn cursors_round_trip() {
        let c = Cursor::of(&["2026-12-01T19:20:00Z", "1"], 42);
        assert_eq!(Cursor::decode(&c.encode()), Some(c));
        let p = Cursor::of(&[&real(-0.1 + 1e-9)], 7);
        assert_eq!(p.key_f64(0), Some(-0.1 + 1e-9));
        assert_eq!(Cursor::decode("not base64!"), None);
        assert_eq!(Cursor::decode(""), None);
    }

    #[test]
    fn trimming_reports_a_next_page() {
        let mut v = vec![1, 2, 3];
        assert!(trim(&mut v, 2));
        assert_eq!(v, [1, 2]);
        assert!(!trim(&mut v, 2));
    }

    #[test]
    fn urls() {
        let c = Cursor::of(&[], 3);
        assert_eq!(
            more_url("/x", &[("q", "a b&c")], &c),
            format!("/x?q=a%20b%26c&after={}", c.encode())
        );
        assert_eq!(
            more_url("/x?k=1", &[], &c),
            format!("/x?k=1&after={}", c.encode())
        );
    }
}
