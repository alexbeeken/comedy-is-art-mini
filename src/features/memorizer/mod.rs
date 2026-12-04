//! Line memorizer: pyramid learning of one part in one finalized script.

use askama::Template;
use axum::extract::{Path, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::activity::{self, Kind};
use crate::core::auth::{access, GuestKind, Owner, Viewer};
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::fountain::{self, Form};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::time;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/scripts/{id}/memorize", get(owner_page))
        .route("/g/scripts/{id}/memorize", get(guest_page))
        .route("/api/memorizer/{id}/lines", get(lines))
        .route("/api/memorizer/{id}/progress", put(save_progress))
}

struct Script {
    title: String,
    body: String,
    is_final: bool,
    /// Script or bit; a bit has one part, `fountain::ME`, and every line is it.
    form: Form,
}

/// Loads the script if `who` may use the memorizer on it. Owners may open any live script
/// (the caller checks `is_final`, i.e. Ready); guests must be cast with access to the script,
/// and learn its last Ready text (`access::ready_text`).
fn load(conn: &Connection, who: &Viewer, id: i64) -> ApiResult<Script> {
    if let Viewer::Guest(g) = who {
        if g.kind != GuestKind::Cast || !access::can_read_script(conn, who, id)? {
            return Err(ApiError::forbidden());
        }
        let t = access::ready_text(conn, id)?.ok_or_else(ApiError::not_found)?;
        return Ok(Script {
            title: t.title,
            body: t.body,
            is_final: true,
            form: Form::of(t.is_bit),
        });
    }
    let s = conn
        .query_row(
            "SELECT title, body, col = 'ready', is_bit FROM scripts
             WHERE id = ?1 AND archived_at IS NULL AND col <> 'ideas'",
            [id],
            |r| {
                Ok(Script {
                    title: r.get(0)?,
                    body: r.get(1)?,
                    is_final: r.get(2)?,
                    form: Form::of(r.get(3)?),
                })
            },
        )
        .optional()?
        .ok_or_else(ApiError::not_found)?;
    Ok(s)
}

fn require_final(s: &Script) -> ApiResult<()> {
    if s.is_final {
        Ok(())
    } else {
        Err(ApiError::conflict("Only Ready scripts can be memorized."))
    }
}

/// The part chosen when the page opens, or "" to ask. Always one of `parts`.
fn default_part(conn: &Connection, who: &Viewer, id: i64, parts: &[String]) -> String {
    let stored: Option<String> = match who {
        Viewer::Owner => conn
            .query_row(
                "SELECT part FROM memorizer_progress WHERE script_id = ?1
                 ORDER BY updated_at DESC, rowid DESC",
                [id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten(),
        Viewer::Guest(g) => conn
            .query_row(
                "SELECT part FROM guest_code_scripts WHERE guest_code_id = ?1 AND script_id = ?2",
                (g.code_id, id),
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten(),
    };
    stored.filter(|p| parts.contains(p)).unwrap_or_default()
}

#[derive(Template)]
#[template(path = "memorizer/page.html")]
struct PageTpl {
    page: Page,
    title: String,
    ready: bool,
    /// A bit: there is no part to choose; it is always `fountain::ME`.
    bit: bool,
    parts: Vec<String>,
    part: String,
    lines_url: String,
    progress_url: String,
    store_key: String,
    exit_href: &'static str,
}

fn build(page: Page, state: &AppState, who: Viewer, id: i64) -> PageResult {
    let (s, parts, part) = state.db.with(|conn| -> ApiResult<_> {
        let s = load(conn, &who, id)?;
        let parts = if s.is_final {
            s.form.parts(&s.body)
        } else {
            Vec::new()
        };
        // A bit never asks who you are: every line is yours.
        let part = if s.form.is_bit() {
            fountain::ME.to_string()
        } else {
            default_part(conn, &who, id, &parts)
        };
        Ok((s, parts, part))
    })?;
    let owner = who == Viewer::Owner;
    render(&PageTpl {
        page: page.at("", "Memorizer"),
        title: s.title,
        ready: s.is_final,
        bit: s.form.is_bit(),
        parts,
        part,
        lines_url: format!("/api/memorizer/{id}/lines"),
        progress_url: if owner {
            format!("/api/memorizer/{id}/progress")
        } else {
            String::new()
        },
        store_key: format!("cia:memorizer:{id}"),
        exit_href: if owner { "/sketch/board" } else { "/g" },
    })
}

async fn owner_page(
    _: Owner,
    page: Page,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> PageResult {
    build(page, &state, Viewer::Owner, id)
}

async fn guest_page(
    who: Viewer,
    page: Page,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> PageResult {
    build(page, &state, who, id)
}

async fn lines(
    who: Viewer,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| {
        let s = load(conn, &who, id)?;
        require_final(&s)?;
        let lines: Vec<Value> = s
            .form
            .dialogue(&s.body)
            .into_iter()
            .map(|l| json!({ "part": l.part, "text": l.text }))
            .collect();
        let mut out = json!({ "parts": s.form.parts(&s.body), "lines": lines });
        if who == Viewer::Owner {
            let mut st = conn.prepare(
                "SELECT part, target, chunk FROM memorizer_progress WHERE script_id = ?1",
            )?;
            let mut progress = serde_json::Map::new();
            for row in st.query_map([id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })? {
                let (part, target, chunk) = row?;
                progress.insert(part, json!({ "target": target, "chunk": chunk }));
            }
            out["progress"] = Value::Object(progress);
        }
        Ok(Json(out))
    })
}

#[derive(Deserialize)]
struct ProgressBody {
    part: String,
    target: i64,
    chunk: i64,
}

async fn save_progress(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<ProgressBody>,
) -> ApiResult<Json<Value>> {
    limits::required("Part", &b.part, 255)?;
    if b.target < 0 || b.chunk < 0 || b.chunk > b.target {
        return Err(ApiError::invalid("Progress is out of range."));
    }
    state.db.with(|conn| {
        let s = load(conn, &Viewer::Owner, id)?;
        require_final(&s)?;
        let parts = s.form.parts(&s.body);
        if !parts.contains(&b.part) {
            return Err(ApiError::invalid("That part is not in this script."));
        }
        let mine = s
            .form
            .dialogue(&s.body)
            .iter()
            .filter(|l| l.part == b.part)
            .count() as i64;
        if b.target > mine {
            return Err(ApiError::invalid("Progress is out of range."));
        }
        conn.execute(
            "INSERT INTO memorizer_progress (script_id, part, target, chunk, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (script_id, part) DO UPDATE SET
               target = excluded.target, chunk = excluded.chunk, updated_at = excluded.updated_at",
            (id, &b.part, b.target, b.chunk, time::now_utc()),
        )?;
        activity::log(conn, Kind::Memorized, Some(id))?;
        Ok(Json(json!({ "ok": true })))
    })
}
