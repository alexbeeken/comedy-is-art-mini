//! Stand-up ideas wall, board and cut/edit modal (SPEC section 7, "standup").

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::Local;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::activity::{self, Kind};
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::time;

const DAILY_TARGET: i64 = 100;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/ideas", get(ideas_page))
        .route("/standup/ideas", get(ideas_redirect))
        .route("/standup/board", get(board_page))
        .route("/standup/stickies/{id}/modal", get(modal))
        .route("/api/standup/stickies", post(create))
        .route("/api/standup/stickies/{id}/move", post(move_sticky))
        .route("/api/standup/stickies/{id}/archive", post(archive))
        .route("/api/standup/stickies/{id}/text", put(save_text))
}

// ------------------------------------------------------------------ helpers

fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

fn clock(created_at: &str) -> String {
    time::parse_utc(created_at)
        .map(|t| t.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

fn kind_label(kind: &str) -> &'static str {
    if kind == "joke" {
        "Joke"
    } else {
        "Observation"
    }
}

fn col_label(col: &str) -> &'static str {
    match col {
        "observation" => "Observation",
        "joke" => "Joke",
        "tightened" => "Tightened",
        _ => "Set / Backlog",
    }
}

/// The longest text a sticky in `col` may hold.
fn col_max(col: &str) -> usize {
    if col == "observation" {
        limits::OBSERVATION
    } else {
        limits::JOKE
    }
}

struct Row {
    id: i64,
    kind: String,
    col: String,
    text: String,
    day: String,
    created_at: String,
}

impl Row {
    fn from_sql(r: &rusqlite::Row) -> rusqlite::Result<Row> {
        Ok(Row {
            id: r.get(0)?,
            kind: r.get(1)?,
            col: r.get(2)?,
            text: r.get(3)?,
            day: r.get(4)?,
            created_at: r.get(5)?,
        })
    }

    fn view(self) -> StickyView {
        StickyView {
            id: self.id,
            words: words(&self.text),
            kind: kind_label(&self.kind),
            time: clock(&self.created_at),
            date: time::fmt_day(&self.day),
            text: self.text,
        }
    }

    fn json(&self) -> Value {
        json!({
            "id": self.id, "kind": self.kind, "col": self.col, "text": self.text,
            "day": self.day, "time": clock(&self.created_at), "words": words(&self.text),
        })
    }
}

const COLS: &str = "id, kind, col, text, day, created_at";

fn load(conn: &Connection, id: i64) -> ApiResult<Row> {
    conn.query_row(
        &format!("SELECT {COLS} FROM stickies WHERE id = ?1 AND archived_at IS NULL"),
        [id],
        Row::from_sql,
    )
    .optional()?
    .ok_or_else(ApiError::not_found)
}

struct StickyView {
    id: i64,
    text: String,
    kind: &'static str,
    time: String,
    date: String,
    words: usize,
}

// ------------------------------------------------------------------ pages

#[derive(Template)]
#[template(path = "ideas.html")]
struct IdeasTpl {
    page: Page,
    day_label: String,
    is_today: bool,
    count: i64,
    pct: i64,
    stickies: Vec<WallItem>,
    earlier: Vec<(String, String, i64)>,
}

/// One note on the wall: a stand-up sticky (opens its modal) or a sketch pitch (links to the board).
struct WallItem {
    id: i64,
    text: String,
    label: &'static str,
    variant: &'static str,
    time: String,
    pitch: bool,
}

#[derive(Deserialize)]
struct DayQuery {
    day: Option<String>,
}

/// The wall moved out of the Stand-up folder; old links keep their `?day=`.
async fn ideas_redirect(_: Owner, Query(q): Query<DayQuery>) -> Redirect {
    match q.day.filter(|d| time::parse_day(d).is_some()) {
        Some(d) => Redirect::to(&format!("/ideas?day={d}")),
        None => Redirect::to("/ideas"),
    }
}

async fn ideas_page(
    _: Owner,
    State(state): State<AppState>,
    page: Page,
    Query(q): Query<DayQuery>,
) -> PageResult {
    let today = time::today();
    let day = q
        .day
        .filter(|d| time::parse_day(d).is_some())
        .unwrap_or_else(|| today.clone());
    let (stickies, earlier) = state.db.with(|conn| -> rusqlite::Result<_> {
        let mut st = conn.prepare(&format!(
            "SELECT {COLS} FROM stickies WHERE day = ?1 AND archived_at IS NULL"
        ))?;
        let mut items: Vec<(String, WallItem)> = Vec::new();
        for row in st.query_map([&day], Row::from_sql)? {
            let row = row?;
            let (created, joke) = (row.created_at.clone(), row.kind == "joke");
            let v = row.view();
            items.push((
                created,
                WallItem {
                    id: v.id,
                    text: v.text,
                    label: v.kind,
                    variant: if joke { "joke" } else { "observation" },
                    time: v.time,
                    pitch: false,
                },
            ));
        }
        // Sketch cards pitched that day, whatever column they are in now.
        let mut st = conn.prepare(
            "SELECT id, CASE WHEN col = 'ideas' THEN body ELSE title END, created_at
             FROM scripts WHERE pitch_day = ?1 AND archived_at IS NULL",
        )?;
        let pitches = st.query_map([&day], |r| {
            let created: String = r.get(2)?;
            let text: String = r.get(1)?;
            Ok((
                created.clone(),
                WallItem {
                    id: r.get(0)?,
                    text: crate::features::scripts::note_title(&text).to_string(),
                    label: "Pitch",
                    variant: "pitch",
                    time: clock(&created),
                    pitch: true,
                },
            ))
        })?;
        for p in pitches {
            items.push(p?);
        }
        items.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.id.cmp(&a.1.id)));
        let stickies: Vec<WallItem> = items.into_iter().map(|(_, w)| w).collect();
        let mut st = conn.prepare(
            "SELECT day, count(*) FROM (
                 SELECT day FROM stickies WHERE archived_at IS NULL
                 UNION ALL SELECT pitch_day FROM scripts
                     WHERE pitch_day IS NOT NULL AND archived_at IS NULL
             ) WHERE day <> ?1 GROUP BY day ORDER BY day DESC LIMIT 90",
        )?;
        let earlier: Vec<(String, String, i64)> = st
            .query_map([&day], |r| {
                let d: String = r.get(0)?;
                Ok((time::fmt_day(&d), d, r.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok((stickies, earlier))
    })?;
    let count = stickies.len() as i64;
    render(&IdeasTpl {
        page: page.at("/ideas", "Ideas"),
        day_label: time::fmt_day(&day),
        is_today: day == today,
        count,
        pct: (count * 100 / DAILY_TARGET).min(100),
        stickies,
        earlier,
    })
}

struct Column {
    key: &'static str,
    label: &'static str,
    stickies: Vec<StickyView>,
}

#[derive(Template)]
#[template(path = "standup/board.html")]
struct BoardTpl {
    page: Page,
    columns: Vec<Column>,
}

async fn board_page(_: Owner, State(state): State<AppState>, page: Page) -> PageResult {
    let columns = state.db.with(|conn| -> rusqlite::Result<_> {
        let mut st = conn.prepare(&format!(
            "SELECT {COLS} FROM stickies WHERE col = ?1 AND archived_at IS NULL
             ORDER BY position, id"
        ))?;
        let mut cols = Vec::new();
        for key in ["observation", "joke", "tightened", "done"] {
            let stickies = st
                .query_map([key], Row::from_sql)?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(Row::view)
                .collect();
            cols.push(Column {
                key,
                label: col_label(key),
                stickies,
            });
        }
        Ok(cols)
    })?;
    render(&BoardTpl {
        page: page.at("/standup/board", "Board"),
        columns,
    })
}

#[derive(Template)]
#[template(path = "standup/modal.html")]
struct ModalTpl {
    id: i64,
    col_label: &'static str,
    date: String,
    text: String,
    words: usize,
    max: usize,
    plain: bool,
    tightened: bool,
}

async fn modal(_: Owner, State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let row = match state.db.with(|conn| load(conn, id)) {
        Ok(row) => row,
        Err(e) => return e.into_response(),
    };
    let tpl = ModalTpl {
        id,
        col_label: col_label(&row.col),
        date: time::fmt_day(&row.day),
        words: words(&row.text),
        max: col_max(&row.col),
        plain: row.col == "observation",
        tightened: row.col == "tightened",
        text: row.text,
    };
    match tpl.render() {
        Ok(html) => Html(html).into_response(),
        Err(e) => ApiError::internal(e).into_response(),
    }
}

// ------------------------------------------------------------------ API

#[derive(Deserialize)]
struct NewSticky {
    kind: String,
    text: String,
}

async fn create(
    _: Owner,
    State(state): State<AppState>,
    Json(b): Json<NewSticky>,
) -> ApiResult<Json<Value>> {
    if b.kind != "observation" && b.kind != "joke" {
        return Err(ApiError::invalid("Kind must be observation or joke."));
    }
    let text = b.text.trim().to_string();
    let max = if b.kind == "joke" {
        limits::JOKE
    } else {
        limits::OBSERVATION
    };
    limits::required("Idea", &text, max)?;
    state.db.with(|conn| {
        let now = time::now_utc();
        let pos: f64 = conn.query_row(
            "SELECT COALESCE(MAX(position), 0) + 1 FROM stickies WHERE col = ?1",
            [&b.kind],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at)
             VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?5)",
            params![b.kind, text, pos, time::today(), now],
        )?;
        let id = conn.last_insert_rowid();
        activity::log(conn, Kind::StickyAdded, Some(id))?;
        Ok(Json(load(conn, id)?.json()))
    })
}

#[derive(Deserialize)]
struct MoveBody {
    col: String,
    before_id: Option<i64>,
}

async fn move_sticky(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<MoveBody>,
) -> ApiResult<Json<Value>> {
    if !["observation", "joke", "tightened", "done"].contains(&b.col.as_str()) {
        return Err(ApiError::invalid("Unknown column."));
    }
    state.db.with(|conn| {
        let row = load(conn, id)?;
        let pos = match b.before_id {
            Some(before) => {
                let bpos: f64 = conn
                    .query_row(
                        "SELECT position FROM stickies
                         WHERE id = ?1 AND col = ?2 AND archived_at IS NULL AND id <> ?3",
                        params![before, b.col, id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| ApiError::invalid("That sticky is not in the column."))?;
                let prev: Option<f64> = conn.query_row(
                    "SELECT MAX(position) FROM stickies
                     WHERE col = ?1 AND archived_at IS NULL AND id <> ?2 AND position < ?3",
                    params![b.col, id, bpos],
                    |r| r.get(0),
                )?;
                match prev {
                    Some(p) => (p + bpos) / 2.0,
                    None => bpos - 1.0,
                }
            }
            None => conn.query_row(
                "SELECT COALESCE(MAX(position), 0) + 1 FROM stickies
                 WHERE col = ?1 AND archived_at IS NULL AND id <> ?2",
                params![b.col, id],
                |r| r.get(0),
            )?,
        };
        conn.execute(
            "UPDATE stickies SET col = ?1, position = ?2, updated_at = ?3 WHERE id = ?4",
            params![b.col, pos, time::now_utc(), id],
        )?;
        if b.col == "tightened" && row.col != "tightened" {
            activity::log(conn, Kind::JokeTightened, Some(id))?;
        }
        Ok(Json(json!({ "id": id, "col": b.col, "position": pos })))
    })
}

async fn archive(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| {
        load(conn, id)?;
        let now = time::now_utc();
        conn.execute(
            "UPDATE stickies SET archived_at = ?1, updated_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        Ok(Json(json!({ "id": id, "archived": true })))
    })
}

#[derive(Deserialize)]
struct TextBody {
    text: String,
}

async fn save_text(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<TextBody>,
) -> ApiResult<Json<Value>> {
    let text = b.text.trim().to_string();
    if text.is_empty() {
        return Err(ApiError::invalid("Text cannot be empty."));
    }
    state.db.with(|conn| {
        let row = load(conn, id)?;
        let len = text.chars().count();
        let max = col_max(&row.col);
        // A sticky moved back to Observation keeps its longer text, but may only shrink.
        let shrinking = row.col == "observation" && len <= row.text.chars().count();
        if len > limits::JOKE || (len > max && !shrinking) {
            return Err(ApiError::invalid(format!(
                "Text must be at most {max} characters."
            )));
        }
        let now = time::now_utc();
        conn.execute(
            "UPDATE stickies SET text = ?1, updated_at = ?2 WHERE id = ?3",
            params![text, now, id],
        )?;
        conn.execute(
            "INSERT INTO sticky_versions (sticky_id, day, text, word_count, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (sticky_id, day) DO UPDATE SET text = excluded.text,
               word_count = excluded.word_count",
            params![id, time::today(), text, words(&text) as i64, now],
        )?;
        Ok(Json(
            json!({ "id": id, "text": text, "words": words(&text) }),
        ))
    })
}
