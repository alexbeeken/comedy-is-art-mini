//! Sketch scripts board: three columns of stickies with day-counter badges.
//! The editor modal, `PUT /api/scripts/{id}`, print and export live in `editor`.

use askama::Template;
use axum::extract::{Path, State};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::json;

use crate::app::AppState;
use crate::core::activity::{self, Kind};
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::fountain;
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::time;

pub const STAGES: [&str; 3] = ["first", "middle", "final"];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/scripts", get(sketch_scripts))
        .route("/api/scripts", post(create))
        .route("/api/scripts/{id}/move", post(move_script))
        .route("/api/scripts/{id}/portfolio", post(portfolio))
        .route("/api/scripts/{id}/archive", post(archive))
        .route("/api/scripts/{id}/card", get(card))
}

struct Sticky {
    id: i64,
    title: String,
    stage: String,
    /// "started 12-01-26" or "finalized 12-01-26".
    date_label: String,
    pages: usize,
    days: i64,
    in_portfolio: bool,
}

impl Sticky {
    fn is_final(&self) -> bool {
        self.stage == "final"
    }

    fn badge(&self) -> String {
        format!("{} {}", self.days, plural(self.days as usize, "day"))
    }

    fn pages_label(&self) -> String {
        format!("{} {}", self.pages, plural(self.pages, "page"))
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        word.to_string()
    } else {
        format!("{word}s")
    }
}

struct Column {
    key: &'static str,
    label: &'static str,
    stickies: Vec<Sticky>,
}

const SELECT: &str =
    "SELECT s.id, s.title, s.stage, s.first_draft_day, s.finalized_day, s.in_portfolio, s.body,
        (SELECT count(*) FROM script_days d WHERE d.script_id = s.id)
     FROM scripts s";

fn sticky_from_row(r: &rusqlite::Row) -> rusqlite::Result<Sticky> {
    let first: String = r.get(3)?;
    let finalized: Option<String> = r.get(4)?;
    let body: String = r.get(6)?;
    let date_label = match finalized {
        Some(d) => format!("finalized {}", time::fmt_day(&d)),
        None => format!("started {}", time::fmt_day(&first)),
    };
    Ok(Sticky {
        id: r.get(0)?,
        title: r.get(1)?,
        stage: r.get(2)?,
        date_label,
        pages: fountain::page_count(&fountain::parse(&body)),
        days: r.get(7)?,
        in_portfolio: r.get::<_, i64>(5)? == 1,
    })
}

fn load_one(conn: &Connection, id: i64) -> ApiResult<Sticky> {
    conn.query_row(
        &format!("{SELECT} WHERE s.id = ?1 AND s.archived_at IS NULL"),
        [id],
        sticky_from_row,
    )
    .map_err(ApiError::from)
}

fn load_board(conn: &Connection) -> rusqlite::Result<Vec<Column>> {
    let mut stmt = conn.prepare(&format!(
        "{SELECT} WHERE s.archived_at IS NULL ORDER BY s.position, s.id"
    ))?;
    let all = stmt
        .query_map([], sticky_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut cols = vec![
        Column {
            key: "first",
            label: "First draft",
            stickies: vec![],
        },
        Column {
            key: "middle",
            label: "Middle draft",
            stickies: vec![],
        },
        Column {
            key: "final",
            label: "Finalized",
            stickies: vec![],
        },
    ];
    for s in all {
        if let Some(c) = cols.iter_mut().find(|c| c.key == s.stage) {
            c.stickies.push(s);
        }
    }
    Ok(cols)
}

#[derive(Template)]
#[template(path = "scripts/board.html")]
struct BoardTpl {
    page: Page,
    columns: Vec<Column>,
}

#[derive(Template)]
#[template(path = "scripts/card.html")]
struct CardTpl {
    c: Sticky,
}

async fn sketch_scripts(_: Owner, page: Page, State(st): State<AppState>) -> PageResult {
    let columns = st.db.with(|conn| load_board(conn))?;
    render(&BoardTpl {
        page: page.at("/sketch/scripts", "Scripts"),
        columns,
    })
}

async fn card(_: Owner, State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Response> {
    let c = st.db.with(|conn| load_one(conn, id))?;
    Ok(Html(CardTpl { c }.render()?).into_response())
}

#[derive(Deserialize)]
struct NewScript {
    title: String,
}

async fn create(
    _: Owner,
    State(st): State<AppState>,
    Json(req): Json<NewScript>,
) -> ApiResult<Json<serde_json::Value>> {
    let title = req.title.trim().to_string();
    limits::required("Title", &title, limits::TITLE)?;
    let id = st.db.with(|conn| -> rusqlite::Result<i64> {
        let now = time::now_utc();
        let pos: f64 = conn.query_row(
            "SELECT COALESCE(MAX(position), 0) + 1 FROM scripts WHERE stage = 'first' AND archived_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO scripts (title, stage, position, first_draft_day, created_at, updated_at)
             VALUES (?1, 'first', ?2, ?3, ?4, ?4)",
            (&title, pos, time::today(), &now),
        )?;
        let id = conn.last_insert_rowid();
        activity::log(conn, Kind::ScriptStarted, Some(id))?;
        Ok(id)
    })?;
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
struct MoveReq {
    stage: String,
    #[serde(default)]
    before_id: Option<i64>,
}

async fn move_script(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<MoveReq>,
) -> ApiResult<Json<serde_json::Value>> {
    if !STAGES.contains(&req.stage.as_str()) {
        return Err(ApiError::invalid("Unknown stage."));
    }
    let finalized = st.db.with(|conn| -> ApiResult<Option<String>> {
        let tx = conn.transaction()?;
        let (old_stage, old_final): (String, Option<String>) = tx.query_row(
            "SELECT stage, finalized_day FROM scripts WHERE id = ?1 AND archived_at IS NULL",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // Positions of the target column without the moved sticky.
        let mut stmt = tx.prepare(
            "SELECT id, position FROM scripts
             WHERE stage = ?1 AND archived_at IS NULL AND id != ?2 ORDER BY position, id",
        )?;
        let others = stmt
            .query_map((&req.stage, id), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        let before = req
            .before_id
            .and_then(|b| others.iter().position(|(i, _)| *i == b));
        let position = match before {
            Some(0) => others[0].1 - 1.0,
            Some(i) => (others[i - 1].1 + others[i].1) / 2.0,
            None => others.last().map_or(1.0, |o| o.1 + 1.0),
        };
        let was_final = old_stage == "final";
        let now_final = req.stage == "final";
        let finalized_day = match (was_final, now_final) {
            (false, true) => Some(time::today()),
            (true, true) => old_final,
            _ => None,
        };
        tx.execute(
            "UPDATE scripts SET stage = ?1, position = ?2, finalized_day = ?3,
               in_portfolio = CASE WHEN ?4 THEN in_portfolio ELSE 0 END, updated_at = ?5
             WHERE id = ?6",
            (
                &req.stage,
                position,
                &finalized_day,
                now_final,
                time::now_utc(),
                id,
            ),
        )?;
        if !was_final && now_final {
            activity::log(&tx, Kind::ScriptFinalized, Some(id))?;
        }
        tx.commit()?;
        Ok(finalized_day)
    })?;
    Ok(Json(
        json!({ "id": id, "stage": req.stage, "finalized_day": finalized }),
    ))
}

#[derive(Deserialize)]
struct PortfolioReq {
    on: bool,
}

async fn portfolio(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<PortfolioReq>,
) -> ApiResult<Json<serde_json::Value>> {
    st.db.with(|conn| -> ApiResult<()> {
        let stage: Option<String> = conn
            .query_row(
                "SELECT stage FROM scripts WHERE id = ?1 AND archived_at IS NULL",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        match stage.as_deref() {
            None => return Err(ApiError::not_found()),
            Some("final") => {}
            Some(_) => {
                return Err(ApiError::conflict(
                    "Only finalized scripts go in the portfolio.",
                ))
            }
        }
        conn.execute(
            "UPDATE scripts SET in_portfolio = ?1, updated_at = ?2 WHERE id = ?3",
            (req.on, time::now_utc(), id),
        )?;
        Ok(())
    })?;
    Ok(Json(json!({ "id": id, "in_portfolio": req.on })))
}

async fn archive(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    let n = st.db.with(|conn| {
        let now = time::now_utc();
        conn.execute(
            "UPDATE scripts SET archived_at = ?1, updated_at = ?1 WHERE id = ?2 AND archived_at IS NULL",
            (now, id),
        )
    })?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(Json(json!({ "id": id })))
}
