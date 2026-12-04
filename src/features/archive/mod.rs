//! Archived stickies and sketch cards (ideas and scripts): dated lists, search, restore,
//! delete forever. A card returns to the column it was archived from.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{Local, TimeZone};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::page::{render, Page};
use crate::core::paging::{self, Cursor, PageQuery};
use crate::core::time;
use crate::features::scripts::{col_label as card_col_label, note_title};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/standup/archive", get(standup_archive))
        .route("/sketch/archive", get(sketch_archive))
        .route("/standup/archive/list", get(standup_list))
        .route("/sketch/archive/list", get(sketch_list))
        .route("/api/archive", get(list))
        .route("/api/archive/{kind}/{id}/restore", post(restore))
        .route("/api/archive/{kind}/{id}", delete(delete_forever))
}

#[derive(Serialize, Clone, Debug)]
pub struct Entry {
    pub id: i64,
    /// "sticky" or "script" (a sketch card: an idea or a script).
    pub kind: &'static str,
    pub text: String,
    /// Where it returns to, e.g. "Jokes" or "Drafts hell".
    pub place: String,
    pub archived_at: String,
    /// Local day it was archived (YYYY-MM-DD).
    pub day: String,
}

fn local_day(utc: &str) -> String {
    time::parse_utc(utc)
        .map(|t| t.with_timezone(&Local).format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| utc.chars().take(10).collect())
}

fn like(q: &str) -> String {
    let mut s = String::from("%");
    for c in q.trim().chars() {
        if matches!(c, '%' | '_' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('%');
    s
}

fn col_label(col: &str) -> &'static str {
    match col {
        "observation" => "Observations",
        "joke" => "Jokes",
        "tightened" => "Tightened",
        "done" => "Done",
        _ => "",
    }
}

/// Archive rows per page (issue #85), and the most a client may ask for.
const PAGE: i64 = 50;
const MAX: i64 = 200;

/// The table, the text shown (an idea shows its first line and is searched by its whole
/// text), and the place labels of one archive.
struct Source {
    kind: &'static str,
    table: &'static str,
    text: &'static str,
    label: fn(&str) -> &'static str,
}

fn source(sketch: bool) -> Source {
    if sketch {
        Source {
            kind: "script",
            table: "scripts",
            text: "CASE WHEN col = 'ideas' THEN body ELSE title END",
            label: card_col_label,
        }
    } else {
        Source {
            kind: "sticky",
            table: "stickies",
            text: "text",
            label: col_label,
        }
    }
}

/// One page of the archive (newest first, keyset on `(archived_at, id)`), searched across
/// everything archived, grouped by local day with each group's true count.
fn page_of(
    conn: &Connection,
    sketch: bool,
    q: &str,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<Group>, Option<Cursor>)> {
    let src = source(sketch);
    let pat = like(q);
    let (at, id) = after.map_or(("~".to_string(), i64::MAX), |c| {
        (c.key(0).to_string(), c.id)
    });
    let (table, text) = (src.table, src.text);
    // With no search term the LIKE is left out, so SQLite never reads the note bodies
    // just to match them.
    let search = !q.is_empty();
    let filter = if search {
        format!("AND {text} LIKE ?1 ESCAPE '\\'")
    } else {
        String::new()
    };
    let mut st = conn.prepare_cached(&format!(
        "SELECT id, {text}, col, archived_at FROM {table}
          WHERE archived_at IS NOT NULL {filter}
            AND (archived_at < ?2 OR (archived_at = ?2 AND id < ?3))
          ORDER BY archived_at DESC, id DESC LIMIT ?4"
    ))?;
    let limit_plus = limit + 1;
    let blank = String::new();
    let params: [&dyn rusqlite::ToSql; 4] =
        [if search { &pat } else { &blank }, &at, &id, &limit_plus];
    let mut rows: Vec<Entry> = st
        .query_map(params.as_slice(), |r| {
            let text: String = r.get(1)?;
            let col: String = r.get(2)?;
            let at: String = r.get(3)?;
            Ok(Entry {
                id: r.get(0)?,
                kind: src.kind,
                text: if sketch {
                    note_title(&text).to_string()
                } else {
                    text
                },
                place: (src.label)(&col).to_string(),
                day: local_day(&at),
                archived_at: at,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let more = paging::trim(&mut rows, limit);
    let next = match rows.last() {
        Some(e) if more => Some(Cursor::of(&[&e.archived_at], e.id)),
        _ => None,
    };
    let mut groups = group(rows);
    // A day may continue on the next page: the summary shows the day's true count.
    // One query for every day on the page: a sum per day over the page's whole range.
    let bounds: Vec<Option<(String, String)>> = groups.iter().map(|g| utc_bounds(&g.day)).collect();
    if bounds.iter().any(Option::is_some) {
        let mut cols = Vec::new();
        let mut args: Vec<&dyn rusqlite::ToSql> = Vec::new();
        let (mut lo, mut hi) = (None::<&String>, None::<&String>);
        for (from, to) in bounds.iter().flatten() {
            let n = args.len();
            cols.push(format!(
                "coalesce(sum(archived_at >= ?{} AND archived_at < ?{}), 0)",
                n + 1,
                n + 2
            ));
            args.push(from);
            args.push(to);
            lo = Some(lo.map_or(from, |l| l.min(from)));
            hi = Some(hi.map_or(to, |h| h.max(to)));
        }
        let n = args.len();
        args.push(lo.expect("a bound"));
        args.push(hi.expect("a bound"));
        let mut sql = format!(
            "SELECT {} FROM {table} WHERE archived_at >= ?{} AND archived_at < ?{}",
            cols.join(", "),
            n + 1,
            n + 2
        );
        if search {
            args.push(&pat);
            sql.push_str(&format!(" AND {text} LIKE ?{} ESCAPE '\\'", n + 3));
        }
        let counts: Vec<i64> = conn.prepare(&sql)?.query_row(args.as_slice(), |r| {
            (0..cols.len()).map(|i| r.get(i)).collect()
        })?;
        let mut counts = counts.into_iter();
        for (g, b) in groups.iter_mut().zip(&bounds) {
            if b.is_some() {
                g.count = counts.next().unwrap_or(g.count);
            }
        }
    }
    Ok((groups, next))
}

/// The UTC instants (as stored text) where a local day starts and ends.
fn utc_bounds(day: &str) -> Option<(String, String)> {
    let d = time::parse_day(day)?;
    let at = |d: chrono::NaiveDate| {
        Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
            .earliest()
            .map(|t| time::fmt_utc(t.with_timezone(&chrono::Utc)))
    };
    Some((at(d)?, at(d.succ_opt()?)?))
}

// ------------------------------------------------------------------ pages

struct Group {
    day: String,
    label: String,
    count: i64,
    entries: Vec<Entry>,
}

#[derive(Template)]
#[template(path = "archive/index.html")]
struct IndexTpl {
    page: Page,
    heading: &'static str,
    noun: &'static str,
    kind: &'static str,
    groups: Vec<Group>,
    open: bool,
    more: Option<String>,
}

#[derive(Template)]
#[template(path = "archive/list.html")]
struct ListTpl {
    groups: Vec<Group>,
    open: bool,
    more: Option<String>,
}

fn group(list: Vec<Entry>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for e in list {
        match groups.last_mut() {
            Some(g) if g.day == e.day => {
                g.count += 1;
                g.entries.push(e);
            }
            _ => groups.push(Group {
                label: time::fmt_day(&e.day),
                day: e.day.clone(),
                count: 1,
                entries: vec![e],
            }),
        }
    }
    groups
}

fn list_path(sketch: bool) -> &'static str {
    if sketch {
        "/sketch/archive/list"
    } else {
        "/standup/archive/list"
    }
}

fn more_link(sketch: bool, q: &str, next: Option<Cursor>) -> Option<String> {
    next.map(|c| paging::more_url(list_path(sketch), &[("q", q)], &c))
}

fn archive_page(page: Page, state: &AppState, sketch: bool) -> PageResult {
    let (groups, next) = state
        .db
        .with(|conn| page_of(conn, sketch, "", None, PAGE))?;
    let route = if sketch {
        "/sketch/archive"
    } else {
        "/standup/archive"
    };
    render(&IndexTpl {
        page: page.at(route, "Archive"),
        heading: if sketch {
            "Archived ideas and scripts"
        } else {
            "Archived stickies"
        },
        noun: if sketch {
            "ideas and scripts"
        } else {
            "stickies"
        },
        kind: if sketch { "sketch" } else { "standup" },
        groups,
        open: false,
        more: more_link(sketch, "", next),
    })
}

async fn standup_archive(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    archive_page(page, &state, false)
}

async fn sketch_archive(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    archive_page(page, &state, true)
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
}

/// `GET /{standup,sketch}/archive/list?q=…&after=…`: a page of the archive as HTML day
/// groups (search results and Show more). Groups are open while searching.
fn list_fragment(state: &AppState, sketch: bool, q: &str, p: &PageQuery) -> ApiResult<Response> {
    let limit = p.limit(PAGE, MAX);
    let (groups, next) = state
        .db
        .with(|conn| page_of(conn, sketch, q, p.cursor().as_ref(), limit))?;
    let tpl = ListTpl {
        groups,
        open: !q.trim().is_empty(),
        more: more_link(sketch, q, next),
    };
    Ok(Html(tpl.render()?).into_response())
}

async fn standup_list(
    _: Owner,
    State(state): State<AppState>,
    Query(s): Query<SearchQuery>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    list_fragment(&state, false, &s.q, &p)
}

async fn sketch_list(
    _: Owner,
    State(state): State<AppState>,
    Query(s): Query<SearchQuery>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    list_fragment(&state, true, &s.q, &p)
}

// ------------------------------------------------------------------ api

#[derive(Deserialize)]
struct ListQuery {
    /// "standup" (stickies, default) or "sketch" (ideas and scripts).
    #[serde(default)]
    kind: String,
    #[serde(default)]
    q: String,
}

/// `GET /api/archive?kind=…&q=…&after=…&limit=…`: one page of day groups and `next`
/// (the cursor for `after`, or null at the end).
async fn list(
    _: Owner,
    State(state): State<AppState>,
    Query(l): Query<ListQuery>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Json<Value>> {
    let sketch = match l.kind.as_str() {
        "" | "standup" => false,
        "sketch" => true,
        _ => return Err(ApiError::bad_request("kind must be standup or sketch")),
    };
    let limit = p.limit(PAGE, MAX);
    let (groups, next) = state
        .db
        .with(|conn| page_of(conn, sketch, &l.q, p.cursor().as_ref(), limit))?;
    let days: Vec<Value> = groups
        .into_iter()
        .map(|g| json!({ "day": g.day, "label": g.label, "count": g.count, "entries": g.entries }))
        .collect();
    Ok(Json(
        json!({ "groups": days, "next": next.map(|c| c.encode()) }),
    ))
}

fn table(kind: &str) -> Result<&'static str, ApiError> {
    match kind {
        "sticky" => Ok("stickies"),
        "script" => Ok("scripts"),
        _ => Err(ApiError::not_found()),
    }
}

async fn restore(
    _: Owner,
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let t = table(&kind)?;
    state.db.with(|conn| {
        let n = conn.execute(
            &format!(
                "UPDATE {t} SET archived_at = NULL, updated_at = ?1
                 WHERE id = ?2 AND archived_at IS NOT NULL"
            ),
            params![time::now_utc(), id],
        )?;
        if n == 0 {
            return Err(ApiError::not_found());
        }
        Ok(Json(json!({ "id": id, "restored": true })))
    })
}

async fn delete_forever(
    _: Owner,
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let t = table(&kind)?;
    state.db.with(|conn| {
        let n = conn.execute(
            &format!("DELETE FROM {t} WHERE id = ?1 AND archived_at IS NOT NULL"),
            [id],
        )?;
        if n == 0 {
            return Err(ApiError::not_found());
        }
        Ok(Json(json!({ "id": id, "deleted": true })))
    })
}
