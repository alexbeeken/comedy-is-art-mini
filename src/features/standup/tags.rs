//! Free-text tags on stand-up stickies: normalizing, the `?tag=` filter, the tag bar.
//!
//! A tag is its normalized text: trimmed, a leading `#` dropped, inner whitespace
//! collapsed, lowercase, at most `MAX_LEN` characters. Several `?tag=` filters combine
//! with AND: a sticky must carry every one.

use std::collections::HashMap;
use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use rusqlite::Connection;

use crate::core::paging;

pub const MAX_LEN: usize = 30;
/// Tags on one sticky, and tags in one filter.
pub const MAX_PER_STICKY: usize = 20;
pub const MAX_FILTER: usize = 5;
/// `in_use` with no limit (SQLite reads a negative `LIMIT` as none): the filter modal and
/// the tag field list every tag in use.
pub const ALL: i64 = -1;

/// The tag `raw` stands for; empty when there is nothing left of it.
pub fn normalize(raw: &str) -> String {
    let t: String = raw
        .trim()
        .trim_start_matches('#')
        .chars()
        .filter(|c| !c.is_control() || c.is_whitespace())
        .collect();
    t.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3])
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The `?tag=a&tag=b` of a request, normalized and without repeats. Anything past
/// `MAX_FILTER` is ignored.
pub struct Tags(pub Vec<String>);

impl Tags {
    pub fn parse(query: &str) -> Tags {
        let mut out: Vec<String> = Vec::new();
        for pair in query.split('&') {
            let Some(v) = pair.strip_prefix("tag=") else {
                continue;
            };
            let t = normalize(&unescape(v));
            if !t.is_empty() && t.chars().count() <= MAX_LEN && !out.contains(&t) {
                out.push(t);
            }
        }
        out.truncate(MAX_FILTER);
        Tags(out)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Tags {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Tags::parse(parts.uri.query().unwrap_or("")))
    }
}

/// `?tag=a&tag=b` for links (empty with no tags); `first` is the separator to start with.
pub fn query(tags: &[String], first: char) -> String {
    let mut out = String::new();
    let mut sep = first;
    for t in tags {
        out.push(sep);
        out.push_str("tag=");
        out.push_str(&paging::encode(t));
        sep = '&';
    }
    out
}

/// What `FROM` reads: the stickies carrying every tag, or all of them with no filter.
/// Tags are normalized text with no control characters, so quoting `'` is enough.
pub fn source(tags: &[String]) -> String {
    if tags.is_empty() {
        return "stickies".to_string();
    }
    let list: Vec<String> = tags
        .iter()
        .map(|t| format!("'{}'", t.replace('\'', "''")))
        .collect();
    format!(
        "(SELECT * FROM stickies WHERE id IN (SELECT sticky_id FROM sticky_tags
           WHERE tag IN ({}) GROUP BY sticky_id HAVING count(*) = {})) AS stickies",
        list.join(", "),
        tags.len()
    )
}

/// Live stickies of a column that carry every tag (and, with `only`, a star).
pub fn count(conn: &Connection, col: &str, tags: &[String], only: bool) -> rusqlite::Result<i64> {
    conn.query_row(
        &format!(
            "SELECT count(*) FROM {} WHERE col = ?1 AND archived_at IS NULL
               AND (?2 = 0 OR starred = 1)",
            source(tags)
        ),
        rusqlite::params![col, only],
        |r| r.get(0),
    )
}

/// The tags of some stickies, each sticky's alphabetically.
pub fn of(conn: &Connection, ids: &[i64]) -> rusqlite::Result<HashMap<i64, Vec<String>>> {
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let list: Vec<String> = ids.iter().map(i64::to_string).collect();
    let mut st = conn.prepare(&format!(
        "SELECT sticky_id, tag FROM sticky_tags WHERE sticky_id IN ({}) ORDER BY tag",
        list.join(",")
    ))?;
    for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (id, tag) = row?;
        out.entry(id).or_default().push(tag);
    }
    Ok(out)
}

/// The tags in use on live stickies, most used first, with how many stickies carry each.
pub fn in_use(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut st = conn.prepare_cached(
        "SELECT t.tag, count(*) AS n FROM sticky_tags t
           JOIN stickies s ON s.id = t.sticky_id AND s.archived_at IS NULL
          GROUP BY t.tag ORDER BY n DESC, t.tag LIMIT ?1",
    )?;
    let rows = st.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

/// Replaces a sticky's tags with `tags` (already normalized and checked).
pub fn set(conn: &Connection, id: i64, tags: &[String]) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM sticky_tags WHERE sticky_id = ?1", [id])?;
    let mut st = conn.prepare_cached("INSERT INTO sticky_tags (sticky_id, tag) VALUES (?1, ?2)")?;
    for t in tags {
        st.execute(rusqlite::params![id, t])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_normalized() {
        assert_eq!(normalize("  #Air  Ports "), "air ports");
        assert_eq!(normalize("###"), "");
        assert_eq!(normalize("Dating\u{0}"), "dating");
    }

    #[test]
    fn the_filter_is_read_from_the_query() {
        let t = Tags::parse("show=all&tag=Airports&tag=%23dating&tag=air+ports&tag=airports&tag=");
        assert_eq!(t.0, ["airports", "dating", "air ports"]);
        assert_eq!(query(&t.0, '?'), "?tag=airports&tag=dating&tag=air%20ports");
        assert_eq!(Tags::parse("tag=%E9%A3%9B").0, ["\u{98db}"]);
        assert!(Tags::parse("tag=%zz%").0 == ["%zz%"]);
    }
}
