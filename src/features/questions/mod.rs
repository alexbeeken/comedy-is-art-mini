//! Inspiration: daily questions (the page, the answer log, promoting answers, the question
//! list) and the Random words mode.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use chrono::Local;
use rand::RngExt;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::activity::{self, Kind};
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::time;

const SEED: &str = include_str!("../../../seeds/questions.txt");
const WORDS: &str = include_str!("../../../seeds/words.txt");
/// Remembers the last inspiration mode ("questions" or "words").
pub const MODE_COOKIE: &str = "cia_inspiration";
/// Answers per day that complete the daily task.
const DAILY_TARGET: i64 = 3;

/// Runs once at startup after migrations: inserts any seed line not already present.
pub fn startup(state: &AppState) {
    state.db.with(|conn| {
        if let Err(e) = seed(conn) {
            eprintln!("could not seed questions: {e}");
        }
    });
}

fn seed(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare(
            "INSERT OR IGNORE INTO questions (text, builtin, created_at) VALUES (?1, 1, ?2)",
        )?;
        let now = time::now_utc();
        for line in SEED.lines().map(str::trim).filter(|l| !l.is_empty()) {
            stmt.execute((line, &now))?;
        }
    }
    tx.commit()
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/inspiration", get(inspiration_index))
        .route("/inspiration/questions", get(questions_page))
        .route("/inspiration/questions/manage", get(manage_page))
        .route("/inspiration/words", get(words_page))
        .route("/api/inspiration/words", get(words_api))
        .route(
            "/questions",
            get(|_: Owner| async { Redirect::to("/inspiration/questions") }),
        )
        .route(
            "/questions/manage",
            get(|_: Owner| async { Redirect::to("/inspiration/questions/manage") }),
        )
        .route("/api/questions", post(add_question))
        .route("/api/questions/next", get(next_question))
        .route("/api/questions/answers", post(save_answer))
        .route("/api/questions/answers/{id}/promote", post(promote_answer))
        .route("/api/questions/{id}/retire", post(retire_question))
        .route("/api/questions/{id}/restore", post(restore_question))
}

// ------------------------------------------------------------------ picking

#[derive(Serialize, Clone, Debug)]
pub struct Question {
    pub id: i64,
    pub text: String,
}

fn setting(conn: &Connection, key: &str) -> String {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .unwrap_or_default()
}

fn set_setting(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (key, value),
    )?;
    Ok(())
}

/// A random active question, optionally not `exclude`, optionally only ones not answered
/// in the current cycle.
fn candidate(
    conn: &Connection,
    exclude: Option<i64>,
    in_cycle: bool,
) -> rusqlite::Result<Option<Question>> {
    let start = setting(conn, "question_cycle_started_at");
    let base: i64 = setting(conn, "question_cycle_answer_id")
        .parse()
        .unwrap_or(0);
    conn.query_row(
        "SELECT q.id, q.text FROM questions q
         WHERE q.retired_at IS NULL
           AND q.id IS NOT ?1
           AND (?2 = 0 OR NOT EXISTS (
                 SELECT 1 FROM answers a
                 WHERE a.question_id = q.id AND a.id > ?3 AND a.created_at >= ?4))
         ORDER BY random() LIMIT 1",
        (exclude, in_cycle, base, start),
        |r| {
            Ok(Question {
                id: r.get(0)?,
                text: r.get(1)?,
            })
        },
    )
    .optional()
}

/// Picks the next question. Random among active questions not answered this cycle; when
/// none remain the cycle restarts. Never returns `exclude` unless it is the only choice.
fn pick(conn: &Connection, exclude: Option<i64>) -> rusqlite::Result<Option<Question>> {
    if let Some(q) = candidate(conn, exclude, true)? {
        return Ok(Some(q));
    }
    if candidate(conn, None, true)?.is_some() {
        // Only the excluded question is left in this cycle: offer another without
        // restarting the cycle.
        if let Some(q) = candidate(conn, exclude, false)? {
            return Ok(Some(q));
        }
        return candidate(conn, None, true);
    }
    // Every active question has been answered: start a new cycle.
    let max_id: i64 =
        conn.query_row("SELECT COALESCE(MAX(id), 0) FROM answers", [], |r| r.get(0))?;
    set_setting(conn, "question_cycle_started_at", &time::now_utc())?;
    set_setting(conn, "question_cycle_answer_id", &max_id.to_string())?;
    if let Some(q) = candidate(conn, exclude, true)? {
        return Ok(Some(q));
    }
    candidate(conn, None, true)
}

fn answered_today(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT count(*) FROM answers WHERE day = ?1",
        [time::today()],
        |r| r.get(0),
    )
}

#[derive(Deserialize)]
struct NextQuery {
    exclude: Option<i64>,
}

async fn next_question(
    _: Owner,
    State(state): State<AppState>,
    Query(q): Query<NextQuery>,
) -> ApiResult<Json<Value>> {
    let next = state.db.with(|conn| pick(conn, q.exclude))?;
    Ok(Json(json!({ "question": next })))
}

// ------------------------------------------------------------------ answers

#[derive(Deserialize)]
struct SaveBody {
    question_id: i64,
    text: String,
    save: String,
}

#[derive(Deserialize)]
struct PromoteBody {
    to: String,
}

fn clean_answer(text: &str) -> ApiResult<String> {
    let text = text.trim();
    limits::required("Answer", text, limits::ANSWER)?;
    Ok(text.to_string())
}

/// Creates the sticky or pitch for an answer and links it. Caller holds the transaction.
fn promote(conn: &Connection, answer_id: i64, text: &str, to: &str) -> ApiResult<()> {
    let now = time::now_utc();
    let day = time::today();
    if to == "observation" {
        conn.execute(
            "INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at, source_answer_id)
             VALUES ('observation', 'observation', ?1,
                     (SELECT COALESCE(MAX(position), 0) + 1 FROM stickies WHERE col = 'observation'),
                     ?2, ?3, ?3, ?4)",
            (text, &day, &now, answer_id),
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "UPDATE answers SET promoted_to = 'observation', sticky_id = ?1 WHERE id = ?2",
            (id, answer_id),
        )?;
        activity::log(conn, Kind::StickyAdded, Some(id))?;
    } else {
        conn.execute(
            "INSERT INTO pitches (text, col, position, day, created_at, updated_at, source_answer_id)
             VALUES (?1, 'ideas',
                     (SELECT COALESCE(MAX(position), 0) + 1 FROM pitches WHERE col = 'ideas'),
                     ?2, ?3, ?3, ?4)",
            (text, &day, &now, answer_id),
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "UPDATE answers SET promoted_to = 'idea', pitch_id = ?1 WHERE id = ?2",
            (id, answer_id),
        )?;
        activity::log(conn, Kind::PitchAdded, Some(id))?;
    }
    Ok(())
}

fn parse_target(to: &str) -> Option<&'static str> {
    match to {
        "observation" => Some("observation"),
        "idea" => Some("idea"),
        _ => None,
    }
}

async fn save_answer(
    _: Owner,
    State(state): State<AppState>,
    Json(body): Json<SaveBody>,
) -> ApiResult<Json<Value>> {
    let text = clean_answer(&body.text)?;
    let target = if body.save == "log" {
        None
    } else {
        Some(
            parse_target(&body.save)
                .ok_or_else(|| ApiError::invalid("Save must be observation, idea or log."))?,
        )
    };
    let out = state.db.with(|conn| -> ApiResult<Value> {
        let tx = conn.transaction()?;
        let question: String = tx.query_row(
            "SELECT text FROM questions WHERE id = ?1",
            [body.question_id],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO answers (question_id, question_text, text, day, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                body.question_id,
                &question,
                &text,
                time::today(),
                time::now_utc(),
            ),
        )?;
        let id = tx.last_insert_rowid();
        activity::log(&tx, Kind::AnswerSaved, Some(id))?;
        if let Some(to) = target {
            promote(&tx, id, &text, to)?;
        }
        tx.commit()?;
        let next = pick(conn, Some(body.question_id))?;
        Ok(json!({
            "id": id,
            "promoted_to": target,
            "answered_today": answered_today(conn)?,
            "question": next,
        }))
    })?;
    Ok(Json(out))
}

async fn promote_answer(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<PromoteBody>,
) -> ApiResult<Json<Value>> {
    let to =
        parse_target(&body.to).ok_or_else(|| ApiError::invalid("Choose observation or idea."))?;
    state.db.with(|conn| -> ApiResult<()> {
        let tx = conn.transaction()?;
        let (text, done): (String, Option<String>) = tx.query_row(
            "SELECT text, promoted_to FROM answers WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if done.is_some() {
            return Err(ApiError::conflict("This answer was already saved."));
        }
        promote(&tx, id, &text, to)?;
        tx.commit()?;
        Ok(())
    })?;
    Ok(Json(json!({ "id": id, "promoted_to": to })))
}

// ------------------------------------------------------------------ question list

#[derive(Deserialize)]
struct AddBody {
    text: String,
}

async fn add_question(
    _: Owner,
    State(state): State<AppState>,
    Json(body): Json<AddBody>,
) -> ApiResult<Json<Value>> {
    let text = body.text.trim().to_string();
    limits::required("Question", &text, limits::QUESTION)?;
    let id = state.db.with(|conn| -> ApiResult<i64> {
        let n = conn.execute(
            "INSERT OR IGNORE INTO questions (text, builtin, created_at) VALUES (?1, 0, ?2)",
            (&text, time::now_utc()),
        )?;
        if n == 0 {
            return Err(ApiError::conflict("That question is already on the list."));
        }
        Ok(conn.last_insert_rowid())
    })?;
    Ok(Json(json!({ "id": id, "text": text })))
}

fn set_retired(state: &AppState, id: i64, retired: bool) -> ApiResult<Json<Value>> {
    let n = state.db.with(|conn| {
        conn.execute(
            "UPDATE questions SET retired_at = ?1 WHERE id = ?2",
            (retired.then(time::now_utc), id),
        )
    })?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(Json(json!({ "id": id, "retired": retired })))
}

async fn retire_question(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    set_retired(&state, id, true)
}

async fn restore_question(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    set_retired(&state, id, false)
}

// ------------------------------------------------------------------ pages

struct Entry {
    id: i64,
    time: String,
    question: String,
    text: String,
    /// "log", "obs" or "idea".
    kind: &'static str,
    tag: &'static str,
}

struct Group {
    day: String,
    label: String,
    count: usize,
    entries: Vec<Entry>,
}

#[derive(Template)]
#[template(path = "questions/index.html")]
struct IndexTpl {
    page: Page,
    mode: &'static str,
    question: Option<Question>,
    answered: i64,
    target: i64,
    groups: Vec<Group>,
}

fn local_time(utc: &str) -> String {
    time::parse_utc(utc)
        .map(|t| t.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

fn load_groups(conn: &Connection) -> rusqlite::Result<Vec<Group>> {
    let mut stmt = conn.prepare(
        "SELECT id, day, created_at, question_text, text, promoted_to FROM answers
         ORDER BY day DESC, id DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        let promoted: Option<String> = r.get(5)?;
        let (kind, tag) = match promoted.as_deref() {
            Some("observation") => ("obs", "Observation"),
            Some("idea") => ("idea", "Sketch idea"),
            _ => ("log", "Logged"),
        };
        let created: String = r.get(2)?;
        Ok((
            r.get::<_, String>(1)?,
            Entry {
                id: r.get(0)?,
                time: local_time(&created),
                question: r.get(3)?,
                text: r.get(4)?,
                kind,
                tag,
            },
        ))
    })?;
    let mut groups: Vec<Group> = Vec::new();
    for row in rows {
        let (day, entry) = row?;
        match groups.last_mut() {
            Some(g) if g.day == day => {
                g.entries.push(entry);
                g.count += 1;
            }
            _ => groups.push(Group {
                label: time::fmt_day(&day),
                day,
                count: 1,
                entries: vec![entry],
            }),
        }
    }
    Ok(groups)
}

/// Sets the mode cookie on a page response.
fn remember(mode: &str, res: PageResult) -> Response {
    let cookie = format!("{MODE_COOKIE}={mode}; Path=/; Max-Age=157680000; SameSite=Lax");
    ([(header::SET_COOKIE, cookie)], res.into_response()).into_response()
}

async fn inspiration_index(_: Owner, jar: CookieJar) -> Redirect {
    match jar.get(MODE_COOKIE).map(|c| c.value()) {
        Some("words") => Redirect::to("/inspiration/words"),
        _ => Redirect::to("/inspiration/questions"),
    }
}

// ------------------------------------------------------------------ random words

fn words() -> Vec<&'static str> {
    WORDS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect()
}

/// Two different random words, neither of them in `not`.
fn pick_words(not: &[&str]) -> Option<[&'static str; 2]> {
    let mut pool = words();
    pool.retain(|w| !not.contains(w));
    if pool.len() < 2 {
        return None;
    }
    let mut rng = rand::rng();
    let a = rng.random_range(0..pool.len());
    let mut b = rng.random_range(0..pool.len() - 1);
    if b >= a {
        b += 1;
    }
    Some([pool[a], pool[b]])
}

#[derive(Deserialize)]
struct WordsQuery {
    not: Option<String>,
}

async fn words_api(_: Owner, Query(q): Query<WordsQuery>) -> ApiResult<Json<Value>> {
    let not: Vec<&str> = q
        .not
        .as_deref()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect();
    let pair = pick_words(&not).ok_or_else(ApiError::not_found)?;
    Ok(Json(json!({ "words": pair })))
}

#[derive(Template)]
#[template(path = "questions/words.html")]
struct WordsTpl {
    page: Page,
    mode: &'static str,
    a: &'static str,
    b: &'static str,
}

async fn words_page(_: Owner, page: Page) -> Response {
    let [a, b] = pick_words(&[]).unwrap_or(["", ""]);
    remember(
        "words",
        render(&WordsTpl {
            page: page.at("/inspiration", "Random words"),
            mode: "words",
            a,
            b,
        }),
    )
}

async fn questions_page(_: Owner, page: Page, State(state): State<AppState>) -> Response {
    remember("questions", questions_render(page, state))
}

fn questions_render(page: Page, state: AppState) -> PageResult {
    let (question, answered, groups) = state.db.with(|conn| -> rusqlite::Result<_> {
        Ok((pick(conn, None)?, answered_today(conn)?, load_groups(conn)?))
    })?;
    render(&IndexTpl {
        page: page.at("/inspiration", "Questions"),
        mode: "questions",
        question,
        answered,
        target: DAILY_TARGET,
        groups,
    })
}

struct ManageRow {
    id: i64,
    text: String,
    builtin: bool,
    retired: bool,
}

#[derive(Template)]
#[template(path = "questions/manage.html")]
struct ManageTpl {
    page: Page,
    mode: &'static str,
    rows: Vec<ManageRow>,
    active: usize,
}

async fn manage_page(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    let rows = state.db.with(|conn| -> rusqlite::Result<Vec<ManageRow>> {
        let mut stmt = conn.prepare(
            "SELECT id, text, builtin, retired_at IS NOT NULL FROM questions
             ORDER BY builtin ASC, id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ManageRow {
                id: r.get(0)?,
                text: r.get(1)?,
                builtin: r.get(2)?,
                retired: r.get(3)?,
            })
        })?;
        rows.collect()
    })?;
    let active = rows.iter().filter(|r| !r.retired).count();
    render(&ManageTpl {
        page: page.at("/inspiration", "Manage questions"),
        mode: "questions",
        rows,
        active,
    })
}
