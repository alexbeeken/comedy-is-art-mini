//! Journal: one free-text page per local day. Only today's page can be written; once the
//! day has passed it is final ("in ink"). Pages are read through `/journal/{day}` (works
//! without JS) and in batches from `/api/journal?around=` (the client's page cache).

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{Duration, Local, NaiveDate, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::json;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageError, PageResult};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::time;

/// A journal page holds as much as a script.
const BODY_MAX: usize = limits::SCRIPT;
/// Days before the shown day in a batch when it is today, and either side otherwise.
const BEFORE_TODAY: i64 = 24;
const SIDE: i64 = 12;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/journal", get(go_or_today))
        .route("/journal/{day}", get(day_page))
        .route("/api/journal", get(batch))
        .route("/api/journal/{day}", axum::routing::put(save))
}

// ------------------------------------------------------------------ dates

/// What `MM/DD/YY` means, or why it is not a day. `today` is the server's local date.
#[derive(Debug, PartialEq, Eq)]
pub enum Jump {
    Day(NaiveDate),
    BadFormat,
    NoSuchDate,
    Future,
}

pub const MSG_FORMAT: &str = "Write it as MM/DD/YY.";
pub const MSG_NO_DATE: &str = "That date doesn't exist.";
pub const MSG_FUTURE: &str = "That day hasn't happened yet.";

impl Jump {
    pub fn message(&self) -> Option<&'static str> {
        match self {
            Jump::Day(_) => None,
            Jump::BadFormat => Some(MSG_FORMAT),
            Jump::NoSuchDate => Some(MSG_NO_DATE),
            Jump::Future => Some(MSG_FUTURE),
        }
    }
}

/// Parses what the "Go to" box holds: month and day of one or two digits, a two digit
/// year (20YY).
pub fn parse_jump(text: &str, today: NaiveDate) -> Jump {
    let parts: Vec<&str> = text.trim().split('/').collect();
    let digits = |s: &str, lo: usize, hi: usize| {
        (lo..=hi).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
    };
    if parts.len() != 3
        || !digits(parts[0], 1, 2)
        || !digits(parts[1], 1, 2)
        || !digits(parts[2], 2, 2)
    {
        return Jump::BadFormat;
    }
    let n = |s: &str| s.parse::<u32>().unwrap_or(0);
    match NaiveDate::from_ymd_opt(2000 + n(parts[2]) as i32, n(parts[0]), n(parts[1])) {
        None => Jump::NoSuchDate,
        Some(d) if d > today => Jump::Future,
        Some(d) => Jump::Day(d),
    }
}

fn mdy(d: NaiveDate) -> String {
    d.format("%m/%d/%y").to_string()
}

fn iso(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// The `YYYY-MM-DD` form only (the one the app writes), as a date.
fn strict_day(s: &str) -> Option<NaiveDate> {
    (s.len() == 10).then(|| time::parse_day(s)).flatten()
}

/// `2026-12-15T17:04:00Z` as the server's local `5:04 pm`.
fn local_clock(updated_at: &str) -> String {
    time::parse_utc(updated_at)
        .map(|t| t.with_timezone(&Local).format("%-I:%M %P").to_string())
        .unwrap_or_default()
}

// ------------------------------------------------------------------ pages

#[derive(Deserialize)]
struct GoQuery {
    go: Option<String>,
    /// The day the form was submitted from, so an error can show that page again.
    from: Option<String>,
}

#[derive(Template)]
#[template(path = "journal/index.html")]
struct Tpl {
    page: Page,
    /// `YYYY-MM-DD` of the page shown, the server's today, and the neighbours.
    day: String,
    today: String,
    is_today: bool,
    long_date: String,
    short_date: String,
    body: String,
    earlier: String,
    later: String,
    /// "Saved 9:41 am." for a page already written today.
    saved: String,
    jump_text: String,
    jump_error: String,
}

fn read_body(conn: &Connection, day: &str) -> rusqlite::Result<Option<(String, String)>> {
    conn.query_row(
        "SELECT body, updated_at FROM journal_entries WHERE day = ?1",
        [day],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

fn build(
    page: Page,
    state: &AppState,
    date: NaiveDate,
    jump_text: String,
    jump_error: &str,
) -> PageResult {
    let today = time::today_date();
    let (body, saved) = state
        .db
        .with(|conn| read_body(conn, &iso(date)))?
        .map(|(b, at)| (b, local_clock(&at)))
        .unwrap_or_default();
    let is_today = date == today;
    render(&Tpl {
        page: page.at("/journal", "Journal"),
        day: iso(date),
        today: iso(today),
        is_today,
        long_date: date.format("%A, %B %-d").to_string(),
        short_date: mdy(date),
        body,
        earlier: iso(date - Duration::days(1)),
        later: iso(date + Duration::days(1)),
        saved: if is_today { saved } else { String::new() },
        jump_text,
        jump_error: jump_error.to_string(),
    })
}

/// `/journal` is today; with `?go=MM/DD/YY` it is the "Go to" form (no JS needed).
async fn go_or_today(
    _: Owner,
    page: Page,
    State(state): State<AppState>,
    Query(q): Query<GoQuery>,
) -> PageResult {
    let today = time::today_date();
    let Some(go) = q.go else {
        return build(page, &state, today, String::new(), "");
    };
    match parse_jump(&go, today) {
        Jump::Day(d) => Ok(Redirect::to(&format!("/journal/{}", iso(d))).into_response()),
        other => {
            let from = q
                .from
                .as_deref()
                .and_then(strict_day)
                .filter(|d| *d <= today)
                .unwrap_or(today);
            build(page, &state, from, go, other.message().unwrap_or(""))
        }
    }
}

async fn day_page(
    _: Owner,
    page: Page,
    State(state): State<AppState>,
    Path(day): Path<String>,
) -> PageResult {
    let date = strict_day(&day).ok_or_else(PageError::not_found)?;
    if date > time::today_date() {
        return Err(PageError::not_found());
    }
    build(page, &state, date, String::new(), "")
}

// ------------------------------------------------------------------ API

#[derive(Deserialize)]
struct Around {
    around: Option<String>,
}

/// 25 days for the client's cache: the 24 before today and today, or 12 either side of
/// another day (never past today). Days nobody wrote on come back with an empty body.
async fn batch(
    _: Owner,
    State(state): State<AppState>,
    Query(q): Query<Around>,
) -> ApiResult<Json<serde_json::Value>> {
    let today = time::today_date();
    let around = match q.around.as_deref() {
        None | Some("") => today,
        Some(s) => {
            strict_day(s).ok_or_else(|| ApiError::invalid("The day must look like 2026-12-01."))?
        }
    };
    if around > today {
        return Err(ApiError::invalid("That day hasn't happened yet."));
    }
    let (from, to) = if around == today {
        (today - Duration::days(BEFORE_TODAY), today)
    } else {
        (
            around - Duration::days(SIDE),
            (around + Duration::days(SIDE)).min(today),
        )
    };
    let rows = state.db.with(|conn| -> rusqlite::Result<_> {
        let mut st = conn
            .prepare_cached("SELECT day, body FROM journal_entries WHERE day BETWEEN ?1 AND ?2")?;
        let found = st.query_map(params![iso(from), iso(to)], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        found.collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()
    })?;
    let mut days = Vec::new();
    let mut d = from;
    while d <= to {
        let key = iso(d);
        let body = rows.get(&key).cloned().unwrap_or_default();
        days.push(json!({ "day": key, "body": body }));
        d += Duration::days(1);
    }
    Ok(Json(json!({ "today": iso(today), "days": days })))
}

#[derive(Deserialize)]
struct SaveBody {
    body: String,
}

/// Saves today's page. A page that has passed is final (409); a day that has not come
/// (or is not a day) is 422. An empty page is no page: the row is deleted.
async fn save(
    _: Owner,
    State(state): State<AppState>,
    Path(day): Path<String>,
    Json(input): Json<SaveBody>,
) -> ApiResult<Response> {
    let date =
        strict_day(&day).ok_or_else(|| ApiError::invalid("The day must look like 2026-12-01."))?;
    let today = time::today_date();
    if date > today {
        return Err(ApiError::invalid("That day hasn't happened yet."));
    }
    if date < today {
        return Err(ApiError::conflict("That page is now in ink."));
    }
    limits::max_len("The page", &input.body, BODY_MAX)?;
    let key = iso(date);
    if input.body.trim().is_empty() {
        state
            .db
            .with(|conn| conn.execute("DELETE FROM journal_entries WHERE day = ?1", [&key]))?;
        return Ok(Json(json!({ "day": key, "saved": "" })).into_response());
    }
    let now = Utc::now();
    state.db.with(|conn| {
        conn.execute(
            "INSERT INTO journal_entries (day, body, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(day) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at",
            params![key, input.body, time::fmt_utc(now)],
        )
    })?;
    let saved = now.with_timezone(&Local).format("%-I:%M %P").to_string();
    Ok(Json(json!({ "day": key, "saved": saved })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn jump_parsing() {
        let today = d(2026, 12, 15);
        assert_eq!(parse_jump("12/14/26", today), Jump::Day(d(2026, 12, 14)));
        assert_eq!(parse_jump(" 2/3/26 ", today), Jump::Day(d(2026, 2, 3)));
        assert_eq!(parse_jump("12/15/26", today), Jump::Day(today));
        assert_eq!(parse_jump("12/16/26", today), Jump::Future);
        assert_eq!(parse_jump("02/30/26", today), Jump::NoSuchDate);
        assert_eq!(parse_jump("13/01/26", today), Jump::NoSuchDate);
        assert_eq!(parse_jump("00/10/26", today), Jump::NoSuchDate);
        for bad in [
            "",
            "12-14-26",
            "12/14/2026",
            "12/14",
            "a/b/c",
            "12/14/2",
            "123/1/26",
        ] {
            assert_eq!(parse_jump(bad, today), Jump::BadFormat, "{bad}");
        }
    }
}
