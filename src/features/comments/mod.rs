//! Cowriter comments: the guest commenting page, the submit API, and the owner's view.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::Local;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::auth::{access, GuestCtx, GuestKind, Owner, Viewer};
use crate::core::error::{ApiError, ApiResult, PageError, PageResult};
use crate::core::fountain::{self, ElementKind, Form, RenderOpts};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::paging::{self, Cursor, PageQuery};
use crate::core::time;
use crate::features::guests::{code_snapshot, day_of, drop_orphan_snapshots};

/// Most comments one submit may carry.
const MAX_BATCH: usize = 200;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/sketch/scripts/{id}/comments",
            get(sketch_scripts_id_comments),
        )
        .route("/sketch/scripts/{id}/comments/more", get(owner_more))
        .route("/g/scripts/{id}/comment", get(g_scripts_id_comment))
        .route("/api/g/comments", post(submit))
        .route("/api/scripts/{id}/comments/count", get(count))
        .route("/api/comments/{id}/resolve", post(resolve))
        .route("/api/comments/{id}", delete(remove))
}

/// A script's title, body and form, or 404.
fn script_row(conn: &Connection, id: i64) -> rusqlite::Result<(String, String, Form)> {
    conn.query_row(
        "SELECT title, body, is_bit FROM scripts WHERE id = ?1 AND col <> 'ideas'",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, Form::of(r.get(2)?))),
    )
}

/// The text content the cowriter's page has once rendered: every block's text followed
/// by a newline. Offsets and quotes are taken against this string, so it must be read in
/// the same form as the page was rendered (the snapshot's, else the live script's).
fn visible_text(form: Form, body: &str) -> String {
    let mut out = String::new();
    for e in form.parse(body) {
        if e.kind == ElementKind::Cue || (e.kind == ElementKind::Action && e.text == "===") {
            continue;
        }
        out.push_str(&e.text);
        out.push('\n');
    }
    out
}

fn local_stamp(utc: &str) -> String {
    match time::parse_utc(utc) {
        Some(t) => t.with_timezone(&Local).format("%m-%d-%y %H:%M").to_string(),
        None => utc.to_string(),
    }
}

// ------------------------------------------------------------------ cowriter page

struct Nav {
    n: usize,
    of: usize,
    prev: Option<i64>,
    next: Option<i64>,
}

#[derive(Template)]
#[template(path = "comments/guest.html")]
struct GuestTpl {
    page: Page,
    script_id: i64,
    code_id: i64,
    title: String,
    script_html: String,
    /// The text is drawn as a bit (regular text).
    bit: bool,
    expires: String,
    /// "Version N, as of MM-DD-YY" when the page is a frozen copy.
    version_note: String,
    nav: Nav,
}

async fn g_scripts_id_comment(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(id): Path<i64>,
) -> PageResult {
    let g = match viewer {
        Viewer::Owner => {
            return Ok(Redirect::to(&format!("/sketch/scripts/{id}/comments")).into_response())
        }
        Viewer::Guest(g) if g.kind == GuestKind::Cowriter => g,
        Viewer::Guest(_) => return Err(PageError::forbidden()),
    };
    let tpl = state.db.with(|conn| -> PageResult<GuestTpl> {
        let ids = access::scripts_for_guest(conn, &g)?;
        let Some(pos) = ids.iter().position(|s| *s == id) else {
            return Err(PageError::not_found());
        };
        let (mut title, mut body, mut form) = script_row(conn, id)?;
        let mut version_note = String::new();
        if let Some(snap) = code_snapshot(conn, g.code_id, id)? {
            version_note = format!("Version {}, as of {}", snap.version, snap.day);
            title = snap.title;
            body = snap.body;
            form = Form::of(snap.is_bit);
        }
        let expires: String = conn.query_row(
            "SELECT expires_at FROM guest_codes WHERE id = ?1",
            [g.code_id],
            |r| r.get(0),
        )?;
        let expires = time::parse_utc(&expires)
            .map(|t| t.with_timezone(&Local).format("%m-%d-%y").to_string())
            .unwrap_or_default();
        Ok(GuestTpl {
            page: Page::guest(&state, "Comment"),
            script_id: id,
            code_id: g.code_id,
            title,
            script_html: fountain::render_html(&form.parse(&body), RenderOpts { cues: false }),
            bit: form.is_bit(),
            expires,
            version_note,
            nav: Nav {
                n: pos + 1,
                of: ids.len(),
                prev: pos.checked_sub(1).map(|i| ids[i]),
                next: ids.get(pos + 1).copied(),
            },
        })
    })?;
    render(&tpl)
}

// ------------------------------------------------------------------ submit

#[derive(Deserialize)]
struct SubmitBody {
    author: Option<String>,
    comments: Vec<NewComment>,
}

#[derive(Deserialize)]
struct NewComment {
    script_id: i64,
    quote: String,
    start_offset: i64,
    end_offset: i64,
    text: String,
}

fn cowriter(viewer: Viewer) -> Result<GuestCtx, ApiError> {
    match viewer {
        Viewer::Guest(g) if g.kind == GuestKind::Cowriter => Ok(g),
        _ => Err(ApiError::forbidden()),
    }
}

async fn submit(
    State(state): State<AppState>,
    viewer: Viewer,
    Json(body): Json<SubmitBody>,
) -> ApiResult<Json<Value>> {
    let g = cowriter(viewer)?;
    let author = body
        .author
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty());
    if let Some(a) = author {
        limits::max_len("Name", a, limits::TAG)?;
    }
    if body.comments.is_empty() {
        return Err(ApiError::invalid("There are no comments to submit."));
    }
    if body.comments.len() > MAX_BATCH {
        return Err(ApiError::invalid(format!(
            "Send at most {MAX_BATCH} comments at a time."
        )));
    }
    for c in &body.comments {
        limits::required("Comment", &c.text, limits::COMMENT)?;
        limits::required("Quoted text", &c.quote, limits::QUOTE)?;
        if c.start_offset < 0 || c.end_offset <= c.start_offset {
            return Err(ApiError::invalid("A comment has an invalid selection."));
        }
    }
    let n = body.comments.len();
    state.db.with(|conn| -> ApiResult<()> {
        // Script access is checked for every comment before anything is written.
        let viewer = Viewer::Guest(g);
        let mut seen = Vec::new();
        for c in &body.comments {
            if seen.contains(&c.script_id) {
                continue;
            }
            if !access::can_read_script(conn, &viewer, c.script_id)? {
                return Err(ApiError::forbidden());
            }
            seen.push(c.script_id);
        }
        let tx = conn.transaction()?;
        // The snapshot comes from the code's own link, never from the request.
        let mut snaps: Vec<(i64, Option<i64>)> = Vec::new();
        for c in &body.comments {
            if snaps.iter().any(|(s, _)| *s == c.script_id) {
                continue;
            }
            let snap = code_snapshot(&tx, g.code_id, c.script_id)?.map(|s| s.id);
            snaps.push((c.script_id, snap));
        }
        tx.execute(
            "INSERT INTO comment_sessions (guest_code_id, author, submitted_at) VALUES (?1, ?2, ?3)",
            (g.code_id, author, time::now_utc()),
        )?;
        let sid = tx.last_insert_rowid();
        for c in &body.comments {
            tx.execute(
                "INSERT INTO comments (session_id, script_id, quote, start_offset, end_offset, text, snapshot_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                (
                    sid,
                    c.script_id,
                    &c.quote,
                    c.start_offset,
                    c.end_offset,
                    &c.text,
                    snaps.iter().find(|(s, _)| *s == c.script_id).and_then(|(_, n)| *n),
                ),
            )?;
        }
        tx.commit()?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true, "count": n })))
}

// ------------------------------------------------------------------ owner

struct CommentRow {
    id: i64,
    quote: String,
    text: String,
    changed: bool,
    resolved: bool,
    start: i64,
    end: i64,
}

struct SessionGroup {
    label: String,
    count: usize,
    comments: Vec<CommentRow>,
    /// "on version N (MM-DD-YY)", empty for a session with no snapshot.
    version_note: String,
    /// True when the live script is newer than the snapshot.
    outdated: bool,
    /// The snapshot rendered as HTML; empty for a session with no snapshot.
    snapshot_html: String,
    /// The snapshot was a bit when it was taken (drawn as regular text).
    snapshot_bit: bool,
}

impl SessionGroup {
    fn noun(&self) -> &'static str {
        if self.count == 1 {
            "comment"
        } else {
            "comments"
        }
    }
}

#[derive(Template)]
#[template(path = "comments/owner.html")]
struct OwnerTpl {
    page: Page,
    script_id: i64,
    title: String,
    groups: Vec<SessionGroup>,
    more: Option<String>,
}

#[derive(Template)]
#[template(path = "comments/owner_more.html")]
struct OwnerMoreTpl {
    groups: Vec<SessionGroup>,
    more: Option<String>,
}

/// Comment sessions per page (each may carry a rendered snapshot), and the most a
/// client may ask for. A session holds at most `MAX_BATCH` comments.
const SESSIONS_PAGE: i64 = 20;
const SESSIONS_MAX: i64 = 50;

async fn sketch_scripts_id_comments(
    _: Owner,
    State(state): State<AppState>,
    page: Page,
    Path(id): Path<i64>,
) -> PageResult {
    let tpl = state.db.with(|conn| -> PageResult<OwnerTpl> {
        let (title, body, form) = script_row(conn, id)?;
        let (groups, more) = sessions(conn, id, form, &body, None, SESSIONS_PAGE)?;
        Ok(OwnerTpl {
            page: page.at("/sketch/board", "Comments"),
            script_id: id,
            title,
            groups,
            more,
        })
    })?;
    render(&tpl)
}

/// `GET /sketch/scripts/{id}/comments/more?after=…`: older comment sessions (HTML).
async fn owner_more(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    let limit = p.limit(SESSIONS_PAGE, SESSIONS_MAX);
    let (groups, more) = state.db.with(|conn| -> ApiResult<_> {
        let (_, body, form) = script_row(conn, id)?;
        Ok(sessions(conn, id, form, &body, p.cursor().as_ref(), limit)?)
    })?;
    Ok(Html(OwnerMoreTpl { groups, more }.render()?).into_response())
}

/// One page of a script's comment sessions, newest first (keyset on
/// `(submitted_at, id)`), each with all its comments.
fn sessions(
    conn: &Connection,
    id: i64,
    form: Form,
    body: &str,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<SessionGroup>, Option<String>)> {
    {
        let live_version: i64 =
            conn.query_row("SELECT version FROM scripts WHERE id = ?1", [id], |r| {
                r.get(0)
            })?;
        let text = visible_text(form, body);
        let (at, sid) = after.map_or(("~".to_string(), i64::MAX), |c| {
            (c.key(0).to_string(), c.id)
        });
        let mut keys: Vec<(String, i64)> = conn
            .prepare_cached(
                "SELECT DISTINCT s.submitted_at, s.id
                   FROM comment_sessions s JOIN comments c ON c.session_id = s.id
                  WHERE c.script_id = ?1 AND (s.submitted_at, s.id) < (?2, ?3)
                  ORDER BY s.submitted_at DESC, s.id DESC LIMIT ?4",
            )?
            .query_map(rusqlite::params![id, at, sid, limit + 1], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let more = paging::trim(&mut keys, limit);
        let next = match keys.last() {
            Some((at, sid)) if more => Some(paging::more_url(
                &format!("/sketch/scripts/{id}/comments/more"),
                &[],
                &Cursor::of(&[at], *sid),
            )),
            _ => None,
        };
        let (Some(newest), Some(oldest)) = (keys.first(), keys.last()) else {
            return Ok((Vec::new(), None));
        };
        let mut st = conn.prepare_cached(
            "SELECT s.id, s.author, s.submitted_at, c.id, c.quote, c.text, c.resolved_at IS NOT NULL,
                    c.start_offset, c.end_offset, c.snapshot_id, n.version, n.created_at, n.body,
                    n.is_bit
             FROM comments c JOIN comment_sessions s ON s.id = c.session_id
             LEFT JOIN script_snapshots n ON n.id = c.snapshot_id
             WHERE c.script_id = ?1
               AND (s.submitted_at, s.id) <= (?2, ?3) AND (s.submitted_at, s.id) >= (?4, ?5)
             ORDER BY s.submitted_at DESC, s.id DESC, c.id",
        )?;
        let rows = st.query_map(
            rusqlite::params![id, newest.0, newest.1, oldest.0, oldest.1],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    CommentRow {
                        id: r.get(3)?,
                        quote: r.get(4)?,
                        text: r.get(5)?,
                        changed: false,
                        resolved: r.get(6)?,
                        start: r.get(7)?,
                        end: r.get(8)?,
                    },
                    r.get::<_, Option<i64>>(9)?,
                    r.get::<_, Option<i64>>(10)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, Option<String>>(12)?,
                    r.get::<_, Option<bool>>(13)?.unwrap_or(false),
                ))
            },
        )?;
        let mut groups: Vec<SessionGroup> = Vec::new();
        let mut last = None;
        for row in rows {
            let (sid, author, at, mut c, snap_id, snap_version, snap_at, snap_body, snap_bit) =
                row?;
            c.changed = snap_id.is_none() && !text.contains(&c.quote);
            if last != Some(sid) {
                let (version_note, outdated, snapshot_html) =
                    match (snap_version, snap_at, snap_body) {
                        (Some(v), Some(at), Some(b)) => (
                            format!("on version {v} ({})", day_of(&at)),
                            live_version > v,
                            fountain::render_html(
                                &Form::of(snap_bit).parse(&b),
                                RenderOpts { cues: false },
                            ),
                        ),
                        _ => (String::new(), false, String::new()),
                    };
                last = Some(sid);
                groups.push(SessionGroup {
                    label: format!(
                        "{} · {}",
                        author.as_deref().unwrap_or("(anonymous)"),
                        local_stamp(&at)
                    ),
                    count: 0,
                    comments: Vec::new(),
                    version_note,
                    outdated,
                    snapshot_html,
                    snapshot_bit: snap_bit,
                });
            }
            let g = groups.last_mut().expect("group");
            g.count += 1;
            g.comments.push(c);
        }
        Ok((groups, next))
    }
}

/// Unresolved comments on a script, for the editor's "Comments (n)" link.
async fn count(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let n: i64 = state.db.with(|conn| -> ApiResult<i64> {
        script_row(conn, id)?;
        Ok(conn.query_row(
            "SELECT count(*) FROM comments WHERE script_id = ?1 AND resolved_at IS NULL",
            [id],
            |r| r.get(0),
        )?)
    })?;
    Ok(Json(json!({ "count": n })))
}

async fn resolve(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| -> ApiResult<()> {
        let n = conn.execute(
            "UPDATE comments SET resolved_at = COALESCE(resolved_at, ?2) WHERE id = ?1",
            (id, time::now_utc()),
        )?;
        if n == 0 {
            return Err(ApiError::not_found());
        }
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
        let sid: Option<i64> = conn
            .query_row("SELECT session_id FROM comments WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(sid) = sid else {
            return Err(ApiError::not_found());
        };
        conn.execute("DELETE FROM comments WHERE id = ?1", [id])?;
        // A session with nothing left in it has nothing to show.
        conn.execute(
            "DELETE FROM comment_sessions WHERE id = ?1
               AND NOT EXISTS (SELECT 1 FROM comments WHERE session_id = ?1)",
            [sid],
        )?;
        drop_orphan_snapshots(conn)?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}
