//! Guest codes (create, list, revoke, remove) and the guest home and read view.
//!
//! Guest access to scripts always goes through `core::auth::access`. A script a guest
//! may not open is a 404, the same as one that does not exist.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Redirect};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::auth::{self, access, GuestCtx, GuestKind, Owner, SessionScope, Viewer};
use crate::core::error::{ApiError, ApiResult, PageError, PageResult};
use crate::core::fountain::{self, Form, RenderOpts};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::paging::{self, Cursor, PageQuery};
use crate::core::time;
use crate::features::scripts::col_label;

const TECH_CAST_DAYS: i64 = 30;
const COWRITER_DAYS: i64 = 1;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/guests", get(sketch_guests))
        .route("/sketch/guests/codes", get(codes_more))
        .route("/sketch/guests/scripts", get(scripts_more))
        .route("/api/guests", post(create))
        .route("/api/guests/{id}/revoke", post(revoke))
        .route("/api/guests/{id}", delete(remove))
        .route("/g", get(g))
        .route("/g/scripts/{id}", get(g_scripts_id))
}

// ---------------------------------------------------------------- snapshots

/// A frozen copy of a script that a cowriter code serves.
pub struct Snapshot {
    pub id: i64,
    pub version: i64,
    pub title: String,
    pub body: String,
    pub day: String,
    /// The text was a bit when the copy was taken.
    pub is_bit: bool,
}

/// The snapshot of `script_id` at its current version, created if it does not exist yet.
/// It keeps the form (script or bit) the text has now.
pub fn snapshot_script(conn: &Connection, script_id: i64) -> rusqlite::Result<i64> {
    let (version, title, body, is_bit): (i64, String, String, bool) = conn.query_row(
        "SELECT version, title, body, is_bit FROM scripts WHERE id = ?1",
        [script_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO script_snapshots (script_id, version, title, body, created_at, is_bit)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        (script_id, version, title, body, time::now_utc(), is_bit),
    )?;
    conn.query_row(
        "SELECT id FROM script_snapshots WHERE script_id = ?1 AND version = ?2",
        (script_id, version),
        |r| r.get(0),
    )
}

/// What this code serves for a script, or `None` for a code with no snapshot of it
/// (codes made before snapshots existed).
pub fn code_snapshot(
    conn: &Connection,
    code_id: i64,
    script_id: i64,
) -> rusqlite::Result<Option<Snapshot>> {
    conn.query_row(
        "SELECT n.id, n.version, n.title, n.body, n.created_at, n.is_bit
         FROM guest_code_snapshots g JOIN script_snapshots n ON n.id = g.snapshot_id
         WHERE g.guest_code_id = ?1 AND g.script_id = ?2",
        (code_id, script_id),
        |r| {
            Ok(Snapshot {
                id: r.get(0)?,
                version: r.get(1)?,
                title: r.get(2)?,
                body: r.get(3)?,
                day: day_of(&r.get::<_, String>(4)?),
                is_bit: r.get(5)?,
            })
        },
    )
    .optional()
}

/// Deletes snapshots that no guest code, no comment and no script's last Ready text refers to.
pub fn drop_orphan_snapshots(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM script_snapshots
         WHERE id NOT IN (SELECT snapshot_id FROM guest_code_snapshots)
           AND id NOT IN (SELECT snapshot_id FROM comments WHERE snapshot_id IS NOT NULL)
           AND id NOT IN (SELECT ready_snapshot_id FROM scripts WHERE ready_snapshot_id IS NOT NULL)",
        [],
    )?;
    Ok(())
}

/// "12-01-26" from a stored UTC timestamp.
pub fn day_of(utc: &str) -> String {
    time::fmt_day(utc.get(..10).unwrap_or(utc))
}

// ---------------------------------------------------------------- owner page

struct ShowOpt {
    id: i64,
    name: String,
    scripts: Vec<CastScript>,
}

struct CastScript {
    id: i64,
    title: String,
    parts: Vec<String>,
}

struct ScriptOpt {
    id: i64,
    title: String,
    stage: &'static str,
}

struct CodeRow {
    id: i64,
    kind: &'static str,
    scope: String,
    detail: String,
    live: bool,
}

#[derive(Template)]
#[template(path = "guests/index.html")]
struct IndexTpl {
    page: Page,
    shows: Vec<ShowOpt>,
    scripts: Vec<ScriptOpt>,
    scripts_more: Option<String>,
    codes: Vec<CodeRow>,
    codes_more: Option<String>,
    label_max: usize,
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "tech" => "Tech person",
        "cowriter" => "Cowriter",
        _ => "Cast",
    }
}

/// `MAUD` -> `Maud` for display only; the stored part keeps its exact value.
fn nice(part: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    for c in part.chars() {
        if start {
            out.extend(c.to_uppercase());
        } else {
            out.extend(c.to_lowercase());
        }
        start = c == ' ';
    }
    out
}

fn join_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [rest @ .., last] => format!("{} and {}", rest.join(", "), last),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

type PageData = (
    Vec<ShowOpt>,
    (Vec<ScriptOpt>, Option<String>),
    (Vec<CodeRow>, Option<String>),
);

/// Guest codes and cowriter scripts per page (issue #85), and the most a client may ask for.
const PAGE: i64 = 30;
const MAX: i64 = 100;
/// Shows offered for a tech or cast code: the most recent ones.
const SHOW_CHOICES: i64 = 100;

fn load_shows(conn: &Connection) -> rusqlite::Result<Vec<ShowOpt>> {
    let mut shows = Vec::new();
    let mut st = conn.prepare(&format!(
        "SELECT id, name FROM shows ORDER BY id DESC LIMIT {SHOW_CHOICES}"
    ))?;
    let rows: Vec<(i64, String)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut sc = conn.prepare(
        "SELECT s.id, s.title, s.body, s.is_bit FROM show_scripts ss JOIN scripts s ON s.id = ss.script_id
         WHERE ss.show_id = ?1 AND s.archived_at IS NULL ORDER BY ss.position, s.id",
    )?;
    for (id, name) in rows {
        let scripts = sc
            .query_map([id], |r| {
                let body: String = r.get(2)?;
                Ok(CastScript {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    parts: Form::of(r.get(3)?).parts(&body),
                })
            })?
            .collect::<Result<_, _>>()?;
        shows.push(ShowOpt { id, name, scripts });
    }
    Ok(shows)
}

/// Scripts a cowriter code can pick, most recently changed first.
fn load_scripts(
    conn: &Connection,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<ScriptOpt>, Option<String>)> {
    let (at, id) = after.map_or(("~".to_string(), i64::MAX), |c| {
        (c.key(0).to_string(), c.id)
    });
    let mut st = conn.prepare_cached(
        "SELECT id, title, col, updated_at FROM scripts WHERE archived_at IS NULL AND col <> 'ideas'
           AND (updated_at, id) < (?1, ?2)
         ORDER BY updated_at DESC, id DESC LIMIT ?3",
    )?;
    let mut v: Vec<(String, ScriptOpt)> = st
        .query_map(rusqlite::params![at, id, limit + 1], |r| {
            let col: String = r.get(2)?;
            Ok((
                r.get(3)?,
                ScriptOpt {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    stage: col_label(&col),
                },
            ))
        })?
        .collect::<Result<_, _>>()?;
    let more = paging::trim(&mut v, limit);
    let next = match v.last() {
        Some((at, s)) if more => Some(paging::more_url(
            "/sketch/guests/scripts",
            &[],
            &Cursor::of(&[at], s.id),
        )),
        _ => None,
    };
    Ok((v.into_iter().map(|(_, s)| s).collect(), next))
}

struct CodeRecord {
    id: i64,
    kind: String,
    label: Option<String>,
    expires: String,
    revoked: Option<String>,
    last_used: Option<String>,
    show: Option<String>,
    sessions: usize,
}

/// Guest codes, newest first, a page at a time.
fn load_codes(
    conn: &Connection,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<CodeRow>, Option<String>)> {
    let now = time::now_utc();
    let today = time::fmt_day(&time::today());
    let mut st = conn.prepare_cached(
        "SELECT g.id, g.kind, g.label, g.expires_at, g.revoked_at, g.last_used_at, sh.name,
                (SELECT count(*) FROM comment_sessions c WHERE c.guest_code_id = g.id)
         FROM guest_codes g LEFT JOIN shows sh ON sh.id = g.show_id
         WHERE g.id < ?1 ORDER BY g.id DESC LIMIT ?2",
    )?;
    let mut records: Vec<CodeRecord> = st
        .query_map(
            rusqlite::params![after.map_or(i64::MAX, |c| c.id), limit + 1],
            |r| {
                Ok(CodeRecord {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    label: r.get(2)?,
                    expires: r.get(3)?,
                    revoked: r.get(4)?,
                    last_used: r.get(5)?,
                    show: r.get(6)?,
                    sessions: r.get::<_, i64>(7)? as usize,
                })
            },
        )?
        .collect::<Result<_, _>>()?;
    let more = paging::trim(&mut records, limit);
    let next = match records.last() {
        Some(c) if more => Some(paging::more_url(
            "/sketch/guests/codes",
            &[],
            &Cursor::of(&[], c.id),
        )),
        _ => None,
    };

    let mut codes = Vec::new();
    for c in records {
        let live = c.revoked.is_none() && c.expires > now;
        let mut detail: Vec<String> = Vec::new();
        let scope;
        if c.kind == "cowriter" {
            let mut t = conn.prepare(
                "SELECT s.title FROM guest_code_scripts gs JOIN scripts s ON s.id = gs.script_id
                 WHERE gs.guest_code_id = ?1 ORDER BY s.id",
            )?;
            let titles: Vec<String> = t
                .query_map([c.id], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            scope = plural(titles.len(), "script", "scripts");
            if !titles.is_empty() {
                detail.push(titles.join(", "));
            }
        } else {
            let mut s = c.show.clone().unwrap_or_else(|| "Deleted show".to_string());
            if let Some(l) = c.label.as_deref().filter(|l| !l.is_empty()) {
                s = format!("{s} · {l}");
            }
            scope = s;
            if c.kind == "cast" {
                let mut t = conn.prepare(
                    "SELECT DISTINCT part FROM guest_code_scripts
                     WHERE guest_code_id = ?1 AND part IS NOT NULL ORDER BY part",
                )?;
                let parts: Vec<String> = t
                    .query_map([c.id], |r| r.get::<_, String>(0).map(|p| nice(&p)))?
                    .collect::<Result<_, _>>()?;
                if !parts.is_empty() {
                    detail.push(format!("Plays {}", join_and(&parts)));
                }
            }
            detail.push("Ready scripts only".to_string());
        }
        if let Some(r) = &c.revoked {
            detail.push(format!("Revoked {}", day_of(r)));
        } else if live {
            detail.push(format!("expires {}", day_of(&c.expires)));
        } else {
            detail.push(format!("Expired {}", day_of(&c.expires)));
        }
        detail.push(match &c.last_used {
            Some(u) if day_of(u) == today => "last used today".to_string(),
            Some(u) => format!("last used {}", day_of(u)),
            None => "not used yet".to_string(),
        });
        if c.kind == "cowriter" || c.sessions > 0 {
            detail.push(format!(
                "{} received",
                plural(c.sessions, "comment session", "comment sessions")
            ));
        }
        codes.push(CodeRow {
            id: c.id,
            kind: kind_label(&c.kind),
            scope,
            detail: detail.join(" · "),
            live,
        });
    }
    Ok((codes, next))
}

fn load_page(conn: &Connection) -> rusqlite::Result<PageData> {
    Ok((
        load_shows(conn)?,
        load_scripts(conn, None, PAGE)?,
        load_codes(conn, None, PAGE)?,
    ))
}

async fn sketch_guests(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    let (shows, (scripts, scripts_more), (codes, codes_more)) =
        state.db.with(|conn| load_page(conn))?;
    render(&IndexTpl {
        page: page.at("/sketch/guests", "Guest codes"),
        shows,
        scripts,
        scripts_more,
        codes,
        codes_more,
        label_max: limits::LABEL,
    })
}

#[derive(Template)]
#[template(path = "guests/codes_more.html")]
struct CodesMoreTpl {
    codes: Vec<CodeRow>,
    more: Option<String>,
}

#[derive(Template)]
#[template(path = "guests/scripts_more.html")]
struct ScriptsMoreTpl {
    scripts: Vec<ScriptOpt>,
    more: Option<String>,
}

/// `GET /sketch/guests/codes?after=…`: older guest codes (HTML).
async fn codes_more(
    _: Owner,
    State(state): State<AppState>,
    Query(p): Query<PageQuery>,
) -> ApiResult<axum::response::Response> {
    let limit = p.limit(PAGE, MAX);
    let (codes, more) = state
        .db
        .with(|conn| load_codes(conn, p.cursor().as_ref(), limit))?;
    Ok(Html(CodesMoreTpl { codes, more }.render()?).into_response())
}

/// `GET /sketch/guests/scripts?after=…`: more scripts for the cowriter picker (HTML).
async fn scripts_more(
    _: Owner,
    State(state): State<AppState>,
    Query(p): Query<PageQuery>,
) -> ApiResult<axum::response::Response> {
    let limit = p.limit(PAGE, MAX);
    let (scripts, more) = state
        .db
        .with(|conn| load_scripts(conn, p.cursor().as_ref(), limit))?;
    Ok(Html(ScriptsMoreTpl { scripts, more }.render()?).into_response())
}

// ---------------------------------------------------------------- create

#[derive(Deserialize)]
struct PartPick {
    script_id: i64,
    part: Option<String>,
}

#[derive(Deserialize)]
struct CreateBody {
    kind: String,
    show_id: Option<i64>,
    #[serde(default)]
    script_ids: Vec<i64>,
    label: Option<String>,
    #[serde(default)]
    parts: Vec<PartPick>,
}

async fn create(
    _: Owner,
    State(state): State<AppState>,
    Json(body): Json<CreateBody>,
) -> ApiResult<Json<Value>> {
    let kind = GuestKind::parse(&body.kind)
        .ok_or_else(|| ApiError::invalid("Choose tech person, cowriter or cast."))?;
    let label = body
        .label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string);
    if let Some(l) = &label {
        limits::max_len("Who it is for", l, limits::LABEL)?;
    }
    let days = if kind == GuestKind::Cowriter {
        COWRITER_DAYS
    } else {
        TECH_CAST_DAYS
    };
    let expires_at = time::fmt_utc(Utc::now() + Duration::days(days));
    let code = auth::new_token("cg_", 40);
    let hash = auth::hash_token(&code);

    let id = state.db.with(|conn| -> ApiResult<i64> {
        let tx = conn.transaction()?;
        let mut show_id = None;
        let mut picks: Vec<(i64, Option<String>)> = Vec::new();
        match kind {
            GuestKind::Tech | GuestKind::Cast => {
                let sid = body
                    .show_id
                    .ok_or_else(|| ApiError::invalid("Choose a show."))?;
                let n: i64 =
                    tx.query_row("SELECT count(*) FROM shows WHERE id = ?1", [sid], |r| {
                        r.get(0)
                    })?;
                if n == 0 {
                    return Err(ApiError::invalid("That show no longer exists."));
                }
                show_id = Some(sid);
                if kind == GuestKind::Cast {
                    for p in &body.parts {
                        let Some(part) = p.part.as_deref().map(str::trim).filter(|s| !s.is_empty())
                        else {
                            continue;
                        };
                        limits::max_len("Part", part, limits::PART)?;
                        let script: Option<(String, bool)> = tx
                            .query_row(
                                "SELECT s.body, s.is_bit FROM show_scripts ss JOIN scripts s ON s.id = ss.script_id
                                 WHERE ss.show_id = ?1 AND ss.script_id = ?2 AND s.archived_at IS NULL",
                                (sid, p.script_id),
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((script, is_bit)) = script else {
                            return Err(ApiError::invalid(
                                "A part was set for a script that is not in the show.",
                            ));
                        };
                        if !Form::of(is_bit).parts(&script).iter().any(|x| x == part) {
                            return Err(ApiError::invalid(format!(
                                "{part} is not a part in that script."
                            )));
                        }
                        picks.retain(|(s, _)| *s != p.script_id);
                        picks.push((p.script_id, Some(part.to_string())));
                    }
                }
            }
            GuestKind::Cowriter => {
                if body.script_ids.is_empty() {
                    return Err(ApiError::invalid("Tick at least one script."));
                }
                for sid in &body.script_ids {
                    let n: i64 = tx.query_row(
                        "SELECT count(*) FROM scripts WHERE id = ?1 AND archived_at IS NULL",
                        [sid],
                        |r| r.get(0),
                    )?;
                    if n == 0 {
                        return Err(ApiError::invalid("One of those scripts no longer exists."));
                    }
                    let note: bool = tx.query_row(
                        "SELECT col = 'ideas' FROM scripts WHERE id = ?1",
                        [sid],
                        |r| r.get(0),
                    )?;
                    if note {
                        return Err(ApiError::invalid(
                            "Only scripts can be shared. Move the idea to Legs first.",
                        ));
                    }
                    if !picks.iter().any(|(s, _)| s == sid) {
                        picks.push((*sid, None));
                    }
                }
            }
        }
        let label = if kind == GuestKind::Cast {
            label.clone()
        } else {
            None
        };
        tx.execute(
            "INSERT INTO guest_codes (kind, code_hash, label, show_id, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            (
                kind.as_str(),
                &hash,
                label,
                show_id,
                time::now_utc(),
                &expires_at,
            ),
        )?;
        let id = tx.last_insert_rowid();
        for (sid, part) in picks {
            tx.execute(
                "INSERT INTO guest_code_scripts (guest_code_id, script_id, part) VALUES (?1, ?2, ?3)",
                (id, sid, part),
            )?;
            if kind == GuestKind::Cowriter {
                let snap = snapshot_script(&tx, sid)?;
                tx.execute(
                    "INSERT INTO guest_code_snapshots (guest_code_id, script_id, snapshot_id)
                     VALUES (?1, ?2, ?3)",
                    (id, sid, snap),
                )?;
            }
        }
        tx.commit()?;
        Ok(id)
    })?;

    Ok(Json(json!({
        "id": id,
        "kind": kind.as_str(),
        "code": code,
        "expires_at": expires_at,
    })))
}

// ---------------------------------------------------------------- revoke, remove

async fn revoke(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| -> ApiResult<()> {
        let n = conn.execute(
            "UPDATE guest_codes SET revoked_at = COALESCE(revoked_at, ?1) WHERE id = ?2",
            (time::now_utc(), id),
        )?;
        if n == 0 {
            return Err(ApiError::not_found());
        }
        auth::delete_sessions(conn, SessionScope::GuestCode(id))?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

async fn remove(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| -> ApiResult<()> {
        let row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT expires_at, revoked_at FROM guest_codes WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((expires, revoked)) = row else {
            return Err(ApiError::not_found());
        };
        if revoked.is_none() && expires > time::now_utc() {
            return Err(ApiError::conflict(
                "Revoke an active code before removing it.",
            ));
        }
        auth::delete_sessions(conn, SessionScope::GuestCode(id))?;
        conn.execute("DELETE FROM guest_codes WHERE id = ?1", [id])?;
        drop_orphan_snapshots(conn)?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- guest side

struct GuestScript {
    id: i64,
    title: String,
}

#[derive(Template)]
#[template(path = "guests/home.html")]
struct HomeTpl {
    page: Page,
    kind: &'static str,
    kind_label: &'static str,
    expires: String,
    show_id: Option<i64>,
    show_name: String,
    scripts: Vec<GuestScript>,
    /// Cowriter picks that are notes again for now: shown, but not openable.
    unavailable: Vec<String>,
}

#[derive(Template)]
#[template(path = "guests/script.html")]
struct ScriptTpl {
    page: Page,
    kind: &'static str,
    kind_label: &'static str,
    expires: String,
    id: i64,
    title: String,
    body_html: String,
    /// The text is drawn as a bit (regular text).
    bit: bool,
    /// "Version N, as of MM-DD-YY" for a cowriter's frozen copy, else empty.
    version_note: String,
}

fn guest_code_info(
    conn: &Connection,
    g: &GuestCtx,
) -> rusqlite::Result<(String, Option<i64>, String)> {
    conn.query_row(
        "SELECT g.expires_at, g.show_id, COALESCE(s.name, '') FROM guest_codes g
         LEFT JOIN shows s ON s.id = g.show_id WHERE g.id = ?1",
        [g.code_id],
        |r| Ok((day_of(&r.get::<_, String>(0)?), r.get(1)?, r.get(2)?)),
    )
}

async fn g(viewer: Viewer, State(state): State<AppState>) -> PageResult {
    let Viewer::Guest(guest) = viewer else {
        return Ok(Redirect::to("/").into_response());
    };
    let (expires, show_id, show_name, scripts, unavailable) = state.db.with(|conn| -> rusqlite::Result<_> {
        let (expires, show_id, show_name) = guest_code_info(conn, &guest)?;
        let mut scripts = Vec::new();
        for id in access::scripts_for_guest(conn, &guest)? {
            let title = match guest.kind {
                GuestKind::Cowriter => match code_snapshot(conn, guest.code_id, id)? {
                    Some(snap) => snap.title,
                    None => {
                        conn.query_row("SELECT title FROM scripts WHERE id = ?1", [id], |r| {
                            r.get(0)
                        })?
                    }
                },
                _ => access::ready_text(conn, id)?
                    .map(|t| t.title)
                    .unwrap_or_default(),
            };
            scripts.push(GuestScript { id, title });
        }
        let mut unavailable = Vec::new();
        if guest.kind == GuestKind::Cowriter {
            let mut st = conn.prepare(
                "SELECT gs.script_id FROM guest_code_scripts gs JOIN scripts s ON s.id = gs.script_id
                 WHERE gs.guest_code_id = ?1 AND s.archived_at IS NULL AND s.col = 'ideas'
                 ORDER BY s.id",
            )?;
            let ids: Vec<i64> = st
                .query_map([guest.code_id], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for id in ids {
                let title = code_snapshot(conn, guest.code_id, id)?
                    .map(|snap| snap.title)
                    .unwrap_or_else(|| "A script".to_string());
                unavailable.push(title);
            }
        }
        // The tech link goes only to a tech guest whose own show it is.
        let show_id = match (guest.kind, show_id) {
            (GuestKind::Tech, Some(sid)) if access::can_read_show(conn, &viewer, sid)? => Some(sid),
            _ => None,
        };
        Ok((expires, show_id, show_name, scripts, unavailable))
    })?;
    Ok(render(&HomeTpl {
        page: Page::guest(&state, "Your scripts"),
        kind: guest.kind.as_str(),
        kind_label: kind_label(guest.kind.as_str()),
        expires,
        show_id,
        show_name,
        scripts,
        unavailable,
    })?
    .into_response())
}

async fn g_scripts_id(
    viewer: Viewer,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> PageResult {
    let Viewer::Guest(guest) = viewer else {
        return Ok(Redirect::to("/").into_response());
    };
    let found = state.db.with(|conn| -> rusqlite::Result<_> {
        if !access::can_read_script(conn, &viewer, id)? {
            return Ok(None);
        }
        let snap = if guest.kind == GuestKind::Cowriter {
            code_snapshot(conn, guest.code_id, id)?
        } else {
            None
        };
        let (title, body, note, is_bit) = match snap {
            Some(s) => (
                s.title,
                s.body,
                format!("Version {}, as of {}", s.version, s.day),
                s.is_bit,
            ),
            None if guest.kind != GuestKind::Cowriter => {
                // Tech and cast read the last Ready text.
                let Some(t) = access::ready_text(conn, id)? else {
                    return Ok(None);
                };
                (t.title, t.body, String::new(), t.is_bit)
            }
            None => {
                let row: Option<(String, String, bool)> = conn
                    .query_row(
                        "SELECT title, body, is_bit FROM scripts WHERE id = ?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((title, body, is_bit)) = row else {
                    return Ok(None);
                };
                (title, body, String::new(), is_bit)
            }
        };
        let (expires, _, _) = guest_code_info(conn, &guest)?;
        Ok(Some((title, body, expires, note, is_bit)))
    })?;
    let Some((title, body, expires, version_note, is_bit)) = found else {
        return Err(PageError::not_found());
    };
    let body_html =
        fountain::render_html(&Form::of(is_bit).parse(&body), RenderOpts { cues: false });
    Ok(render(&ScriptTpl {
        page: Page::guest(&state, title.clone()),
        kind: guest.kind.as_str(),
        kind_label: kind_label(guest.kind.as_str()),
        expires,
        id,
        title,
        body_html,
        bit: is_bit,
        version_note,
    })?
    .into_response())
}
