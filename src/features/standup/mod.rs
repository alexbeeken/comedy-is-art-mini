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
use crate::core::paging::{self, Cursor, PageQuery, Place};
use crate::core::time;

const DAILY_TARGET: i64 = 100;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/ideas", get(ideas_page))
        .route("/standup/ideas", get(ideas_redirect))
        .route("/standup/board", get(board_page))
        .route("/standup/board/more", get(board_more))
        .route("/ideas/more", get(wall_more))
        .route("/ideas/earlier", get(earlier_more))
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
    wall_more: Option<String>,
    earlier: Vec<EarlierDay>,
    earlier_more: Option<String>,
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
    let (stickies, wall_more, count, earlier, earlier_more) =
        state.db.with(|conn| -> rusqlite::Result<_> {
            let (stickies, wall_more) = wall_page(conn, &day, None, WALL_PAGE)?;
            // The true total for "n of 100", not the number on this page.
            let count: i64 = conn.query_row(
                "SELECT (SELECT count(*) FROM stickies WHERE day = ?1 AND archived_at IS NULL)
                      + (SELECT count(*) FROM scripts WHERE pitch_day = ?1 AND archived_at IS NULL)",
                [&day],
                |r| r.get(0),
            )?;
            let (earlier, earlier_more) = earlier_page(conn, &day, None, EARLIER_PAGE)?;
            Ok((stickies, wall_more, count, earlier, earlier_more))
        })?;
    render(&IdeasTpl {
        page: page.at("/ideas", "Ideas"),
        day_label: time::fmt_day(&day),
        is_today: day == today,
        count,
        pct: (count * 100 / DAILY_TARGET).min(100),
        stickies,
        wall_more,
        earlier,
        earlier_more,
    })
}

/// One "Earlier walls" day: label (MM-DD-YY), day (YYYY-MM-DD), count.
type EarlierDay = (String, String, i64);

/// The wall: first page size and the most a client may ask for.
const WALL_PAGE: i64 = 100;
const WALL_MAX: i64 = 200;
/// "Earlier walls": days per page.
const EARLIER_PAGE: i64 = 30;
const EARLIER_MAX: i64 = 100;

/// One page of a day's wall, newest first: stand-up stickies made that day and sketch
/// cards pitched that day (whatever column they are in now). Keyset on
/// `(created_at, id, src)` with `src` 1 for stickies, 0 for pitches.
fn wall_page(
    conn: &Connection,
    day: &str,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<WallItem>, Option<String>)> {
    let (at, id, src) = match after {
        Some(c) => (c.key(0).to_string(), c.id, c.key(1).parse().unwrap_or(0)),
        None => ("~".to_string(), i64::MAX, 2),
    };
    let mut st = conn.prepare_cached(
        "SELECT src, id, text, created_at, kind FROM (
             SELECT 1 AS src, id, text, created_at, kind FROM stickies
              WHERE day = ?1 AND archived_at IS NULL
             UNION ALL
             SELECT 0, id, CASE WHEN col = 'ideas' THEN body ELSE title END, created_at, 'pitch'
               FROM scripts WHERE pitch_day = ?1 AND archived_at IS NULL)
         WHERE (created_at, id, src) < (?2, ?3, ?4)
         ORDER BY created_at DESC, id DESC, src DESC LIMIT ?5",
    )?;
    let mut rows = st
        .query_map(rusqlite::params![day, at, id, src, limit + 1], |r| {
            let src: i64 = r.get(0)?;
            let text: String = r.get(2)?;
            let created: String = r.get(3)?;
            let kind: String = r.get(4)?;
            let pitch = src == 0;
            Ok((
                (created.clone(), src),
                WallItem {
                    id: r.get(1)?,
                    text: if pitch {
                        crate::features::scripts::note_title(&text).to_string()
                    } else {
                        text
                    },
                    label: if pitch { "Pitch" } else { kind_label(&kind) },
                    variant: match kind.as_str() {
                        "pitch" => "pitch",
                        "joke" => "joke",
                        _ => "observation",
                    },
                    time: clock(&created),
                    pitch,
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = paging::trim(&mut rows, limit);
    let next = match rows.last() {
        Some(((at, src), w)) if more => Some(paging::more_url(
            "/ideas/more",
            &[("day", day)],
            &Cursor::of(&[at, &src.to_string()], w.id),
        )),
        _ => None,
    };
    Ok((rows.into_iter().map(|(_, w)| w).collect(), next))
}

/// One page of "Earlier walls": the most recent days before `before` (other than the day
/// on screen) with their true counts. Stickies and pitches are counted per day in two
/// indexed queries of `limit + 1` days each; the newest `limit + 1` days of the union are
/// all among them, so the merge is exact.
fn earlier_page(
    conn: &Connection,
    exclude: &str,
    before: Option<&str>,
    limit: i64,
) -> rusqlite::Result<(Vec<EarlierDay>, Option<String>)> {
    let before = before.unwrap_or("~");
    let mut days: std::collections::BTreeMap<String, i64> = Default::default();
    for sql in [
        "SELECT day, count(*) FROM stickies
          WHERE archived_at IS NULL AND day < ?1 AND day <> ?2
          GROUP BY day ORDER BY day DESC LIMIT ?3",
        "SELECT pitch_day, count(*) FROM scripts
          WHERE archived_at IS NULL AND pitch_day IS NOT NULL AND pitch_day < ?1 AND pitch_day <> ?2
          GROUP BY pitch_day ORDER BY pitch_day DESC LIMIT ?3",
    ] {
        let mut st = conn.prepare_cached(sql)?;
        for row in st.query_map(rusqlite::params![before, exclude, limit + 1], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (d, n) = row?;
            *days.entry(d).or_default() += n;
        }
    }
    let mut list: Vec<EarlierDay> = days
        .into_iter()
        .rev()
        .take(limit as usize + 1)
        .map(|(d, n)| (time::fmt_day(&d), d, n))
        .collect();
    let more = paging::trim(&mut list, limit);
    let next = match list.last() {
        Some((_, d, _)) if more => Some(paging::more_url(
            "/ideas/earlier",
            &[("day", exclude)],
            &Cursor::of(&[d], 0),
        )),
        _ => None,
    };
    Ok((list, next))
}

#[derive(Template)]
#[template(path = "standup/wall_more.html")]
struct WallMoreTpl {
    stickies: Vec<WallItem>,
    more: Option<String>,
}

#[derive(Template)]
#[template(path = "standup/earlier_more.html")]
struct EarlierMoreTpl {
    earlier: Vec<EarlierDay>,
    more: Option<String>,
}

#[derive(Deserialize)]
struct WallQuery {
    day: String,
}

fn wall_day(q: &WallQuery) -> ApiResult<&str> {
    time::parse_day(&q.day)
        .map(|_| q.day.as_str())
        .ok_or_else(|| ApiError::invalid("Day must be YYYY-MM-DD."))
}

/// `GET /ideas/more?day=…&after=…`: the next stickies of a wall (HTML).
async fn wall_more(
    _: Owner,
    State(state): State<AppState>,
    Query(q): Query<WallQuery>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    let day = wall_day(&q)?;
    let limit = p.limit(WALL_PAGE, WALL_MAX);
    let (stickies, more) = state
        .db
        .with(|conn| wall_page(conn, day, p.cursor().as_ref(), limit))?;
    Ok(Html(WallMoreTpl { stickies, more }.render()?).into_response())
}

/// `GET /ideas/earlier?day=…&after=…`: older "Earlier walls" day groups (HTML).
async fn earlier_more(
    _: Owner,
    State(state): State<AppState>,
    Query(q): Query<WallQuery>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    let day = wall_day(&q)?;
    let limit = p.limit(EARLIER_PAGE, EARLIER_MAX);
    let before = p.cursor().map(|c| c.key(0).to_string());
    let (earlier, more) = state
        .db
        .with(|conn| earlier_page(conn, day, before.as_deref(), limit))?;
    Ok(Html(EarlierMoreTpl { earlier, more }.render()?).into_response())
}

struct Column {
    key: &'static str,
    label: &'static str,
    stickies: Vec<StickyView>,
    /// Every live sticky in the column, loaded or not.
    total: i64,
    /// The ones not on this page (`data-unloaded`, so `CIA.board` keeps the count true).
    unloaded: i64,
    more: Option<String>,
}

#[derive(Template)]
#[template(path = "standup/board.html")]
struct BoardTpl {
    page: Page,
    columns: Vec<Column>,
}

/// Board columns: first page size and the most a client may ask for.
const COLUMN_PAGE: i64 = 30;
const COLUMN_MAX: i64 = 100;
const BOARD_COLS: [&str; 4] = ["observation", "joke", "tightened", "done"];

/// One page of a column (after `after`), as views, plus the next page's URL.
fn column_page(
    conn: &Connection,
    key: &str,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<StickyView>, Option<String>)> {
    let (rows, next) = paging::board_page(
        conn,
        &format!("SELECT {COLS}, position FROM stickies"),
        key,
        after,
        limit,
        |r| Ok((r.get(6)?, r.get(0)?, Row::from_sql(r)?)),
    )?;
    let more = next.map(|c| paging::more_url("/standup/board/more", &[("col", key)], &c));
    Ok((rows.into_iter().map(Row::view).collect(), more))
}

async fn board_page(_: Owner, State(state): State<AppState>, page: Page) -> PageResult {
    let columns = state.db.with(|conn| -> rusqlite::Result<_> {
        let mut cols = Vec::new();
        for key in BOARD_COLS {
            let (stickies, more) = column_page(conn, key, None, COLUMN_PAGE)?;
            let total: i64 = conn.query_row(
                "SELECT count(*) FROM stickies WHERE col = ?1 AND archived_at IS NULL",
                [key],
                |r| r.get(0),
            )?;
            cols.push(Column {
                key,
                label: col_label(key),
                unloaded: total - stickies.len() as i64,
                total,
                stickies,
                more,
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
#[template(path = "standup/board_more.html")]
struct ColumnMoreTpl {
    stickies: Vec<StickyView>,
    more: Option<String>,
}

#[derive(Deserialize)]
struct ColumnQuery {
    col: String,
}

/// `GET /standup/board/more?col=joke&after=…`: the next cards of one column (HTML).
async fn board_more(
    _: Owner,
    State(state): State<AppState>,
    Query(q): Query<ColumnQuery>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    let Some(key) = BOARD_COLS.into_iter().find(|c| *c == q.col) else {
        return Err(ApiError::invalid("Unknown column."));
    };
    let limit = p.limit(COLUMN_PAGE, COLUMN_MAX);
    let (stickies, more) = state
        .db
        .with(|conn| column_page(conn, key, p.cursor().as_ref(), limit))?;
    Ok(Html(ColumnMoreTpl { stickies, more }.render()?).into_response())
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

/// Where the card lands: before `before_id`; else right after `after_id`; else at the
/// top with `top`; else at the end (see `paging::Place`).
#[derive(Deserialize)]
struct MoveBody {
    col: String,
    before_id: Option<i64>,
    #[serde(default)]
    after_id: Option<i64>,
    #[serde(default)]
    top: bool,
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
        let place = Place::from_request(b.before_id, b.after_id, b.top);
        let pos = paging::board_position(conn, "stickies", &b.col, id, place)?
            .ok_or_else(|| ApiError::invalid("That sticky is not in the column."))?;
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
