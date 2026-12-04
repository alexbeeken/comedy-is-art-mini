//! Script editor modal, save API, print and export (SPEC section 7, "editor").
//!
//! The modal ships the Fountain body to `static/js/editor.js`, which turns it into
//! typed blocks and back. The server only stores the text and reads it with
//! `core::fountain`, in the card's form: a script (Fountain) or a bit (plain text, edited
//! in a textarea).

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::app::AppState;
use crate::core::activity::{self, Kind};
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::fountain::{self, ElementKind, Form, RenderOpts};
use crate::core::limits;
use crate::core::page::{asset, render};
use crate::core::theme::ActiveTheme;
use crate::core::time;
use crate::features::scripts::col_label;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/scripts/{id}/modal", get(modal))
        .route("/sketch/scripts/{id}/print", get(print))
        .route("/sketch/scripts/{id}/export.fountain", get(export))
        .route("/api/scripts/{id}", put(save))
}

/// The message shown when another tab saved first.
pub const STALE: &str = "This script changed in another tab — reload";

struct Script {
    id: i64,
    title: String,
    body: String,
    /// Board column: legs, drafts or ready (notes never load here).
    col: String,
    version: i64,
    days: i64,
    comments: i64,
    form: Form,
}

impl Script {
    fn stage_label(&self) -> &'static str {
        col_label(&self.col)
    }

    fn pages(&self) -> usize {
        self.form.page_count(&self.body)
    }

    fn is_bit(&self) -> bool {
        self.form.is_bit()
    }

    fn meta(&self) -> String {
        meta(&self.col, self.days, self.pages())
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("{n} {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// "Drafts hell · edited on 6 days · 3 pages".
fn meta(col: &str, days: i64, pages: usize) -> String {
    format!(
        "{} · edited on {} · {}",
        col_label(col),
        plural(days as usize, "day"),
        plural(pages, "page")
    )
}

fn load(conn: &rusqlite::Connection, id: i64) -> rusqlite::Result<Script> {
    conn.query_row(
        "SELECT s.id, s.title, s.body, s.col, s.version,
           (SELECT count(*) FROM script_days d WHERE d.script_id = s.id),
           (SELECT count(*) FROM comments c WHERE c.script_id = s.id AND c.resolved_at IS NULL),
           s.is_bit
         FROM scripts s WHERE s.id = ?1 AND s.archived_at IS NULL AND s.col <> 'ideas'",
        [id],
        |r| {
            Ok(Script {
                id: r.get(0)?,
                title: r.get(1)?,
                body: r.get(2)?,
                col: r.get(3)?,
                version: r.get(4)?,
                days: r.get(5)?,
                comments: r.get(6)?,
                form: Form::of(r.get(7)?),
            })
        },
    )
}

// ------------------------------------------------------------------ modal

#[derive(Template)]
#[template(path = "editor/modal.html")]
struct ModalTpl {
    s: Script,
    title_max: usize,
    cue_max: usize,
    script_max: usize,
}

async fn modal(_: Owner, State(st): State<AppState>, Path(id): Path<i64>) -> Response {
    let s = match st.db.with(|conn| load(conn, id)) {
        Ok(s) => s,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let tpl = ModalTpl {
        s,
        title_max: limits::TITLE,
        cue_max: limits::CUE,
        script_max: limits::SCRIPT,
    };
    match tpl.render() {
        Ok(html) => Html(html).into_response(),
        Err(e) => ApiError::internal(e).into_response(),
    }
}

// ------------------------------------------------------------------ save

#[derive(Deserialize)]
struct SaveReq {
    #[serde(default)]
    title: Option<String>,
    body: String,
    base_version: i64,
}

async fn save(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<SaveReq>,
) -> ApiResult<Json<serde_json::Value>> {
    if req.body.chars().count() > limits::SCRIPT {
        return Err(ApiError::invalid(
            "The script is too long: the limit is 100,000 characters.",
        ));
    }
    let title = match req.title.as_deref().map(str::trim) {
        Some(t) => {
            limits::required("Title", t, limits::TITLE)?;
            Some(t.to_string())
        }
        None => None,
    };
    let (version, days, pages) = st.db.with(|conn| -> ApiResult<(i64, i64, usize)> {
        let tx = conn.transaction()?;
        let (version, old_body, is_bit): (i64, String, bool) = tx.query_row(
            "SELECT version, body, is_bit FROM scripts WHERE id = ?1 AND archived_at IS NULL AND col <> 'ideas'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if version != req.base_version {
            return Err(ApiError::conflict(STALE));
        }
        // Read in the card's own form: a bit's cues are its `[[CUE: …]]` lines too.
        let elements = Form::of(is_bit).parse(&req.body);
        if elements
            .iter()
            .any(|e| e.kind == ElementKind::Cue && e.text.chars().count() > limits::CUE)
        {
            return Err(ApiError::invalid("A cue must be at most 255 characters."));
        }
        // Same count as `Form::stored_pages`, from the elements already read.
        let pages = fountain::page_count(&elements);
        tx.execute(
            "UPDATE scripts SET body = ?1, title = COALESCE(?2, title), version = version + 1,
               updated_at = ?3, pages = ?4
             WHERE id = ?5",
            (&req.body, &title, time::now_utc(), pages as i64, id),
        )?;
        // The badge counts distinct local days on which the script text changed.
        if old_body != req.body {
            tx.execute(
                "INSERT OR IGNORE INTO script_days (script_id, day) VALUES (?1, ?2)",
                (id, time::today()),
            )?;
        }
        activity::log(&tx, Kind::ScriptEdited, Some(id))?;
        let days: i64 = tx.query_row(
            "SELECT count(*) FROM script_days WHERE script_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok((version + 1, days, pages))
    })?;
    Ok(Json(
        json!({ "version": version, "pages": pages, "days": days }),
    ))
}

// ------------------------------------------------------------------ print

struct PrintPage {
    number: u32,
    html: String,
}

#[derive(Template)]
#[template(path = "editor/print.html")]
struct PrintTpl {
    title: String,
    stage: &'static str,
    day: String,
    cues: bool,
    id: i64,
    /// A bit: the pages are drawn as regular text.
    bit: bool,
    pages: Vec<PrintPage>,
    script_css: String,
    editor_css: String,
    editor_js: String,
    /// The active theme; `pinned_css` then fixes the print look's tokens.
    theme: ActiveTheme,
    pinned_css: String,
}

#[derive(Deserialize)]
struct PrintQuery {
    #[serde(default)]
    cues: Option<String>,
}

async fn print(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<PrintQuery>,
) -> PageResult {
    let s = st.db.with(|conn| load(conn, id))?;
    let cues = q.cues.as_deref() != Some("0");
    let opts = RenderOpts { cues };
    let elements = s.form.parse(&s.body);
    let pages = fountain::paginate(&elements)
        .into_iter()
        .map(|p| PrintPage {
            number: p.number,
            html: fountain::render_html(&p.elements, opts),
        })
        .collect();
    render(&PrintTpl {
        stage: s.stage_label(),
        day: time::fmt_day(&time::today()),
        title: s.title,
        cues,
        id: s.id,
        bit: s.form.is_bit(),
        pages,
        script_css: asset("css/script.css"),
        editor_css: asset("css/editor.css"),
        editor_js: asset("js/editor.js"),
        theme: st.theme.get(),
        pinned_css: asset("pinned/print.css"),
    })
}

// ------------------------------------------------------------------ export

/// A safe ASCII file name from the title ("Support group!" → "support-group").
fn file_name(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 60 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        "script".to_string()
    } else {
        out
    }
}

/// The body with a `Title:` page added unless it already starts with one.
fn export_text(title: &str, body: &str) -> String {
    let has_title_page = body
        .lines()
        .next()
        .and_then(|l| l.split_once(':'))
        .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("title"));
    if has_title_page {
        body.to_string()
    } else {
        let title = title.replace(['\r', '\n'], " ");
        format!("Title: {}\n\n{}", title.trim(), body)
    }
}

/// A script downloads as `<slug>.fountain` with a title page added; a bit as `<slug>.txt`,
/// its text as it is.
async fn export(_: Owner, State(st): State<AppState>, Path(id): Path<i64>) -> PageResult {
    let s = st.db.with(|conn| load(conn, id))?;
    let (ext, text) = if s.is_bit() {
        ("txt", s.body.clone())
    } else {
        ("fountain", export_text(&s.title, &s.body))
    };
    let disposition = format!("attachment; filename=\"{}.{ext}\"", file_name(&s.title));
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "text/plain; charset=utf-8".to_string(),
            ),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        text,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        assert_eq!(file_name("Support group!"), "support-group");
        assert_eq!(file_name("¡¡"), "script");
        assert_eq!(file_name("A  b"), "a-b");
    }

    #[test]
    fn export_adds_title_page_once() {
        assert_eq!(export_text("T", "INT. X"), "Title: T\n\nINT. X");
        assert_eq!(export_text("T", "Title: Mine\n\nX"), "Title: Mine\n\nX");
    }

    #[test]
    fn meta_line() {
        assert_eq!(
            meta("drafts", 6, 3),
            "Drafts hell · edited on 6 days · 3 pages"
        );
        assert_eq!(meta("legs", 1, 1), "Legs · edited on 1 day · 1 page");
    }
}
