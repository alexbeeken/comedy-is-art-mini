//! Dated notes with folders, tags and search.

use std::collections::HashMap;

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use chrono::Local;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};

use crate::app::AppState;
use crate::core::activity::{self, Kind};
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::time;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/notes", get(notes_page))
        .route("/api/notes", post(create_note))
        .route("/api/notes/{id}", patch(update_note).delete(delete_note))
        .route("/api/notes/folders", post(create_folder))
        .route(
            "/api/notes/folders/{id}",
            patch(update_folder).delete(delete_folder),
        )
}

// ------------------------------------------------------------------ page

#[derive(Deserialize, Default)]
struct ListQuery {
    q: Option<String>,
    folder: Option<String>,
    tag: Option<String>,
}

struct NoteView {
    id: i64,
    time: String,
    title: Option<String>,
    body: String,
    folder_id: i64,
    folder_name: Option<String>,
    tags: Vec<String>,
    tags_csv: String,
}

struct DayGroup {
    label: String,
    open: bool,
    count: usize,
    notes: Vec<NoteView>,
}

struct Chip {
    label: String,
    href: String,
    on: bool,
}

struct FolderOpt {
    id: i64,
    label: String,
}

#[derive(Template)]
#[template(path = "notes/index.html")]
struct NotesTpl {
    page: Page,
    q: String,
    folder_filter: i64,
    tag_filter: String,
    filtering: bool,
    groups: Vec<DayGroup>,
    folder_chips: Vec<Chip>,
    tag_chips: Vec<Chip>,
    folders: Vec<FolderOpt>,
    current_folder_name: String,
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn list_href(q: &str, folder: i64, tag: &str) -> String {
    let mut parts = Vec::new();
    if !q.is_empty() {
        parts.push(format!("q={}", enc(q)));
    }
    if folder != 0 {
        parts.push(format!("folder={folder}"));
    }
    if !tag.is_empty() {
        parts.push(format!("tag={}", enc(tag)));
    }
    if parts.is_empty() {
        "/notes".to_string()
    } else {
        format!("/notes?{}", parts.join("&"))
    }
}

/// Turns user text into a safe FTS5 query: every word quoted, last word a prefix.
fn fts_query(q: &str) -> Option<String> {
    let words: Vec<&str> = q
        .split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_alphanumeric()))
        .collect();
    if words.is_empty() {
        return None;
    }
    let last = words.len() - 1;
    Some(
        words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let star = if i == last { "*" } else { "" };
                format!("\"{}\"{star}", w.replace('"', "\"\""))
            })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn local_time(created_at: &str) -> String {
    time::parse_utc(created_at)
        .map(|t| t.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// All folders as `(id, "Parent / Child")`, sorted by label.
fn folder_labels(conn: &Connection) -> rusqlite::Result<Vec<(i64, String)>> {
    let mut stmt = conn.prepare("SELECT id, name, parent_id FROM folders")?;
    let rows: Vec<(i64, String, Option<i64>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let by_id: HashMap<i64, (&str, Option<i64>)> = rows
        .iter()
        .map(|(id, n, p)| (*id, (n.as_str(), *p)))
        .collect();
    let mut out: Vec<(i64, String)> = rows
        .iter()
        .map(|(id, _, _)| {
            let mut names = Vec::new();
            let mut cur = Some(*id);
            while let Some(c) = cur {
                match by_id.get(&c) {
                    Some((n, p)) => {
                        names.push(*n);
                        cur = *p;
                    }
                    None => break,
                }
                if names.len() > 32 {
                    break;
                }
            }
            names.reverse();
            (*id, names.join(" / "))
        })
        .collect();
    out.sort_by_key(|a| a.1.to_lowercase());
    Ok(out)
}

type NoteRow = (i64, String, Option<String>, String, Option<i64>, String);

async fn notes_page(
    _: Owner,
    State(state): State<AppState>,
    page: Page,
    Query(query): Query<ListQuery>,
) -> PageResult {
    let q = query.q.unwrap_or_default().trim().to_string();
    let folder_filter: i64 = query
        .folder
        .as_deref()
        .and_then(|f| f.trim().parse().ok())
        .unwrap_or(0);
    let tag_filter = query.tag.unwrap_or_default().trim().to_string();
    let filtering = !q.is_empty() || folder_filter != 0 || !tag_filter.is_empty();
    let today = time::today();

    let tpl = state.db.with(|conn| -> rusqlite::Result<NotesTpl> {
        let labels = folder_labels(conn)?;
        let label_of: HashMap<i64, String> = labels.iter().cloned().collect();

        let fts = fts_query(&q);
        let folder_param = (folder_filter != 0).then_some(folder_filter);
        let tag_param = (!tag_filter.is_empty()).then(|| tag_filter.to_lowercase());
        let mut stmt = conn.prepare(
            "SELECT n.id, n.day, n.title, n.body, n.folder_id, n.created_at FROM notes n
             WHERE (?1 IS NULL OR n.id IN (SELECT rowid FROM notes_fts WHERE notes_fts MATCH ?1))
               AND (?2 IS NULL OR n.folder_id = ?2)
               AND (?3 IS NULL OR n.id IN (SELECT nt.note_id FROM note_tags nt
                                           JOIN tags t ON t.id = nt.tag_id WHERE t.name = ?3))
             ORDER BY n.day DESC, n.created_at DESC, n.id DESC",
        )?;
        let rows: Vec<NoteRow> = stmt
            .query_map(params![fts, folder_param, tag_param], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<Result<_, _>>()?;

        let mut tags_by_note: HashMap<i64, Vec<String>> = HashMap::new();
        let mut tstmt = conn.prepare(
            "SELECT nt.note_id, t.name FROM note_tags nt JOIN tags t ON t.id = nt.tag_id
             ORDER BY t.name",
        )?;
        for r in tstmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
            let (id, name) = r?;
            tags_by_note.entry(id).or_default().push(name);
        }

        let mut groups: Vec<(String, DayGroup)> = Vec::new();
        for (id, day, title, body, folder_id, created_at) in rows {
            let tags = tags_by_note.remove(&id).unwrap_or_default();
            let view = NoteView {
                id,
                time: local_time(&created_at),
                title,
                body,
                folder_id: folder_id.unwrap_or(0),
                folder_name: folder_id.and_then(|f| label_of.get(&f).cloned()),
                tags_csv: tags.join(", "),
                tags,
            };
            match groups.last_mut() {
                Some((d, g)) if *d == day => g.notes.push(view),
                _ => groups.push((
                    day.clone(),
                    DayGroup {
                        label: time::fmt_day(&day),
                        open: filtering || day == today,
                        count: 0,
                        notes: vec![view],
                    },
                )),
            }
        }
        let groups: Vec<DayGroup> = groups
            .into_iter()
            .map(|(_, mut g)| {
                g.count = g.notes.len();
                g
            })
            .collect();

        let mut folder_chips = vec![Chip {
            label: "All folders".into(),
            href: list_href(&q, 0, &tag_filter),
            on: folder_filter == 0,
        }];
        for (id, label) in &labels {
            folder_chips.push(Chip {
                label: label.clone(),
                href: list_href(&q, *id, &tag_filter),
                on: folder_filter == *id,
            });
        }
        let mut tag_chips = Vec::new();
        let mut gstmt = conn.prepare("SELECT name FROM tags ORDER BY name")?;
        for name in gstmt.query_map([], |r| r.get::<_, String>(0))? {
            let name = name?;
            let on = name.eq_ignore_ascii_case(&tag_filter);
            tag_chips.push(Chip {
                href: list_href(&q, folder_filter, if on { "" } else { &name }),
                label: format!("#{name}"),
                on,
            });
        }

        Ok(NotesTpl {
            page: page.at("/notes", "Notes"),
            current_folder_name: label_of.get(&folder_filter).cloned().unwrap_or_default(),
            folders: labels
                .into_iter()
                .map(|(id, label)| FolderOpt { id, label })
                .collect(),
            q: q.clone(),
            folder_filter,
            tag_filter: tag_filter.clone(),
            filtering,
            groups,
            folder_chips,
            tag_chips,
        })
    })?;
    render(&tpl)
}

// ------------------------------------------------------------------ helpers

/// Distinguishes a missing JSON field (`None`) from an explicit `null` (`Some(None)`).
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::deserialize(d)?))
}

/// Trims, drops a leading `#`, lowercases, dedupes and checks length.
fn clean_tags(tags: &[String]) -> ApiResult<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim().trim_start_matches('#').trim().to_lowercase();
        if t.is_empty() {
            continue;
        }
        limits::max_len("Tag", &t, limits::TAG)?;
        if !out.contains(&t) {
            out.push(t);
        }
    }
    Ok(out)
}

/// Empty or blank title means "no title".
fn clean_title(title: Option<String>) -> ApiResult<Option<String>> {
    match title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
    {
        Some(t) => {
            limits::max_len("Title", &t, limits::TITLE)?;
            Ok(Some(t))
        }
        None => Ok(None),
    }
}

fn folder_exists(conn: &Connection, id: i64) -> ApiResult<()> {
    let found: Option<i64> = conn
        .query_row("SELECT id FROM folders WHERE id = ?1", [id], |r| r.get(0))
        .optional()?;
    found
        .map(|_| ())
        .ok_or_else(|| ApiError::invalid("That folder does not exist."))
}

fn set_tags(conn: &Connection, note_id: i64, tags: &[String]) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM note_tags WHERE note_id = ?1", [note_id])?;
    for t in tags {
        conn.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", [t])?;
        conn.execute(
            "INSERT OR IGNORE INTO note_tags (note_id, tag_id)
             SELECT ?1, id FROM tags WHERE name = ?2",
            params![note_id, t],
        )?;
    }
    cleanup_tags(conn)
}

fn cleanup_tags(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM tags WHERE id NOT IN (SELECT tag_id FROM note_tags)",
        [],
    )?;
    Ok(())
}

// ------------------------------------------------------------------ notes API

#[derive(Deserialize)]
struct NewNote {
    body: String,
    title: Option<String>,
    folder_id: Option<i64>,
    tags: Option<Vec<String>>,
}

async fn create_note(
    _: Owner,
    State(state): State<AppState>,
    Json(req): Json<NewNote>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    limits::required("Note", &req.body, limits::NOTE_BODY)?;
    let title = clean_title(req.title)?;
    let tags = clean_tags(&req.tags.unwrap_or_default())?;
    let id = state.db.with(|conn| -> ApiResult<i64> {
        let tx = conn.transaction()?;
        if let Some(f) = req.folder_id {
            folder_exists(&tx, f)?;
        }
        let now = time::now_utc();
        tx.execute(
            "INSERT INTO notes (day, title, body, folder_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![time::today(), title, req.body, req.folder_id, now],
        )?;
        let id = tx.last_insert_rowid();
        set_tags(&tx, id, &tags)?;
        activity::log(&tx, Kind::NoteAdded, Some(id))?;
        tx.commit()?;
        Ok(id)
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Deserialize)]
struct NotePatch {
    body: Option<String>,
    #[serde(default, deserialize_with = "present")]
    title: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    folder_id: Option<Option<i64>>,
    tags: Option<Vec<String>>,
}

async fn update_note(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<NotePatch>,
) -> ApiResult<Json<Value>> {
    if let Some(b) = &req.body {
        limits::required("Note", b, limits::NOTE_BODY)?;
    }
    let title = match req.title {
        Some(t) => Some(clean_title(t)?),
        None => None,
    };
    let tags = match &req.tags {
        Some(t) => Some(clean_tags(t)?),
        None => None,
    };
    state.db.with(|conn| -> ApiResult<()> {
        let tx = conn.transaction()?;
        let exists: Option<i64> = tx
            .query_row("SELECT id FROM notes WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        if exists.is_none() {
            return Err(ApiError::not_found());
        }
        if let Some(Some(f)) = req.folder_id {
            folder_exists(&tx, f)?;
        }
        if let Some(b) = &req.body {
            tx.execute("UPDATE notes SET body = ?1 WHERE id = ?2", params![b, id])?;
        }
        if let Some(t) = &title {
            tx.execute("UPDATE notes SET title = ?1 WHERE id = ?2", params![t, id])?;
        }
        if let Some(f) = req.folder_id {
            tx.execute(
                "UPDATE notes SET folder_id = ?1 WHERE id = ?2",
                params![f, id],
            )?;
        }
        if let Some(t) = &tags {
            set_tags(&tx, id, t)?;
        }
        tx.execute(
            "UPDATE notes SET updated_at = ?1 WHERE id = ?2",
            params![time::now_utc(), id],
        )?;
        tx.commit()?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_note(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.db.with(|conn| -> ApiResult<()> {
        let tx = conn.transaction()?;
        let n = tx.execute("DELETE FROM notes WHERE id = ?1", [id])?;
        if n == 0 {
            return Err(ApiError::not_found());
        }
        cleanup_tags(&tx)?;
        tx.commit()?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

// ------------------------------------------------------------------ folders API

#[derive(Deserialize)]
struct NewFolder {
    name: String,
    parent_id: Option<i64>,
}

async fn create_folder(
    _: Owner,
    State(state): State<AppState>,
    Json(req): Json<NewFolder>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = req.name.trim().to_string();
    limits::required("Folder name", &name, limits::NAME)?;
    let id = state.db.with(|conn| -> ApiResult<i64> {
        if let Some(p) = req.parent_id {
            folder_exists(conn, p)?;
        }
        conn.execute(
            "INSERT INTO folders (name, parent_id) VALUES (?1, ?2)",
            params![name, req.parent_id],
        )?;
        Ok(conn.last_insert_rowid())
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Deserialize)]
struct FolderPatch {
    name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    parent_id: Option<Option<i64>>,
}

async fn update_folder(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<FolderPatch>,
) -> ApiResult<Json<Value>> {
    let name = req.name.map(|n| n.trim().to_string());
    if let Some(n) = &name {
        limits::required("Folder name", n, limits::NAME)?;
    }
    state.db.with(|conn| -> ApiResult<()> {
        let tx = conn.transaction()?;
        let exists: Option<i64> = tx
            .query_row("SELECT id FROM folders WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        if exists.is_none() {
            return Err(ApiError::not_found());
        }
        if let Some(Some(p)) = req.parent_id {
            folder_exists(&tx, p)?;
            // Refuse a move that would make the folder its own ancestor.
            let mut cur = Some(p);
            while let Some(c) = cur {
                if c == id {
                    return Err(ApiError::invalid("A folder cannot go inside itself."));
                }
                cur = tx.query_row("SELECT parent_id FROM folders WHERE id = ?1", [c], |r| {
                    r.get(0)
                })?;
            }
        }
        if let Some(n) = &name {
            tx.execute("UPDATE folders SET name = ?1 WHERE id = ?2", params![n, id])?;
        }
        if let Some(p) = req.parent_id {
            tx.execute(
                "UPDATE folders SET parent_id = ?1 WHERE id = ?2",
                params![p, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

/// Deleting a folder keeps its notes (they become unfiled); subfolders go with it.
async fn delete_folder(
    _: Owner,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let n = state
        .db
        .with(|conn| conn.execute("DELETE FROM folders WHERE id = ?1", [id]))?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(Json(json!({ "ok": true })))
}
