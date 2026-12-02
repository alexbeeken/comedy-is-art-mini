//! Stand-up sets: ordered tightened jokes with a running time (SPEC section 7, "later").

use askama::Template;
use axum::extract::{Path, State};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::limits;
use crate::core::page::{asset, render, Page};
use crate::core::theme::ActiveTheme;
use crate::core::time;

/// Speaking pace used for every time estimate.
const WPM: i64 = 150;

/// A joke can join a set only while it is unarchived and tightened or done.
const ELIGIBLE: &str = "s.archived_at IS NULL AND s.col IN ('tightened', 'done')";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/standup/sets", get(sets_page))
        .route("/api/sets", get(list).post(create))
        .route("/api/sets/{id}", put(rename).delete(remove))
        .route("/api/sets/{id}/items", post(add_item))
        .route("/api/sets/{id}/items/{sticky_id}", delete(remove_item))
        .route("/api/sets/{id}/order", put(reorder))
        .route("/api/sets/{id}/slot", put(set_slot))
        .route("/api/sets/stickies/{id}/shorthand", put(set_shorthand))
        .route("/standup/sets/{id}/stage", get(stage_page))
}

/// Longest shorthand, in characters.
const SHORTHAND: usize = 40;
const SLOT_MIN: i64 = 30;
const SLOT_MAX: i64 = 14400;

#[derive(Template)]
#[template(path = "sets/sets.html")]
struct SetsTpl {
    page: Page,
}

async fn sets_page(_: Owner, page: Page) -> PageResult {
    render(&SetsTpl {
        page: page.at("/standup/sets", "Sets"),
    })
}

// ------------------------------------------------------------------ helpers

fn words(text: &str) -> i64 {
    text.split_whitespace().count() as i64
}

fn seconds(words: i64) -> i64 {
    (words * 60 + WPM / 2) / WPM
}

fn clock(secs: i64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The first three words of a joke: what shows when it has no shorthand.
fn fallback(text: &str) -> String {
    text.split_whitespace()
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
}

fn joke_json(id: i64, text: &str, col: &str, shorthand: Option<String>) -> Value {
    let w = words(text);
    json!({
        "id": id, "text": text, "col": col, "words": w, "seconds": seconds(w),
        "shorthand": shorthand.unwrap_or_default(), "fallback": fallback(text),
    })
}

fn set_name(conn: &Connection, id: i64) -> ApiResult<String> {
    conn.query_row("SELECT name FROM sets WHERE id = ?1", [id], |r| r.get(0))
        .map_err(Into::into)
}

fn items(conn: &Connection, set_id: i64) -> rusqlite::Result<Vec<Value>> {
    let mut st = conn.prepare(&format!(
        "SELECT s.id, s.text, s.col, s.shorthand FROM set_items i JOIN stickies s ON s.id = i.sticky_id
         WHERE i.set_id = ?1 AND {ELIGIBLE} ORDER BY i.position, s.id"
    ))?;
    let rows = st.query_map([set_id], |r| {
        Ok(joke_json(
            r.get(0)?,
            &r.get::<_, String>(1)?,
            &r.get::<_, String>(2)?,
            r.get(3)?,
        ))
    })?;
    rows.collect()
}

fn set_json(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<Value> {
    let slot: Option<i64> =
        conn.query_row("SELECT slot_seconds FROM sets WHERE id = ?1", [id], |r| {
            r.get(0)
        })?;
    let items = items(conn, id)?;
    let total_words: i64 = items.iter().map(|i| i["words"].as_i64().unwrap_or(0)).sum();
    let total_seconds = seconds(total_words);
    Ok(json!({
        "id": id, "name": name, "items": items,
        "words": total_words, "seconds": total_seconds, "time": clock(total_seconds),
        "slot_seconds": slot, "slot": slot.map(clock),
    }))
}

fn name_of(raw: &str) -> ApiResult<String> {
    let name = raw.trim().to_string();
    limits::required("Name", &name, limits::NAME)?;
    Ok(name)
}

fn exists(conn: &Connection, sql: &str, p: impl rusqlite::Params) -> bool {
    conn.query_row(sql, p, |_| Ok(())).is_ok()
}

// ------------------------------------------------------------------ API

/// Every set with its jokes, every eligible joke (with the sets it is in) and the backlog.
async fn list(_: Owner, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state.db.with(|conn| {
        let mut st = conn.prepare("SELECT id, name FROM sets ORDER BY created_at, id")?;
        let rows: Vec<(i64, String)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let sets = rows
            .iter()
            .map(|(id, name)| set_json(conn, *id, name))
            .collect::<Result<Vec<_>, _>>()?;

        let mut st = conn.prepare(&format!(
            "SELECT s.id, s.text, s.col, s.shorthand,
                    (SELECT group_concat(set_id) FROM set_items WHERE sticky_id = s.id)
             FROM stickies s WHERE {ELIGIBLE} ORDER BY s.position, s.id"
        ))?;
        let jokes: Vec<Value> = st
            .query_map([], |r| {
                let mut j = joke_json(
                    r.get(0)?,
                    &r.get::<_, String>(1)?,
                    &r.get::<_, String>(2)?,
                    r.get(3)?,
                );
                let in_sets: Option<String> = r.get(4)?;
                let ids: Vec<i64> = in_sets
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(|s| s.parse().ok())
                    .collect();
                j["sets"] = json!(ids);
                Ok(j)
            })?
            .collect::<Result<_, _>>()?;
        let backlog: Vec<&Value> = jokes
            .iter()
            .filter(|j| j["sets"].as_array().is_some_and(|a| a.is_empty()))
            .collect();
        Ok(Json(
            json!({ "sets": sets, "jokes": jokes, "backlog": backlog }),
        ))
    })
}

#[derive(Deserialize)]
struct NameBody {
    name: String,
}

async fn create(
    _: Owner,
    State(state): State<AppState>,
    Json(b): Json<NameBody>,
) -> ApiResult<Json<Value>> {
    let name = name_of(&b.name)?;
    state.db.with(|conn| {
        conn.execute(
            "INSERT INTO sets (name, created_at) VALUES (?1, ?2)",
            params![name, time::now_utc()],
        )?;
        Ok(Json(set_json(conn, conn.last_insert_rowid(), &name)?))
    })
}

async fn rename(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<NameBody>,
) -> ApiResult<Json<Value>> {
    let name = name_of(&b.name)?;
    state.db.with(|conn| {
        set_name(conn, id)?;
        conn.execute("UPDATE sets SET name = ?1 WHERE id = ?2", params![name, id])?;
        Ok(Json(set_json(conn, id, &name)?))
    })
}

async fn remove(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| {
        set_name(conn, id)?;
        conn.execute("DELETE FROM sets WHERE id = ?1", [id])?;
        Ok(Json(json!({ "id": id, "deleted": true })))
    })
}

#[derive(Deserialize)]
struct AddBody {
    sticky_id: i64,
}

async fn add_item(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<AddBody>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| {
        let name = set_name(conn, id)?;
        if !exists(conn, "SELECT 1 FROM stickies WHERE id = ?1", [b.sticky_id]) {
            return Err(ApiError::not_found());
        }
        let eligible = format!("SELECT 1 FROM stickies s WHERE s.id = ?1 AND {ELIGIBLE}");
        if !exists(conn, &eligible, [b.sticky_id]) {
            return Err(ApiError::invalid(
                "Only tightened or done jokes that are not archived can join a set.",
            ));
        }
        if exists(
            conn,
            "SELECT 1 FROM set_items WHERE set_id = ?1 AND sticky_id = ?2",
            params![id, b.sticky_id],
        ) {
            return Err(ApiError::conflict("That joke is already in the set."));
        }
        conn.execute(
            "INSERT INTO set_items (set_id, sticky_id, position)
             SELECT ?1, ?2, COALESCE(MAX(position), 0) + 1 FROM set_items WHERE set_id = ?1",
            params![id, b.sticky_id],
        )?;
        Ok(Json(set_json(conn, id, &name)?))
    })
}

async fn remove_item(
    _: Owner,
    State(state): State<AppState>,
    Path((id, sticky_id)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| {
        let name = set_name(conn, id)?;
        let n = conn.execute(
            "DELETE FROM set_items WHERE set_id = ?1 AND sticky_id = ?2",
            params![id, sticky_id],
        )?;
        if n == 0 {
            return Err(ApiError::not_found());
        }
        Ok(Json(set_json(conn, id, &name)?))
    })
}

#[derive(Deserialize)]
struct OrderBody {
    ids: Vec<i64>,
}

/// Sets the order of a set's jokes. `ids` must list exactly the jokes now in the set.
async fn reorder(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<OrderBody>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| {
        let name = set_name(conn, id)?;
        let mut st = conn.prepare("SELECT sticky_id FROM set_items WHERE set_id = ?1")?;
        let mut have: Vec<i64> = st
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut want = b.ids.clone();
        have.sort_unstable();
        want.sort_unstable();
        if have != want {
            return Err(ApiError::invalid(
                "The order must list each joke in the set once.",
            ));
        }
        for (i, sticky_id) in b.ids.iter().enumerate() {
            conn.execute(
                "UPDATE set_items SET position = ?1 WHERE set_id = ?2 AND sticky_id = ?3",
                params![(i + 1) as f64, id, sticky_id],
            )?;
        }
        Ok(Json(set_json(conn, id, &name)?))
    })
}

// ------------------------------------------------------------------ shorthand and slot

#[derive(Deserialize)]
struct ShorthandBody {
    shorthand: String,
}

/// Sets a joke's shorthand. Blank clears it. It belongs to the joke, so every set shows it.
async fn set_shorthand(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<ShorthandBody>,
) -> ApiResult<Json<Value>> {
    let text = b.shorthand.trim().to_string();
    limits::max_len("Shorthand", &text, SHORTHAND)?;
    state.db.with(|conn| {
        let joke: String = conn
            .query_row("SELECT text FROM stickies WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .map_err(|_| ApiError::not_found())?;
        let value = (!text.is_empty()).then_some(&text);
        conn.execute(
            "UPDATE stickies SET shorthand = ?1 WHERE id = ?2",
            params![value, id],
        )?;
        Ok(Json(
            json!({ "id": id, "shorthand": text, "fallback": fallback(&joke) }),
        ))
    })
}

#[derive(Deserialize)]
struct SlotBody {
    seconds: Option<i64>,
}

/// Sets or clears (`null`) a set's slot length in seconds.
async fn set_slot(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<SlotBody>,
) -> ApiResult<Json<Value>> {
    if let Some(s) = b.seconds {
        if !(SLOT_MIN..=SLOT_MAX).contains(&s) {
            return Err(ApiError::invalid(
                "The slot must be between 0:30 and 240 minutes.",
            ));
        }
    }
    state.db.with(|conn| {
        let name = set_name(conn, id)?;
        conn.execute(
            "UPDATE sets SET slot_seconds = ?1 WHERE id = ?2",
            params![b.seconds, id],
        )?;
        Ok(Json(set_json(conn, id, &name)?))
    })
}

// ------------------------------------------------------------------ stage view

#[derive(Template)]
#[template(path = "sets/stage.html")]
struct StageTpl {
    name: String,
    data: String,
    css: String,
    js: String,
    icon: String,
    /// The active theme; `pinned_css` then fixes the stage look's tokens.
    theme: ActiveTheme,
    pinned_css: String,
}

/// Standalone, always-dark stage page. Everything the page needs is embedded in it.
async fn stage_page(_: Owner, State(state): State<AppState>, Path(id): Path<i64>) -> PageResult {
    let (name, slot, jokes) = state.db.with(|conn| -> ApiResult<_> {
        let (name, slot): (String, Option<i64>) = conn
            .query_row(
                "SELECT name, slot_seconds FROM sets WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| ApiError::not_found())?;
        Ok((name, slot, items(conn, id)?))
    })?;
    let list: Vec<&str> = jokes
        .iter()
        .map(|j| {
            let own = j["shorthand"].as_str().unwrap_or("");
            if own.is_empty() {
                j["fallback"].as_str().unwrap_or("")
            } else {
                own
            }
        })
        .collect();
    let data = json!({ "id": id, "name": name, "slot": slot, "jokes": list })
        .to_string()
        .replace('<', "\\u003c");
    render(&StageTpl {
        name,
        data,
        css: asset("css/sets.stage.css"),
        js: asset("js/sets.stage.js"),
        icon: asset("favicon.svg"),
        theme: state.theme.get(),
        pinned_css: asset("pinned/stage.css"),
    })
}
