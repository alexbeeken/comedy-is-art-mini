//! JSON API for events (practice and performances) and the weekly routine.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::NaiveTime;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Deserializer, Serialize};

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult};
use crate::core::limits;
use crate::core::time;

const FOCI: [&str; 4] = ["standup", "sketch", "improv", "none"];
const MAX_MINUTES: i64 = 1440;

/// Distinguishes a missing field from an explicit `null` in a PATCH body.
fn double_opt<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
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

fn check_minutes(minutes: i64) -> ApiResult<()> {
    if (1..=MAX_MINUTES).contains(&minutes) {
        Ok(())
    } else {
        Err(ApiError::invalid("Minutes must be between 1 and 1440."))
    }
}

/// Empty string means "no time".
fn clean_time(t: Option<String>) -> ApiResult<Option<String>> {
    match t.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => {
            let parsed = NaiveTime::parse_from_str(&s, "%H:%M")
                .map_err(|_| ApiError::invalid("The start time must look like 19:30."))?;
            Ok(Some(parsed.format("%H:%M").to_string()))
        }
    }
}

// ------------------------------------------------------------------ events

#[derive(Serialize)]
pub struct Event {
    id: i64,
    day: String,
    kind: String,
    title: String,
    minutes: Option<i64>,
    focus: String,
    notes: String,
    planned: bool,
    start_time: Option<String>,
}

fn load_event(conn: &Connection, id: i64) -> rusqlite::Result<Event> {
    conn.query_row(
        "SELECT id, day, kind, title, minutes, focus, notes, planned, start_time
         FROM events WHERE id = ?1",
        [id],
        |r| {
            Ok(Event {
                id: r.get(0)?,
                day: r.get(1)?,
                kind: r.get(2)?,
                title: r.get(3)?,
                minutes: r.get(4)?,
                focus: r.get(5)?,
                notes: r.get(6)?,
                planned: r.get::<_, i64>(7)? != 0,
                start_time: r.get(8)?,
            })
        },
    )
}

fn validate_event(e: &mut Event) -> ApiResult<()> {
    if e.day.len() != 10 || time::parse_day(&e.day).is_none() {
        return Err(ApiError::invalid("The day must look like 2026-12-01."));
    }
    if e.kind != "performance" && e.kind != "practice" {
        return Err(ApiError::invalid("Kind must be performance or practice."));
    }
    limits::required("Title", &e.title, limits::TITLE)?;
    limits::max_len("Notes", &e.notes, limits::EVENT_NOTES)?;
    check_focus(&e.focus)?;
    if let Some(m) = e.minutes {
        check_minutes(m)?;
    }
    e.start_time = clean_time(e.start_time.take())?;
    Ok(())
}

#[derive(Deserialize)]
pub struct NewEvent {
    day: String,
    kind: String,
    title: String,
    minutes: Option<i64>,
    focus: String,
    notes: Option<String>,
    planned: Option<bool>,
    start_time: Option<String>,
}

/// A day holds at most `MAX_EVENTS_PER_DAY` events (issue #85: the day list is bounded
/// and nothing beyond it can be unreachable). `id` is the event being moved, if any.
fn room_on_day(conn: &rusqlite::Connection, day: &str, id: i64) -> ApiResult<()> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM events WHERE day = ?1 AND id <> ?2",
        (day, id),
        |r| r.get(0),
    )?;
    if n >= super::view::MAX_EVENTS_PER_DAY {
        return Err(ApiError::invalid(format!(
            "A day can hold at most {} items.",
            super::view::MAX_EVENTS_PER_DAY
        )));
    }
    Ok(())
}

pub async fn create_event(
    _: Owner,
    State(state): State<AppState>,
    Json(b): Json<NewEvent>,
) -> ApiResult<(StatusCode, Json<Event>)> {
    // A future day defaults to planned.
    let planned = b
        .planned
        .unwrap_or_else(|| time::parse_day(&b.day).is_some_and(|d| d > time::today_date()));
    let mut e = Event {
        id: 0,
        day: b.day,
        kind: b.kind,
        title: b.title.trim().to_string(),
        minutes: b.minutes,
        focus: b.focus,
        notes: b.notes.unwrap_or_default(),
        planned,
        start_time: b.start_time,
    };
    validate_event(&mut e)?;
    let now = time::now_utc();
    let id = state.db.with(|conn| -> ApiResult<i64> {
        room_on_day(conn, &e.day, 0)?;
        conn.execute(
            "INSERT INTO events (day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
            (
                &e.day,
                &e.kind,
                &e.title,
                e.minutes,
                &e.focus,
                &e.notes,
                i64::from(e.planned),
                &e.start_time,
                &now,
            ),
        )?;
        Ok(conn.last_insert_rowid())
    })?;
    e.id = id;
    Ok((StatusCode::CREATED, Json(e)))
}

#[derive(Deserialize, Default)]
pub struct EventPatch {
    day: Option<String>,
    kind: Option<String>,
    title: Option<String>,
    #[serde(default, deserialize_with = "double_opt")]
    minutes: Option<Option<i64>>,
    focus: Option<String>,
    notes: Option<String>,
    planned: Option<bool>,
    #[serde(default, deserialize_with = "double_opt")]
    start_time: Option<Option<String>>,
}

pub async fn update_event(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(p): Json<EventPatch>,
) -> ApiResult<Json<Event>> {
    state.db.with(|conn| -> ApiResult<Json<Event>> {
        let mut e = load_event(conn, id)?;
        if let Some(v) = p.day {
            if v != e.day {
                room_on_day(conn, &v, id)?;
            }
            e.day = v;
        }
        if let Some(v) = p.kind {
            e.kind = v;
        }
        if let Some(v) = p.title {
            e.title = v.trim().to_string();
        }
        if let Some(v) = p.minutes {
            e.minutes = v;
        }
        if let Some(v) = p.focus {
            e.focus = v;
        }
        if let Some(v) = p.notes {
            e.notes = v;
        }
        if let Some(v) = p.planned {
            e.planned = v;
        }
        if let Some(v) = p.start_time {
            e.start_time = v;
        }
        validate_event(&mut e)?;
        conn.execute(
            "UPDATE events SET day = ?1, kind = ?2, title = ?3, minutes = ?4, focus = ?5,
             notes = ?6, planned = ?7, start_time = ?8, updated_at = ?9 WHERE id = ?10",
            (
                &e.day,
                &e.kind,
                &e.title,
                e.minutes,
                &e.focus,
                &e.notes,
                i64::from(e.planned),
                &e.start_time,
                time::now_utc(),
                id,
            ),
        )?;
        Ok(Json(e))
    })
}

pub async fn delete_event(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    delete_row(&state, "events", id)
}

fn delete_row(state: &AppState, table: &str, id: i64) -> ApiResult<StatusCode> {
    let n = state
        .db
        .with(|conn| conn.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [id]))?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------------ routine

#[derive(Serialize, Deserialize)]
pub struct Routine {
    #[serde(default)]
    id: i64,
    weekday: i64,
    start_time: Option<String>,
    title: String,
    minutes: i64,
    focus: String,
}

fn validate_routine(r: &mut Routine) -> ApiResult<()> {
    if !(0..=6).contains(&r.weekday) {
        return Err(ApiError::invalid("Weekday must be 0 (Sunday) to 6."));
    }
    r.title = r.title.trim().to_string();
    limits::required("Title", &r.title, limits::TITLE)?;
    check_minutes(r.minutes)?;
    check_focus(&r.focus)?;
    r.start_time = clean_time(r.start_time.take())?;
    Ok(())
}

pub async fn create_routine(
    _: Owner,
    State(state): State<AppState>,
    Json(mut r): Json<Routine>,
) -> ApiResult<(StatusCode, Json<Routine>)> {
    validate_routine(&mut r)?;
    let id = state.db.with(|conn| -> ApiResult<i64> {
        let n: i64 = conn.query_row("SELECT count(*) FROM routine", [], |r| r.get(0))?;
        if n >= super::view::MAX_ROUTINE {
            return Err(ApiError::invalid(format!(
                "The weekly routine can hold at most {} items.",
                super::view::MAX_ROUTINE
            )));
        }
        conn.execute(
            "INSERT INTO routine (weekday, start_time, title, minutes, focus, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            (
                r.weekday,
                &r.start_time,
                &r.title,
                r.minutes,
                &r.focus,
                time::now_utc(),
            ),
        )?;
        Ok(conn.last_insert_rowid())
    })?;
    r.id = id;
    Ok((StatusCode::CREATED, Json(r)))
}

#[derive(Deserialize, Default)]
pub struct RoutinePatch {
    weekday: Option<i64>,
    #[serde(default, deserialize_with = "double_opt")]
    start_time: Option<Option<String>>,
    title: Option<String>,
    minutes: Option<i64>,
    focus: Option<String>,
}

pub async fn update_routine(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(p): Json<RoutinePatch>,
) -> ApiResult<Json<Routine>> {
    state.db.with(|conn| -> ApiResult<Json<Routine>> {
        let mut r = conn
            .query_row(
                "SELECT weekday, start_time, title, minutes, focus FROM routine WHERE id = ?1",
                [id],
                |row| {
                    Ok(Routine {
                        id,
                        weekday: row.get(0)?,
                        start_time: row.get(1)?,
                        title: row.get(2)?,
                        minutes: row.get(3)?,
                        focus: row.get(4)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(ApiError::not_found)?;
        if let Some(v) = p.weekday {
            r.weekday = v;
        }
        if let Some(v) = p.start_time {
            r.start_time = v;
        }
        if let Some(v) = p.title {
            r.title = v;
        }
        if let Some(v) = p.minutes {
            r.minutes = v;
        }
        if let Some(v) = p.focus {
            r.focus = v;
        }
        validate_routine(&mut r)?;
        conn.execute(
            "UPDATE routine SET weekday = ?1, start_time = ?2, title = ?3, minutes = ?4, focus = ?5
             WHERE id = ?6",
            (r.weekday, &r.start_time, &r.title, r.minutes, &r.focus, id),
        )?;
        Ok(Json(r))
    })
}

pub async fn delete_routine(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    delete_row(&state, "routine", id)
}
