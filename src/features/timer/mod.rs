//! Writing timer (sidebar widget and API).
//!
//! State lives in `timer_sessions`. Every call first normalises the table: a running
//! session with no heartbeat for five minutes is closed at its last heartbeat, and a
//! running session that crossed local midnight is split so each row has the right `day`.
//! The logic takes the current instant and a time zone so tests can inject both.

use axum::extract::{Json, State};
use axum::routing::{get, post};
use axum::Router;
use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::db;
use crate::core::error::{ApiError, ApiResult};
use crate::core::time::{fmt_utc, parse_utc};

/// Seconds without a heartbeat after which a running session counts as abandoned.
pub const STALE_SECONDS: i64 = 300;
pub const FOCI: [&str; 4] = ["standup", "sketch", "improv", "none"];
/// Sessions the timer panel lists (the latest of today); the calendar day has them all.
pub const PANEL_SESSIONS: i64 = 20;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/timer", get(get_api_timer))
        .route("/api/timer/start", post(post_api_timer_start))
        .route("/api/timer/stop", post(post_api_timer_stop))
        .route("/api/timer/heartbeat", post(post_api_timer_heartbeat))
        .route("/api/timer/focus", post(post_api_timer_focus))
}

#[derive(Deserialize)]
struct FocusBody {
    focus: String,
}

fn check_focus(focus: &str) -> ApiResult<()> {
    if FOCI.contains(&focus) {
        Ok(())
    } else {
        Err(ApiError::invalid(
            "Focus must be standup, sketch, improv or none.",
        ))
    }
}

async fn get_api_timer(_: Owner, State(s): State<AppState>) -> ApiResult<Json<Value>> {
    run(&s, |c, now| snapshot(c, now, &Local))
}

/// The snapshot `GET /api/timer` returns, for the page to carry (`data-timer`): the same
/// function, so the two cannot drift. `None` if the database call fails.
pub fn snapshot_now(conn: &mut Connection) -> Option<Value> {
    snapshot(conn, Utc::now(), &Local).ok()
}

async fn post_api_timer_start(
    _: Owner,
    State(s): State<AppState>,
    Json(b): Json<FocusBody>,
) -> ApiResult<Json<Value>> {
    check_focus(&b.focus)?;
    run(&s, |c, now| start(c, now, &Local, &b.focus))
}

async fn post_api_timer_stop(_: Owner, State(s): State<AppState>) -> ApiResult<Json<Value>> {
    run(&s, |c, now| stop(c, now, &Local))
}

async fn post_api_timer_heartbeat(_: Owner, State(s): State<AppState>) -> ApiResult<Json<Value>> {
    run(&s, |c, now| heartbeat(c, now, &Local))
}

async fn post_api_timer_focus(
    _: Owner,
    State(s): State<AppState>,
    Json(b): Json<FocusBody>,
) -> ApiResult<Json<Value>> {
    check_focus(&b.focus)?;
    run(&s, |c, now| set_focus(c, now, &Local, &b.focus))
}

fn run(
    s: &AppState,
    f: impl FnOnce(&mut Connection, DateTime<Utc>) -> ApiResult<Value>,
) -> ApiResult<Json<Value>> {
    s.db.with(|c| f(c, Utc::now())).map(Json)
}

// ---------------------------------------------------------------- logic

struct Running {
    id: i64,
    started: DateTime<Utc>,
    heartbeat: DateTime<Utc>,
    focus: String,
}

fn day_of<Tz: TimeZone>(t: DateTime<Utc>, tz: &Tz) -> NaiveDate {
    t.with_timezone(tz).date_naive()
}

fn day_str<Tz: TimeZone>(t: DateTime<Utc>, tz: &Tz) -> String {
    day_of(t, tz).format("%Y-%m-%d").to_string()
}

/// The first local midnight strictly after `t`.
fn next_midnight<Tz: TimeZone>(t: DateTime<Utc>, tz: &Tz) -> DateTime<Utc> {
    let next = day_of(t, tz).succ_opt().unwrap_or_else(|| day_of(t, tz));
    let naive = next.and_hms_opt(0, 0, 0).expect("midnight");
    match tz.from_local_datetime(&naive).earliest() {
        Some(m) if m.with_timezone(&Utc) > t => m.with_timezone(&Utc),
        _ => t + Duration::hours(24),
    }
}

fn secs(a: DateTime<Utc>, b: DateTime<Utc>) -> i64 {
    (b - a).num_seconds().max(0)
}

fn running_row(conn: &Connection) -> rusqlite::Result<Option<Running>> {
    let row = db::one(
        conn,
        "SELECT id, started_at, last_heartbeat_at, focus FROM timer_sessions
             WHERE ended_at IS NULL ORDER BY id DESC LIMIT 1",
        [],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        },
    )
    .optional()?;
    Ok(row.and_then(|(id, s, h, focus)| {
        Some(Running {
            id,
            started: parse_utc(&s)?,
            heartbeat: parse_utc(&h)?,
            focus,
        })
    }))
}

/// Closes session `r` at `end`, splitting at each local midnight it crosses.
fn close_split<Tz: TimeZone>(
    conn: &Connection,
    r: &Running,
    end: DateTime<Utc>,
    tz: &Tz,
) -> rusqlite::Result<()> {
    let end = end.max(r.started);
    let mut from = r.started;
    let mut first = true;
    loop {
        let mid = next_midnight(from, tz);
        let to = if mid < end { mid } else { end };
        if first {
            conn.execute(
                "UPDATE timer_sessions SET ended_at = ?1, seconds = ?2, day = ?3,
                 last_heartbeat_at = MIN(last_heartbeat_at, ?1) WHERE id = ?4",
                params![fmt_utc(to), secs(from, to), day_str(from, tz), r.id],
            )?;
            first = false;
        } else {
            conn.execute(
                "INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds)
                 VALUES (?1, ?2, ?3, ?3, ?4, ?5)",
                params![day_str(from, tz), fmt_utc(from), fmt_utc(to), r.focus, secs(from, to)],
            )?;
        }
        if to >= end {
            return Ok(());
        }
        from = to;
    }
}

fn insert_running<Tz: TimeZone>(
    conn: &Connection,
    at: DateTime<Utc>,
    heartbeat: DateTime<Utc>,
    focus: &str,
    tz: &Tz,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO timer_sessions (day, started_at, last_heartbeat_at, focus) VALUES (?1, ?2, ?3, ?4)",
        params![day_str(at, tz), fmt_utc(at), fmt_utc(heartbeat), focus],
    )?;
    Ok(())
}

/// Closes a stale running session and splits one that crossed midnight.
fn normalize<Tz: TimeZone>(
    conn: &Connection,
    now: DateTime<Utc>,
    tz: &Tz,
) -> rusqlite::Result<Option<Running>> {
    let Some(mut r) = running_row(conn)? else {
        return Ok(None);
    };
    if secs(r.heartbeat, now) > STALE_SECONDS {
        close_split(conn, &r, r.heartbeat, tz)?;
        return Ok(None);
    }
    while day_of(r.started, tz) < day_of(now, tz) {
        let mid = next_midnight(r.started, tz);
        close_split(conn, &r, mid, tz)?;
        insert_running(conn, mid, r.heartbeat.max(mid), &r.focus, tz)?;
        r = running_row(conn)?.expect("just inserted");
    }
    Ok(Some(r))
}

fn goal_minutes(conn: &Connection) -> i64 {
    db::one(
        conn,
        "SELECT value FROM settings WHERE key = 'daily_goal_minutes'",
        [],
        |r| r.get::<_, String>(0),
    )
    .ok()
    .and_then(|v| v.parse().ok())
    .filter(|m| *m == 30 || *m == 60)
    .unwrap_or(30)
}

fn build<Tz: TimeZone>(conn: &Connection, now: DateTime<Utc>, tz: &Tz) -> rusqlite::Result<Value> {
    let run = running_row(conn)?;
    let day = day_str(now, tz);
    // Today's totals by focus: closed sessions summed in SQL, the open one counted to now.
    let mut by_focus = [0i64; 4];
    let mut stmt = conn.prepare_cached(
        "SELECT focus, SUM(seconds) FROM timer_sessions
         WHERE day = ?1 AND ended_at IS NOT NULL AND seconds IS NOT NULL GROUP BY focus",
    )?;
    for row in stmt.query_map([&day], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (focus, s) = row?;
        if let Some(i) = FOCI.iter().position(|f| *f == focus) {
            by_focus[i] += s;
        }
    }
    let mut stmt = conn.prepare_cached(
        "SELECT focus, started_at FROM timer_sessions
         WHERE day = ?1 AND (ended_at IS NULL OR seconds IS NULL)",
    )?;
    for row in stmt.query_map([&day], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (focus, started) = row?;
        if let Some(i) = FOCI.iter().position(|f| *f == focus) {
            by_focus[i] += parse_utc(&started).map_or(0, |t| secs(t, now));
        }
    }
    // The panel lists today's latest sessions (the calendar day lists them all).
    let sessions_total: i64 = conn.query_row(
        "SELECT count(*) FROM timer_sessions WHERE day = ?1",
        [&day],
        |r| r.get(0),
    )?;
    let mut stmt = conn.prepare_cached(
        "SELECT * FROM (
             SELECT id, focus, started_at, ended_at, seconds FROM timer_sessions
              WHERE day = ?1 ORDER BY started_at DESC, id DESC LIMIT ?2)
         ORDER BY started_at, id",
    )?;
    let rows = stmt.query_map(rusqlite::params![&day, PANEL_SESSIONS], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<i64>>(4)?,
        ))
    })?;
    let mut sessions = Vec::new();
    for row in rows {
        let (id, focus, started, ended, seconds) = row?;
        let s = match (&ended, seconds) {
            (Some(_), Some(s)) => s,
            _ => parse_utc(&started).map_or(0, |t| secs(t, now)),
        };
        sessions.push(json!({"id": id, "focus": focus, "started_at": started,
                             "ended_at": ended, "seconds": s}));
    }
    let by: serde_json::Map<String, Value> = FOCI
        .iter()
        .zip(by_focus)
        .map(|(f, s)| (f.to_string(), json!(s)))
        .collect();
    Ok(json!({
        "running": run.map(|r| json!({"id": r.id, "focus": r.focus, "started_at": fmt_utc(r.started)})),
        "now": fmt_utc(now),
        "today_seconds": by_focus.iter().sum::<i64>(),
        "by_focus": by,
        "goal_minutes": goal_minutes(conn),
        "sessions_today": sessions,
        "sessions_today_total": sessions_total,
        "today": day,
    }))
}

pub fn snapshot<Tz: TimeZone>(
    conn: &mut Connection,
    now: DateTime<Utc>,
    tz: &Tz,
) -> ApiResult<Value> {
    let tx = conn.transaction()?;
    normalize(&tx, now, tz)?;
    let v = build(&tx, now, tz)?;
    tx.commit()?;
    Ok(v)
}

pub fn start<Tz: TimeZone>(
    conn: &mut Connection,
    now: DateTime<Utc>,
    tz: &Tz,
    focus: &str,
) -> ApiResult<Value> {
    let tx = conn.transaction()?;
    if normalize(&tx, now, tz)?.is_some() {
        return Err(ApiError::conflict("A session is already running."));
    }
    insert_running(&tx, now, now, focus, tz)?;
    let v = build(&tx, now, tz)?;
    tx.commit()?;
    Ok(v)
}

pub fn stop<Tz: TimeZone>(conn: &mut Connection, now: DateTime<Utc>, tz: &Tz) -> ApiResult<Value> {
    let tx = conn.transaction()?;
    if let Some(r) = normalize(&tx, now, tz)? {
        close_split(&tx, &r, now, tz)?;
    }
    let v = build(&tx, now, tz)?;
    tx.commit()?;
    Ok(v)
}

pub fn heartbeat<Tz: TimeZone>(
    conn: &mut Connection,
    now: DateTime<Utc>,
    tz: &Tz,
) -> ApiResult<Value> {
    let tx = conn.transaction()?;
    if let Some(r) = normalize(&tx, now, tz)? {
        tx.execute(
            "UPDATE timer_sessions SET last_heartbeat_at = ?1 WHERE id = ?2",
            params![fmt_utc(now), r.id],
        )?;
    }
    let v = build(&tx, now, tz)?;
    tx.commit()?;
    Ok(v)
}

/// Ends the running session and starts one with the new focus. With nothing running,
/// or the same focus already running, nothing changes.
pub fn set_focus<Tz: TimeZone>(
    conn: &mut Connection,
    now: DateTime<Utc>,
    tz: &Tz,
    focus: &str,
) -> ApiResult<Value> {
    let tx = conn.transaction()?;
    if let Some(r) = normalize(&tx, now, tz)? {
        if r.focus != focus {
            close_split(&tx, &r, now, tz)?;
            insert_running(&tx, now, now, focus, tz)?;
        }
    }
    let v = build(&tx, now, tz)?;
    tx.commit()?;
    Ok(v)
}
