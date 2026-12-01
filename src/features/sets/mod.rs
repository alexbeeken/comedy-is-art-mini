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
use crate::core::page::{render, Page};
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
}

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

fn joke_json(id: i64, text: &str, col: &str) -> Value {
    let w = words(text);
    json!({ "id": id, "text": text, "col": col, "words": w, "seconds": seconds(w) })
}

fn set_name(conn: &Connection, id: i64) -> ApiResult<String> {
    conn.query_row("SELECT name FROM sets WHERE id = ?1", [id], |r| r.get(0))
        .map_err(Into::into)
}

fn items(conn: &Connection, set_id: i64) -> rusqlite::Result<Vec<Value>> {
    let mut st = conn.prepare(&format!(
        "SELECT s.id, s.text, s.col FROM set_items i JOIN stickies s ON s.id = i.sticky_id
         WHERE i.set_id = ?1 AND {ELIGIBLE} ORDER BY i.position, s.id"
    ))?;
    let rows = st.query_map([set_id], |r| {
        Ok(joke_json(
            r.get(0)?,
            &r.get::<_, String>(1)?,
            &r.get::<_, String>(2)?,
        ))
    })?;
    rows.collect()
}

fn set_json(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<Value> {
    let items = items(conn, id)?;
    let total_words: i64 = items.iter().map(|i| i["words"].as_i64().unwrap_or(0)).sum();
    let total_seconds = seconds(total_words);
    Ok(json!({
        "id": id, "name": name, "items": items,
        "words": total_words, "seconds": total_seconds, "time": clock(total_seconds),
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
            "SELECT s.id, s.text, s.col,
                    (SELECT group_concat(set_id) FROM set_items WHERE sticky_id = s.id)
             FROM stickies s WHERE {ELIGIBLE} ORDER BY s.position, s.id"
        ))?;
        let jokes: Vec<Value> = st
            .query_map([], |r| {
                let mut j = joke_json(r.get(0)?, &r.get::<_, String>(1)?, &r.get::<_, String>(2)?);
                let in_sets: Option<String> = r.get(3)?;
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
