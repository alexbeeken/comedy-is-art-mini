//! Sketch pitches board: Ideas, Legs, Ready.

use askama::Template;
use axum::extract::{Path, State};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::activity::{self, Kind};
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::time;

const COLS: [&str; 3] = ["ideas", "legs", "ready"];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/pitches", get(sketch_pitches))
        .route("/api/pitches", post(create))
        .route("/api/pitches/{id}", patch(edit))
        .route("/api/pitches/{id}/move", post(move_pitch))
        .route("/api/pitches/{id}/archive", post(archive))
        .route("/api/pitches/{id}/start-draft", post(start_draft))
}

struct Card {
    id: i64,
    text: String,
    day: String,
    ready: bool,
    started: bool,
}

struct Column {
    key: &'static str,
    label: &'static str,
    cards: Vec<Card>,
}

#[derive(Template)]
#[template(path = "pitches/board.html")]
struct BoardTpl {
    page: Page,
    cols: Vec<Column>,
    max: usize,
}

async fn sketch_pitches(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    let cards = state
        .db
        .with(|conn| -> rusqlite::Result<Vec<(String, Card)>> {
            let mut st = conn.prepare(
                "SELECT p.id, p.text, p.col, p.day,
                    EXISTS(SELECT 1 FROM scripts s WHERE s.pitch_id = p.id)
             FROM pitches p WHERE p.archived_at IS NULL
             ORDER BY p.position, p.id",
            )?;
            let rows = st.query_map([], |r| {
                let col: String = r.get(2)?;
                let day: String = r.get(3)?;
                Ok((
                    col.clone(),
                    Card {
                        id: r.get(0)?,
                        text: r.get(1)?,
                        day: time::fmt_day(&day),
                        ready: col == "ready",
                        started: r.get(4)?,
                    },
                ))
            })?;
            rows.collect()
        })?;
    let mut cols: Vec<Column> = [("ideas", "Ideas"), ("legs", "Legs"), ("ready", "Ready")]
        .into_iter()
        .map(|(key, label)| Column {
            key,
            label,
            cards: Vec::new(),
        })
        .collect();
    for (col, card) in cards {
        if let Some(c) = cols.iter_mut().find(|c| c.key == col) {
            c.cards.push(card);
        }
    }
    render(&BoardTpl {
        page: page.at("/sketch/pitches", "Pitches"),
        cols,
        max: limits::PITCH,
    })
}

#[derive(Deserialize)]
struct TextBody {
    text: String,
}

#[derive(Deserialize)]
struct MoveBody {
    col: String,
    before_id: Option<i64>,
}

fn clean(text: &str) -> Result<String, ApiError> {
    let t = text.trim();
    limits::required("Pitch", t, limits::PITCH)?;
    Ok(t.to_string())
}

fn exists(conn: &Connection, id: i64) -> ApiResult<()> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM pitches WHERE id = ?1 AND archived_at IS NULL",
        [id],
        |r| r.get(0),
    )?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(())
}

async fn create(
    _: Owner,
    State(state): State<AppState>,
    Json(body): Json<TextBody>,
) -> ApiResult<Json<Value>> {
    let text = clean(&body.text)?;
    let id = state.db.with(|conn| -> rusqlite::Result<i64> {
        let first: f64 = conn.query_row(
            "SELECT COALESCE(MIN(position), 0) - 1 FROM pitches WHERE col = 'ideas' AND archived_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        let now = time::now_utc();
        conn.execute(
            "INSERT INTO pitches (text, col, position, day, created_at, updated_at)
             VALUES (?1, 'ideas', ?2, ?3, ?4, ?4)",
            (&text, first, time::today(), &now),
        )?;
        let id = conn.last_insert_rowid();
        activity::log(conn, Kind::PitchAdded, Some(id))?;
        Ok(id)
    })?;
    Ok(Json(json!({ "id": id, "text": text, "col": "ideas" })))
}

async fn edit(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<TextBody>,
) -> ApiResult<Json<Value>> {
    let text = clean(&body.text)?;
    state.db.with(|conn| -> ApiResult<()> {
        exists(conn, id)?;
        conn.execute(
            "UPDATE pitches SET text = ?1, updated_at = ?2 WHERE id = ?3",
            (&text, time::now_utc(), id),
        )?;
        Ok(())
    })?;
    Ok(Json(json!({ "id": id, "text": text })))
}

async fn move_pitch(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<MoveBody>,
) -> ApiResult<Json<Value>> {
    if !COLS.contains(&body.col.as_str()) {
        return Err(ApiError::invalid("Column must be ideas, legs or ready."));
    }
    state.db.with(|conn| -> ApiResult<()> {
        exists(conn, id)?;
        let position = match body.before_id {
            Some(b) if b != id => {
                let (col, pos): (String, f64) = conn
                    .query_row(
                        "SELECT col, position FROM pitches WHERE id = ?1 AND archived_at IS NULL",
                        [b],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(ApiError::not_found)?;
                if col != body.col {
                    return Err(ApiError::invalid("That pitch is in another column."));
                }
                let prev: Option<f64> = conn.query_row(
                    "SELECT MAX(position) FROM pitches
                     WHERE col = ?1 AND archived_at IS NULL AND id != ?2 AND position < ?3",
                    (&body.col, id, pos),
                    |r| r.get(0),
                )?;
                match prev {
                    Some(p) => (p + pos) / 2.0,
                    None => pos - 1.0,
                }
            }
            _ => conn.query_row(
                "SELECT COALESCE(MAX(position), 0) + 1 FROM pitches
                 WHERE col = ?1 AND archived_at IS NULL AND id != ?2",
                (&body.col, id),
                |r| r.get(0),
            )?,
        };
        conn.execute(
            "UPDATE pitches SET col = ?1, position = ?2, updated_at = ?3 WHERE id = ?4",
            (&body.col, position, time::now_utc(), id),
        )?;
        Ok(())
    })?;
    Ok(Json(json!({ "id": id, "col": body.col })))
}

async fn archive(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| -> ApiResult<()> {
        exists(conn, id)?;
        let now = time::now_utc();
        conn.execute(
            "UPDATE pitches SET archived_at = ?1, updated_at = ?1 WHERE id = ?2",
            (&now, id),
        )?;
        Ok(())
    })?;
    Ok(Json(json!({ "id": id })))
}

async fn start_draft(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let script_id = state.db.with(|conn| -> ApiResult<i64> {
        let tx = conn.transaction()?;
        let (text, col): (String, String) = tx
            .query_row(
                "SELECT text, col FROM pitches WHERE id = ?1 AND archived_at IS NULL",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(ApiError::not_found)?;
        if col != "ready" {
            return Err(ApiError::conflict(
                "Only a Ready pitch can start a first draft.",
            ));
        }
        let started: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM scripts WHERE pitch_id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if started {
            return Err(ApiError::conflict(
                "A script was already started for this pitch.",
            ));
        }
        let first: f64 = tx.query_row(
            "SELECT COALESCE(MIN(position), 0) - 1 FROM scripts WHERE stage = 'first' AND archived_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        let now = time::now_utc();
        tx.execute(
            "INSERT INTO scripts (pitch_id, title, body, stage, position, first_draft_day, created_at, updated_at)
             VALUES (?1, ?2, '', 'first', ?3, ?4, ?5, ?5)",
            (id, &text, first, time::today(), &now),
        )?;
        let sid = tx.last_insert_rowid();
        activity::log(&tx, Kind::ScriptStarted, Some(sid))?;
        tx.commit()?;
        Ok(sid)
    })?;
    Ok(Json(json!({ "id": script_id })))
}
