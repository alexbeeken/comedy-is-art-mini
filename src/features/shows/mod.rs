//! Shows (running orders of sketches) and the tech view.

use std::collections::{BTreeMap, HashSet};

use askama::Template;
use axum::extract::{Path, State};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::auth::{access, GuestKind, Owner, Viewer};
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::fountain::{self, RenderOpts};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::time;
use crate::features::scripts::col_label;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/shows", get(sketch_shows))
        .route("/sketch/shows/{id}/tech", get(sketch_shows_id_tech))
        .route("/g/shows/{id}/tech", get(g_shows_id_tech))
        .route("/api/shows", post(create))
        .route("/api/shows/{id}", patch(edit).delete(remove))
        .route("/api/shows/{id}/scripts", post(add_script))
        .route("/api/shows/{id}/scripts/{script_id}", delete(remove_script))
        .route("/api/shows/{id}/reorder", post(reorder))
        .route("/api/shows/{id}/versions", get(get_api_shows_id_versions))
}

struct ShowScript {
    id: i64,
    title: String,
    col: String,
    body: String,
    version: i64,
}

impl ShowScript {
    fn not_ready(&self) -> bool {
        self.col != "ready"
    }
}

/// Unarchived scripts of a show in running order. A script that is a note again (Ideas)
/// keeps its place in the show but is left out until it returns to Legs.
fn show_scripts(conn: &Connection, show_id: i64) -> rusqlite::Result<Vec<ShowScript>> {
    let mut st = conn.prepare(
        "SELECT s.id, s.title, s.col, s.body, s.version
         FROM show_scripts ss JOIN scripts s ON s.id = ss.script_id
         WHERE ss.show_id = ?1 AND s.archived_at IS NULL AND s.col <> 'ideas'
         ORDER BY ss.position, s.id",
    )?;
    let rows = st.query_map([show_id], |r| {
        Ok(ShowScript {
            id: r.get(0)?,
            title: r.get(1)?,
            col: r.get(2)?,
            body: r.get(3)?,
            version: r.get(4)?,
        })
    })?;
    rows.collect()
}

fn show_exists(conn: &Connection, id: i64) -> ApiResult<()> {
    let n: i64 = conn.query_row("SELECT count(*) FROM shows WHERE id = ?1", [id], |r| {
        r.get(0)
    })?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(())
}

// ------------------------------------------------------------------ shows page

struct Line {
    id: i64,
    n: usize,
    title: String,
    stage: &'static str,
    /// Moved back out of Ready: guests still get its last Ready text.
    not_ready: bool,
    pages: usize,
}

struct ShowView {
    id: i64,
    name: String,
    day: String,
    day_text: String,
    lines: Vec<Line>,
    total: usize,
    options: Vec<(i64, String)>,
}

#[derive(Template)]
#[template(path = "shows/index.html")]
struct IndexTpl {
    page: Page,
    shows: Vec<ShowView>,
    unplaced: i64,
    max: usize,
}

async fn sketch_shows(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    let (shows, unplaced) = state
        .db
        .with(|conn| -> rusqlite::Result<(Vec<ShowView>, i64)> {
            let all: Vec<(i64, String, Option<String>)> = {
                let mut st = conn.prepare(
                    "SELECT id, name, show_day FROM shows ORDER BY show_day IS NULL, show_day, id",
                )?;
                let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            let scripts: Vec<(i64, String)> = {
                let mut st = conn.prepare(
                    "SELECT id, title FROM scripts WHERE archived_at IS NULL AND col <> 'ideas'
                     ORDER BY title, id",
                )?;
                let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            let mut shows = Vec::new();
            for (id, name, day) in all {
                let list = show_scripts(conn, id)?;
                let in_show: HashSet<i64> = list.iter().map(|s| s.id).collect();
                let lines: Vec<Line> = list
                    .iter()
                    .enumerate()
                    .map(|(i, s)| Line {
                        id: s.id,
                        n: i + 1,
                        title: s.title.clone(),
                        stage: col_label(&s.col),
                        not_ready: s.not_ready(),
                        pages: fountain::page_count(&fountain::parse(&s.body)),
                    })
                    .collect();
                let total = lines.iter().map(|l| l.pages).sum();
                let day = day.unwrap_or_default();
                shows.push(ShowView {
                    id,
                    name,
                    day_text: if day.is_empty() {
                        String::new()
                    } else {
                        time::fmt_day(&day)
                    },
                    day,
                    lines,
                    total,
                    options: scripts
                        .iter()
                        .filter(|(sid, _)| !in_show.contains(sid))
                        .cloned()
                        .collect(),
                });
            }
            let unplaced = conn.query_row(
                "SELECT count(*) FROM scripts s WHERE s.archived_at IS NULL AND s.col <> 'ideas'
                 AND NOT EXISTS (SELECT 1 FROM show_scripts ss WHERE ss.script_id = s.id)",
                [],
                |r| r.get(0),
            )?;
            Ok((shows, unplaced))
        })?;
    render(&IndexTpl {
        page: page.at("/sketch/shows", "Shows"),
        shows,
        unplaced,
        max: limits::NAME,
    })
}

// ------------------------------------------------------------------ API

#[derive(Deserialize)]
struct ShowBody {
    name: String,
    show_day: Option<String>,
}

fn clean(body: &ShowBody) -> Result<(String, Option<String>), ApiError> {
    let name = body.name.trim().to_string();
    limits::required("Name", &name, limits::NAME)?;
    let day = body
        .show_day
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty());
    if let Some(d) = day {
        if time::parse_day(d).is_none() {
            return Err(ApiError::invalid("Date must look like 2026-12-31."));
        }
    }
    Ok((name, day.map(str::to_string)))
}

async fn create(
    _: Owner,
    State(state): State<AppState>,
    Json(body): Json<ShowBody>,
) -> ApiResult<Json<Value>> {
    let (name, day) = clean(&body)?;
    let id = state.db.with(|conn| -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO shows (name, show_day, created_at) VALUES (?1, ?2, ?3)",
            (&name, &day, time::now_utc()),
        )?;
        Ok(conn.last_insert_rowid())
    })?;
    Ok(Json(json!({ "id": id, "name": name, "show_day": day })))
}

async fn edit(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<ShowBody>,
) -> ApiResult<Json<Value>> {
    let (name, day) = clean(&body)?;
    state.db.with(|conn| -> ApiResult<()> {
        let n = conn.execute(
            "UPDATE shows SET name = ?1, show_day = ?2 WHERE id = ?3",
            (&name, &day, id),
        )?;
        if n == 0 {
            return Err(ApiError::not_found());
        }
        Ok(())
    })?;
    Ok(Json(json!({ "id": id, "name": name, "show_day": day })))
}

async fn remove(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| -> ApiResult<()> {
        if conn.execute("DELETE FROM shows WHERE id = ?1", [id])? == 0 {
            return Err(ApiError::not_found());
        }
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct AddBody {
    script_id: i64,
}

async fn add_script(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<AddBody>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| -> ApiResult<()> {
        show_exists(conn, id)?;
        let col: Option<String> = conn
            .query_row(
                "SELECT col FROM scripts WHERE id = ?1 AND archived_at IS NULL",
                [body.script_id],
                |r| r.get(0),
            )
            .optional()?;
        match col.as_deref() {
            None => return Err(ApiError::not_found()),
            Some("ideas") => {
                return Err(ApiError::invalid(
                    "Only scripts go in a show. Move the idea to Legs first.",
                ))
            }
            Some(_) => {}
        }
        let dup: i64 = conn.query_row(
            "SELECT count(*) FROM show_scripts WHERE show_id = ?1 AND script_id = ?2",
            (id, body.script_id),
            |r| r.get(0),
        )?;
        if dup > 0 {
            return Err(ApiError::conflict("That script is already in this show."));
        }
        conn.execute(
            "INSERT INTO show_scripts (show_id, script_id, position)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(position), 0) + 1 FROM show_scripts WHERE show_id = ?1))",
            (id, body.script_id),
        )?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

async fn remove_script(
    _: Owner,
    State(state): State<AppState>,
    Path((id, script_id)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| -> ApiResult<()> {
        let n = conn.execute(
            "DELETE FROM show_scripts WHERE show_id = ?1 AND script_id = ?2",
            (id, script_id),
        )?;
        if n == 0 {
            return Err(ApiError::not_found());
        }
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct ReorderBody {
    script_ids: Vec<i64>,
}

async fn reorder(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<ReorderBody>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| -> ApiResult<()> {
        show_exists(conn, id)?;
        let mut st = conn.prepare("SELECT script_id FROM show_scripts WHERE show_id = ?1")?;
        let have: HashSet<i64> = st
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let want: HashSet<i64> = body.script_ids.iter().copied().collect();
        if have != want || want.len() != body.script_ids.len() {
            return Err(ApiError::invalid(
                "The order must list each script in the show once.",
            ));
        }
        for (i, sid) in body.script_ids.iter().enumerate() {
            conn.execute(
                "UPDATE show_scripts SET position = ?1 WHERE show_id = ?2 AND script_id = ?3",
                (i as f64, id, sid),
            )?;
        }
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

// ------------------------------------------------------------------ tech view

/// Owner, or a tech guest whose code is live and tied to this show.
fn check_tech(conn: &Connection, who: &Viewer, show_id: i64) -> ApiResult<()> {
    if let Viewer::Guest(g) = who {
        if g.kind != GuestKind::Tech {
            return Err(ApiError::forbidden());
        }
    }
    if !access::can_read_show(conn, who, show_id)? {
        return Err(ApiError::forbidden());
    }
    show_exists(conn, show_id)
}

/// The show's scripts this viewer may see, in running order. Guests get each script's
/// last Ready text (the live one while it is Ready).
fn tech_scripts(
    conn: &Connection,
    who: &Viewer,
    show_id: i64,
) -> rusqlite::Result<Vec<ShowScript>> {
    let mut list = show_scripts(conn, show_id)?;
    if let Viewer::Guest(g) = who {
        let ok: HashSet<i64> = access::scripts_for_guest(conn, g)?.into_iter().collect();
        list.retain(|s| ok.contains(&s.id));
        for s in list.iter_mut() {
            if let Some(t) = access::ready_text(conn, s.id)? {
                s.title = t.title;
                s.body = t.body;
                s.version = t.version;
                s.col = "ready".to_string();
            }
        }
    }
    Ok(list)
}

struct TechPage {
    html: String,
    cues: String,
}

struct Sketch {
    id: i64,
    title: String,
    /// Owner only: the script left Ready (guests see its last Ready text).
    not_ready: bool,
    version: i64,
    pages: Vec<TechPage>,
}

#[derive(Template)]
#[template(path = "shows/tech.html")]
struct TechTpl {
    page: Page,
    show_id: i64,
    show_name: String,
    owner: bool,
    sketches: Vec<Sketch>,
}

fn tech_page(page: Page, who: Viewer, state: &AppState, show_id: i64) -> PageResult {
    let (name, sketches) = state.db.with(|conn| -> ApiResult<(String, Vec<Sketch>)> {
        check_tech(conn, &who, show_id)?;
        let name: String =
            conn.query_row("SELECT name FROM shows WHERE id = ?1", [show_id], |r| {
                r.get(0)
            })?;
        let sketches = tech_scripts(conn, &who, show_id)?
            .into_iter()
            .map(|s| {
                let mut pages = fountain::paginate(&fountain::parse(&s.body));
                if pages.is_empty() {
                    pages.push(fountain::Page::default());
                }
                Sketch {
                    id: s.id,
                    not_ready: s.not_ready(),
                    title: s.title,
                    version: s.version,
                    pages: pages
                        .iter()
                        .map(|p| TechPage {
                            html: fountain::render_html(&p.elements, RenderOpts { cues: true }),
                            cues: p
                                .elements
                                .iter()
                                .filter(|e| e.kind == fountain::ElementKind::Cue)
                                .map(|e| format!("Cue {}: {}", e.cue_number.unwrap_or(0), e.text))
                                .collect::<Vec<_>>()
                                .join(" · "),
                        })
                        .collect(),
                }
            })
            .collect();
        Ok((name, sketches))
    })?;
    render(&TechTpl {
        page: page.at("", "Tech view"),
        show_id,
        show_name: name,
        owner: matches!(who, Viewer::Owner),
        sketches,
    })
}

async fn sketch_shows_id_tech(
    _: Owner,
    page: Page,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> PageResult {
    tech_page(page, Viewer::Owner, &state, id)
}

async fn g_shows_id_tech(
    who: Viewer,
    page: Page,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> PageResult {
    tech_page(page, who, &state, id)
}

async fn get_api_shows_id_versions(
    who: Viewer,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let map = state.db.with(|conn| -> ApiResult<BTreeMap<String, i64>> {
        check_tech(conn, &who, id)?;
        Ok(tech_scripts(conn, &who, id)?
            .into_iter()
            .map(|s| (s.id.to_string(), s.version))
            .collect())
    })?;
    Ok(Json(json!(map)))
}
