//! YouTube tape review: timestamped notes that follow a video (SPEC section 7, tape).
//! Only the video id and the note text are stored.

use askama::Template;
use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::{AppState, YOUTUBE_FRAME};
use crate::core::activity::{self, Kind};
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageError, PageResult};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::time;

/// Longest timestamp accepted: 48 hours, in seconds.
const MAX_SECONDS: i64 = 48 * 3600;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/tape", get(list_page))
        .route("/tape/{id}", get(tape_page))
        .route("/api/tape", post(create_tape))
        .route("/api/tape/{id}", axum::routing::delete(delete_tape))
        .route("/api/tape/{id}/notes", post(add_note))
        .route(
            "/api/tape/{id}/notes/{note_id}",
            patch(edit_note).delete(delete_note),
        )
}

// ---------------------------------------------------------------------------
// URL parsing

fn is_video_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Extracts the 11-character video id from a YouTube link: `watch?v=`, `youtu.be/`,
/// `/shorts/`, `/embed/` and `/live/` forms. Anything else gives `None`.
pub fn parse_video_id(input: &str) -> Option<String> {
    let s = input.trim();
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(end);
    let host = host.to_ascii_lowercase();
    let tail = tail.split('#').next().unwrap_or("");
    let (path, query) = tail.split_once('?').unwrap_or((tail, ""));
    let first = |p: &str| p.split('/').next().unwrap_or("").to_string();
    let id = if host == "youtu.be" {
        first(path.strip_prefix('/')?)
    } else if matches!(
        host.as_str(),
        "youtube.com"
            | "www.youtube.com"
            | "m.youtube.com"
            | "music.youtube.com"
            | "youtube-nocookie.com"
            | "www.youtube-nocookie.com"
    ) {
        if path == "/watch" || path == "/watch/" {
            query
                .split('&')
                .find_map(|kv| kv.strip_prefix("v="))?
                .to_string()
        } else {
            let p = path.strip_prefix('/')?;
            let (kind, after) = p.split_once('/')?;
            if !matches!(kind, "shorts" | "embed" | "live") {
                return None;
            }
            first(after)
        }
    } else {
        return None;
    };
    is_video_id(&id).then_some(id)
}

// ---------------------------------------------------------------------------
// Pages

struct TapeRow {
    id: i64,
    title: String,
    notes: i64,
}

struct DayGroup {
    label: String,
    tapes: Vec<TapeRow>,
}

#[derive(Template)]
#[template(path = "tape/index.html")]
struct IndexTpl {
    page: Page,
    groups: Vec<DayGroup>,
}

struct NoteView {
    id: i64,
    seconds: i64,
    time: String,
    text: String,
}

#[derive(Template)]
#[template(path = "tape/view.html")]
struct ViewTpl {
    page: Page,
    id: i64,
    youtube_id: String,
    title: String,
    notes: Vec<NoteView>,
}

/// `M:SS`; minutes keep growing past an hour.
pub fn fmt_time(seconds: i64) -> String {
    let s = seconds.max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

async fn list_page(_: Owner, page: Page, State(st): State<AppState>) -> PageResult {
    let groups = st.db.with(|conn| -> rusqlite::Result<Vec<DayGroup>> {
        let mut stmt = conn.prepare(
            "SELECT t.id, t.title, t.day,
                    (SELECT count(*) FROM tape_notes n WHERE n.tape_id = t.id)
             FROM tapes t ORDER BY t.day DESC, t.id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(2)?,
                TapeRow {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    notes: r.get(3)?,
                },
            ))
        })?;
        let mut groups: Vec<(String, DayGroup)> = Vec::new();
        for row in rows {
            let (day, tape) = row?;
            match groups.last_mut() {
                Some((d, g)) if *d == day => g.tapes.push(tape),
                _ => groups.push((
                    day.clone(),
                    DayGroup {
                        label: time::fmt_day(&day),
                        tapes: vec![tape],
                    },
                )),
            }
        }
        Ok(groups.into_iter().map(|(_, g)| g).collect())
    })?;
    render(&IndexTpl {
        page: page.at("/tape", "Tape"),
        groups,
    })
}

async fn tape_page(
    _: Owner,
    page: Page,
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> PageResult {
    let (youtube_id, title, notes) = st.db.with(
        |conn| -> rusqlite::Result<(String, String, Vec<NoteView>)> {
            let (yid, title) = conn.query_row(
                "SELECT youtube_id, title FROM tapes WHERE id = ?1",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )?;
            let mut stmt = conn.prepare(
                "SELECT id, seconds, text FROM tape_notes WHERE tape_id = ?1
                 ORDER BY seconds, id",
            )?;
            let notes = stmt
                .query_map([id], |r| {
                    let seconds: i64 = r.get(1)?;
                    Ok(NoteView {
                        id: r.get(0)?,
                        seconds,
                        time: fmt_time(seconds),
                        text: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((yid, title, notes))
        },
    )?;
    let body = render(&ViewTpl {
        page: page.at("/tape", title.clone()),
        id,
        youtube_id,
        title,
        notes,
    })?;
    // This page alone may frame YouTube. No YouTube script is loaded: `tape.js` drives
    // the plain embed with postMessage, so `script-src` stays the app's own.
    let csp = st.config.csp(Some(YOUTUBE_FRAME));
    let mut resp = body.into_response();
    resp.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&csp).map_err(PageError::internal)?,
    );
    Ok(resp)
}

// ---------------------------------------------------------------------------
// API

#[derive(Deserialize)]
struct NewTape {
    url: String,
    title: Option<String>,
}

async fn create_tape(
    _: Owner,
    State(st): State<AppState>,
    Json(body): Json<NewTape>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let yid = parse_video_id(&body.url)
        .ok_or_else(|| ApiError::invalid("That does not look like a YouTube video link."))?;
    let title = body.title.as_deref().map(str::trim).unwrap_or("");
    limits::max_len("Title", title, limits::TITLE)?;
    let title = if title.is_empty() {
        format!("Tape {}", time::fmt_day(&time::today()))
    } else {
        title.to_string()
    };
    let id = st.db.with(|conn| -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO tapes (youtube_id, title, day, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![yid, title, time::today(), time::now_utc()],
        )?;
        Ok(conn.last_insert_rowid())
    })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": id, "youtube_id": yid, "title": title})),
    ))
}

async fn delete_tape(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let n = st
        .db
        .with(|conn| conn.execute("DELETE FROM tapes WHERE id = ?1", [id]))?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(Json(json!({"ok": true})))
}

fn tape_exists(conn: &Connection, id: i64) -> ApiResult<()> {
    conn.query_row("SELECT 1 FROM tapes WHERE id = ?1", [id], |_| Ok(()))?;
    Ok(())
}

fn check_seconds(s: i64) -> ApiResult<()> {
    if !(0..=MAX_SECONDS).contains(&s) {
        return Err(ApiError::invalid("Time is out of range."));
    }
    Ok(())
}

fn note_json(id: i64, seconds: i64, text: &str) -> Value {
    json!({"id": id, "seconds": seconds, "time": fmt_time(seconds), "text": text})
}

#[derive(Deserialize)]
struct NewNote {
    seconds: i64,
    text: String,
}

async fn add_note(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<NewNote>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let text = body.text.trim().to_string();
    limits::required("Note", &text, limits::TAPE_NOTE)?;
    check_seconds(body.seconds)?;
    let note_id = st.db.with(|conn| -> ApiResult<i64> {
        tape_exists(conn, id)?;
        let now = time::now_utc();
        conn.execute(
            "INSERT INTO tape_notes (tape_id, seconds, text, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![id, body.seconds, text, now],
        )?;
        let note_id = conn.last_insert_rowid();
        activity::log(conn, Kind::TapeNoteAdded, Some(id))?;
        Ok(note_id)
    })?;
    Ok((
        StatusCode::CREATED,
        Json(note_json(note_id, body.seconds, &text)),
    ))
}

#[derive(Deserialize)]
struct EditNote {
    seconds: Option<i64>,
    text: Option<String>,
}

async fn edit_note(
    _: Owner,
    State(st): State<AppState>,
    Path((id, note_id)): Path<(i64, i64)>,
    Json(body): Json<EditNote>,
) -> ApiResult<Json<Value>> {
    let text = body.text.as_deref().map(str::trim);
    if let Some(t) = text {
        limits::required("Note", t, limits::TAPE_NOTE)?;
    }
    if let Some(s) = body.seconds {
        check_seconds(s)?;
    }
    let v = st.db.with(|conn| -> ApiResult<Value> {
        let (seconds, old): (i64, String) = conn.query_row(
            "SELECT seconds, text FROM tape_notes WHERE id = ?1 AND tape_id = ?2",
            [note_id, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let seconds = body.seconds.unwrap_or(seconds);
        let text = text.map(str::to_string).unwrap_or(old);
        conn.execute(
            "UPDATE tape_notes SET seconds = ?1, text = ?2, updated_at = ?3 WHERE id = ?4",
            params![seconds, text, time::now_utc(), note_id],
        )?;
        Ok(note_json(note_id, seconds, &text))
    })?;
    Ok(Json(v))
}

async fn delete_note(
    _: Owner,
    State(st): State<AppState>,
    Path((id, note_id)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    let n = st.db.with(|conn| {
        conn.execute(
            "DELETE FROM tape_notes WHERE id = ?1 AND tape_id = ?2",
            [note_id, id],
        )
    })?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(Json(json!({"ok": true})))
}
