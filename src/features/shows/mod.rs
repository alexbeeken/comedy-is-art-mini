//! Shows (running orders of sketches) and the tech view.

use std::collections::{BTreeMap, HashSet};

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::auth::{access, GuestKind, Owner, Viewer};
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::fountain::{self, Form, RenderOpts};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::paging::{self, Cursor, PageQuery};
use crate::core::time;
use crate::features::scripts::col_label;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/shows", get(sketch_shows))
        .route("/sketch/shows/more", get(shows_more))
        .route("/api/shows/{id}/candidates", get(candidates))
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
    form: Form,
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
        "SELECT s.id, s.title, s.col, s.body, s.version, s.is_bit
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
            form: Form::of(r.get(5)?),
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
    /// More scripts could be added than a menu should list: a search box instead.
    search: bool,
}

#[derive(Template)]
#[template(path = "shows/index.html")]
struct IndexTpl {
    page: Page,
    shows: Vec<ShowView>,
    unplaced: i64,
    max: usize,
    more: Option<String>,
}

#[derive(Template)]
#[template(path = "shows/more.html")]
struct MoreTpl {
    shows: Vec<ShowView>,
    max: usize,
    more: Option<String>,
}

/// Shows per page (issue #85), and the most a client may ask for.
const SHOWS_PAGE: i64 = 30;
const SHOWS_MAX: i64 = 100;
/// Scripts the "Add a script" menu lists; with more candidates it becomes a search.
const MENU: i64 = 30;
/// Scripts a show may hold (adding more is refused), so its running order is bounded.
const MAX_SHOW_SCRIPTS: i64 = 100;

/// The running orders of several shows at once (`show_id` -> lines), without script
/// bodies: a script's page count is the stored one, and its body is read only while none
/// is stored.
fn running_orders(
    conn: &Connection,
    show_ids: &[i64],
) -> rusqlite::Result<std::collections::HashMap<i64, Vec<Line>>> {
    let mut out: std::collections::HashMap<i64, Vec<Line>> = std::collections::HashMap::new();
    if show_ids.is_empty() {
        return Ok(out);
    }
    let marks = vec!["?"; show_ids.len()].join(",");
    let mut st = conn.prepare(&format!(
        "SELECT ss.show_id, s.id, s.title, s.col, s.is_bit, s.pages,
                CASE WHEN s.pages IS NULL THEN s.body END
         FROM show_scripts ss JOIN scripts s ON s.id = ss.script_id
         WHERE ss.show_id IN ({marks}) AND s.archived_at IS NULL AND s.col <> 'ideas'
         ORDER BY ss.show_id, ss.position, s.id"
    ))?;
    let mut rows = st.query(rusqlite::params_from_iter(show_ids))?;
    while let Some(r) = rows.next()? {
        let list = out.entry(r.get(0)?).or_default();
        let col: String = r.get(3)?;
        let body: Option<String> = r.get(6)?;
        list.push(Line {
            id: r.get(1)?,
            n: list.len() + 1,
            title: r.get(2)?,
            stage: col_label(&col),
            not_ready: col != "ready",
            pages: Form::pages_or_count(r.get(5)?, r.get(4)?, body.as_deref()),
        });
    }
    Ok(out)
}

/// Shows in date order (undated last), keyset on `(show_day IS NULL, show_day, id)`.
fn load_shows(
    conn: &Connection,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<ShowView>, Option<String>)> {
    let (undated, day, after_id) = match after {
        Some(c) => (c.key(0).parse().unwrap_or(0), c.key(1).to_string(), c.id),
        None => (-1, String::new(), i64::MIN),
    };
    let mut all: Vec<(i64, String, Option<String>)> = {
        let mut st = conn.prepare_cached(
            "SELECT id, name, show_day FROM shows
              WHERE (show_day IS NULL, ifnull(show_day, ''), id) > (?1, ?2, ?3)
              ORDER BY show_day IS NULL, show_day, id LIMIT ?4",
        )?;
        let rows = st.query_map(rusqlite::params![undated, day, after_id, limit + 1], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let more = paging::trim(&mut all, limit);
    let next = match all.last() {
        Some((id, _, d)) if more => Some(paging::more_url(
            "/sketch/shows/more",
            &[],
            &Cursor::of(
                &[
                    if d.is_none() { "1" } else { "0" },
                    d.as_deref().unwrap_or(""),
                ],
                *id,
            ),
        )),
        _ => None,
    };
    // One query for every running order on the page, and one for the "Add a script" menu:
    // the first MENU + 1 + (the longest running order) candidates by title, so each show can
    // drop its own members and still have MENU + 1 left.
    let ids: Vec<i64> = all.iter().map(|(id, _, _)| *id).collect();
    let mut orders = running_orders(conn, &ids)?;
    let longest = orders.values().map(Vec::len).max().unwrap_or(0) as i64;
    let candidates: Vec<(i64, String)> = if all.is_empty() {
        Vec::new()
    } else {
        conn.prepare_cached(
            "SELECT id, title FROM scripts WHERE archived_at IS NULL AND col <> 'ideas'
             ORDER BY title, id LIMIT ?1",
        )?
        .query_map([MENU + 1 + longest], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?
    };
    let mut shows = Vec::new();
    {
        for (id, name, day) in all {
            let lines = orders.remove(&id).unwrap_or_default();
            let members: HashSet<i64> = lines.iter().map(|l| l.id).collect();
            let mut options: Vec<(i64, String)> = candidates
                .iter()
                .filter(|(sid, _)| !members.contains(sid))
                .take(MENU as usize + 1)
                .cloned()
                .collect();
            let search = paging::trim(&mut options, MENU);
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
                options: if search { Vec::new() } else { options },
                search,
            });
        }
    }
    Ok((shows, next))
}

async fn sketch_shows(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    let (shows, more, unplaced) = state.db.with(|conn| -> rusqlite::Result<_> {
        let (shows, more) = load_shows(conn, None, SHOWS_PAGE)?;
        let unplaced = conn.query_row(
            "SELECT count(*) FROM scripts s WHERE s.archived_at IS NULL AND s.col <> 'ideas'
             AND NOT EXISTS (SELECT 1 FROM show_scripts ss WHERE ss.script_id = s.id)",
            [],
            |r| r.get(0),
        )?;
        Ok((shows, more, unplaced))
    })?;
    render(&IndexTpl {
        page: page.at("/sketch/shows", "Shows"),
        shows,
        unplaced,
        max: limits::NAME,
        more,
    })
}

/// `GET /sketch/shows/more?after=…`: the next shows (HTML).
async fn shows_more(
    _: Owner,
    State(state): State<AppState>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    let limit = p.limit(SHOWS_PAGE, SHOWS_MAX);
    let (shows, more) = state
        .db
        .with(|conn| load_shows(conn, p.cursor().as_ref(), limit))?;
    let tpl = MoreTpl {
        shows,
        max: limits::NAME,
        more,
    };
    Ok(Html(tpl.render()?).into_response())
}

#[derive(Deserialize)]
struct CandidateQuery {
    #[serde(default)]
    q: String,
}

/// `GET /api/shows/{id}/candidates?q=…&after=…`: scripts that could join the show,
/// by title, 30 at a time: `{ items: [{id, title, stage}], next }`.
async fn candidates(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(c): Query<CandidateQuery>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Json<Value>> {
    let limit = p.limit(MENU, SHOWS_MAX);
    let (title, after_id) = p
        .cursor()
        .map_or((String::new(), i64::MIN), |c| (c.key(0).to_string(), c.id));
    let pat = format!(
        "%{}%",
        c.q.trim()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    state.db.with(|conn| {
        show_exists(conn, id)?;
        let mut st = conn.prepare_cached(
            "SELECT id, title, col FROM scripts s WHERE archived_at IS NULL AND col <> 'ideas'
               AND NOT EXISTS (SELECT 1 FROM show_scripts ss WHERE ss.show_id = ?1 AND ss.script_id = s.id)
               AND title LIKE ?2 ESCAPE '\\' AND (title, id) > (?3, ?4)
             ORDER BY title, id LIMIT ?5",
        )?;
        let mut rows: Vec<(i64, String, String)> = st
            .query_map(rusqlite::params![id, pat, title, after_id, limit + 1], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let more = paging::trim(&mut rows, limit);
        let next = match rows.last() {
            Some((sid, t, _)) if more => Some(paging::more_url(
                &format!("/api/shows/{id}/candidates"),
                &[("q", &c.q)],
                &Cursor::of(&[t], *sid),
            )),
            _ => None,
        };
        let items: Vec<Value> = rows
            .into_iter()
            .map(|(sid, t, col)| json!({ "id": sid, "title": t, "stage": col_label(&col) }))
            .collect();
        Ok(Json(json!({ "items": items, "next": next })))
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
        let n: i64 = conn.query_row(
            "SELECT count(*) FROM show_scripts WHERE show_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        if n >= MAX_SHOW_SCRIPTS {
            return Err(ApiError::invalid(format!(
                "A show can hold at most {MAX_SHOW_SCRIPTS} scripts."
            )));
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
                s.form = Form::of(t.is_bit);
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
    /// A bit: its pages are drawn as regular text.
    bit: bool,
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
                let mut pages = fountain::paginate(&s.form.parse(&s.body));
                if pages.is_empty() {
                    pages.push(fountain::Page::default());
                }
                Sketch {
                    id: s.id,
                    not_ready: s.not_ready(),
                    title: s.title,
                    version: s.version,
                    bit: s.form.is_bit(),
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

/// `script id -> version` for the scripts of a show this viewer may see, without reading
/// any text. Same rule as `tech_scripts`: a guest gets the version of the Ready text (the
/// live one while Ready, else the snapshot's), or the live one when there is neither.
fn tech_versions(
    conn: &Connection,
    who: &Viewer,
    show_id: i64,
) -> rusqlite::Result<BTreeMap<String, i64>> {
    let guest = matches!(who, Viewer::Guest(_));
    let mut st = conn.prepare(
        "SELECT s.id,
                CASE WHEN ?2 AND s.col <> 'ready' AND n.id IS NOT NULL THEN n.version
                     ELSE s.version END
         FROM show_scripts ss JOIN scripts s ON s.id = ss.script_id
              LEFT JOIN script_snapshots n ON n.id = s.ready_snapshot_id
         WHERE ss.show_id = ?1 AND s.archived_at IS NULL AND s.col <> 'ideas'",
    )?;
    let mut rows: Vec<(i64, i64)> = st
        .query_map(rusqlite::params![show_id, guest], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    if let Viewer::Guest(g) = who {
        let ok: HashSet<i64> = access::scripts_for_guest(conn, g)?.into_iter().collect();
        rows.retain(|(id, _)| ok.contains(id));
    }
    Ok(rows
        .into_iter()
        .map(|(id, v)| (id.to_string(), v))
        .collect())
}

async fn get_api_shows_id_versions(
    who: Viewer,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let map = state.db.with(|conn| -> ApiResult<BTreeMap<String, i64>> {
        check_tech(conn, &who, id)?;
        Ok(tech_versions(conn, &who, id)?)
    })?;
    Ok(Json(json!(map)))
}
