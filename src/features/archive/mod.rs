//! Archived stickies, pitches and scripts: dated lists, search, restore, delete forever.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::Local;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::page::{render, Page};
use crate::core::time;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/standup/archive", get(standup_archive))
        .route("/sketch/archive", get(sketch_archive))
        .route("/api/archive", get(list))
        .route("/api/archive/{kind}/{id}/restore", post(restore))
        .route("/api/archive/{kind}/{id}", delete(delete_forever))
}

#[derive(Serialize, Clone, Debug)]
pub struct Entry {
    pub id: i64,
    /// "sticky", "pitch" or "script".
    pub kind: &'static str,
    pub text: String,
    /// Where it returns to, e.g. "Jokes" or "First draft".
    pub place: String,
    pub archived_at: String,
    /// Local day it was archived (YYYY-MM-DD).
    pub day: String,
}

fn local_day(utc: &str) -> String {
    time::parse_utc(utc)
        .map(|t| t.with_timezone(&Local).format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| utc.chars().take(10).collect())
}

fn like(q: &str) -> String {
    let mut s = String::from("%");
    for c in q.trim().chars() {
        if matches!(c, '%' | '_' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('%');
    s
}

fn col_label(col: &str) -> &'static str {
    match col {
        "observation" => "Observations",
        "joke" => "Jokes",
        "tightened" => "Tightened",
        "done" => "Done",
        "ideas" => "Ideas",
        "legs" => "Has legs",
        "ready" => "Ready",
        _ => "",
    }
}

fn stage_label(stage: &str) -> &'static str {
    match stage {
        "first" => "First draft",
        "middle" => "Middle draft",
        "final" => "Final draft",
        _ => "",
    }
}

type Row = (i64, String, String, String);

fn fetch(conn: &Connection, sql: &str, pat: &str) -> rusqlite::Result<Vec<Row>> {
    let mut st = conn.prepare(sql)?;
    let rows = st.query_map([pat], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    rows.collect()
}

fn entries(conn: &Connection, sketch: bool, q: &str) -> rusqlite::Result<Vec<Entry>> {
    let pat = like(q);
    let mut out: Vec<Entry> = Vec::new();
    let mut add = |kind: &'static str, rows: Vec<Row>, label: fn(&str) -> &'static str| {
        for (id, text, place, at) in rows {
            out.push(Entry {
                id,
                kind,
                text,
                place: label(&place).to_string(),
                day: local_day(&at),
                archived_at: at,
            });
        }
    };
    if sketch {
        add(
            "pitch",
            fetch(
                conn,
                "SELECT id, text, col, archived_at FROM pitches
                 WHERE archived_at IS NOT NULL AND text LIKE ?1 ESCAPE '\\'",
                &pat,
            )?,
            col_label,
        );
        add(
            "script",
            fetch(
                conn,
                "SELECT id, title, stage, archived_at FROM scripts
                 WHERE archived_at IS NOT NULL AND title LIKE ?1 ESCAPE '\\'",
                &pat,
            )?,
            stage_label,
        );
    } else {
        add(
            "sticky",
            fetch(
                conn,
                "SELECT id, text, col, archived_at FROM stickies
                 WHERE archived_at IS NOT NULL AND text LIKE ?1 ESCAPE '\\'",
                &pat,
            )?,
            col_label,
        );
    }
    out.sort_by(|a, b| {
        b.archived_at
            .cmp(&a.archived_at)
            .then(b.kind.cmp(a.kind))
            .then(b.id.cmp(&a.id))
    });
    Ok(out)
}

// ------------------------------------------------------------------ pages

struct Group {
    day: String,
    label: String,
    count: usize,
    entries: Vec<Entry>,
}

#[derive(Template)]
#[template(path = "archive/index.html")]
struct IndexTpl {
    page: Page,
    heading: &'static str,
    noun: &'static str,
    kind: &'static str,
    groups: Vec<Group>,
}

fn group(list: Vec<Entry>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for e in list {
        match groups.last_mut() {
            Some(g) if g.day == e.day => {
                g.count += 1;
                g.entries.push(e);
            }
            _ => groups.push(Group {
                label: time::fmt_day(&e.day),
                day: e.day.clone(),
                count: 1,
                entries: vec![e],
            }),
        }
    }
    groups
}

fn archive_page(page: Page, state: &AppState, sketch: bool) -> PageResult {
    let list = state.db.with(|conn| entries(conn, sketch, ""))?;
    let route = if sketch {
        "/sketch/archive"
    } else {
        "/standup/archive"
    };
    render(&IndexTpl {
        page: page.at(route, "Archive"),
        heading: if sketch {
            "Archived pitches and scripts"
        } else {
            "Archived stickies"
        },
        noun: if sketch {
            "pitches and scripts"
        } else {
            "stickies"
        },
        kind: if sketch { "sketch" } else { "standup" },
        groups: group(list),
    })
}

async fn standup_archive(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    archive_page(page, &state, false)
}

async fn sketch_archive(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    archive_page(page, &state, true)
}

// ------------------------------------------------------------------ api

#[derive(Deserialize)]
struct ListQuery {
    /// "standup" (stickies, default) or "sketch" (pitches and scripts).
    #[serde(default)]
    kind: String,
    #[serde(default)]
    q: String,
}

async fn list(
    _: Owner,
    State(state): State<AppState>,
    Query(p): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let sketch = match p.kind.as_str() {
        "" | "standup" => false,
        "sketch" => true,
        _ => return Err(ApiError::bad_request("kind must be standup or sketch")),
    };
    let list = state.db.with(|conn| entries(conn, sketch, &p.q))?;
    let days: Vec<Value> = group(list)
        .into_iter()
        .map(|g| json!({ "day": g.day, "label": g.label, "count": g.count, "entries": g.entries }))
        .collect();
    Ok(Json(json!({ "groups": days })))
}

fn table(kind: &str) -> Result<&'static str, ApiError> {
    match kind {
        "sticky" => Ok("stickies"),
        "pitch" => Ok("pitches"),
        "script" => Ok("scripts"),
        _ => Err(ApiError::not_found()),
    }
}

async fn restore(
    _: Owner,
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let t = table(&kind)?;
    state.db.with(|conn| {
        let n = conn.execute(
            &format!(
                "UPDATE {t} SET archived_at = NULL, updated_at = ?1
                 WHERE id = ?2 AND archived_at IS NOT NULL"
            ),
            params![time::now_utc(), id],
        )?;
        if n == 0 {
            return Err(ApiError::not_found());
        }
        Ok(Json(json!({ "id": id, "restored": true })))
    })
}

async fn delete_forever(
    _: Owner,
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let t = table(&kind)?;
    state.db.with(|conn| {
        let n = conn.execute(
            &format!("DELETE FROM {t} WHERE id = ?1 AND archived_at IS NOT NULL"),
            [id],
        )?;
        if n == 0 {
            return Err(ApiError::not_found());
        }
        Ok(Json(json!({ "id": id, "deleted": true })))
    })
}
