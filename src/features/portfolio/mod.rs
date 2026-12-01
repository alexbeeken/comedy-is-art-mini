//! Portfolio of finalized scripts (`stage = 'final'`, `in_portfolio = 1`).
//! Removal goes through `scripts` at `POST /api/scripts/{id}/portfolio`; the
//! open, print and export links point at routes owned by `scripts` and `editor`.

use askama::Template;
use axum::extract::{Path, State};
use axum::routing::get;
use axum::Router;
use rusqlite::Connection;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::PageResult;
use crate::core::fountain;
use crate::core::page::{render, Page};
use crate::core::time;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/portfolio", get(sketch_portfolio))
        .route("/sketch/portfolio/{id}", get(sketch_portfolio_id))
}

/// Rows shown by the portfolio. Archived, unflagged and non-final scripts never match.
const WHERE: &str = "s.stage = 'final' AND s.in_portfolio = 1 AND s.archived_at IS NULL";

struct Entry {
    id: i64,
    title: String,
    /// "finalized 12-01-26", or empty when the day is unknown.
    finalized: String,
    pages_label: String,
    days_label: String,
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        word.to_string()
    } else {
        format!("{word}s")
    }
}

fn load_list(conn: &Connection) -> rusqlite::Result<Vec<Entry>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT s.id, s.title, s.finalized_day, s.body,
            (SELECT count(*) FROM script_days d WHERE d.script_id = s.id)
         FROM scripts s WHERE {WHERE}
         ORDER BY s.finalized_day DESC, s.id DESC"
    ))?;
    let rows = stmt.query_map([], |r| {
        let finalized: Option<String> = r.get(2)?;
        let body: String = r.get(3)?;
        let pages = fountain::page_count(&fountain::parse(&body));
        let days: i64 = r.get(4)?;
        Ok(Entry {
            id: r.get(0)?,
            title: r.get(1)?,
            finalized: finalized
                .map(|d| format!("finalized {}", time::fmt_day(&d)))
                .unwrap_or_default(),
            pages_label: format!("{pages} {}", plural(pages, "page")),
            days_label: format!("{days} {}", plural(days as usize, "day")),
        })
    })?;
    rows.collect()
}

/// `(entry, body)` for one portfolio script, or `QueryReturnedNoRows` (404).
fn load_one(conn: &Connection, id: i64) -> rusqlite::Result<(Entry, String)> {
    conn.query_row(
        &format!("SELECT s.id, s.title, s.finalized_day, s.body FROM scripts s WHERE s.id = ?1 AND {WHERE}"),
        [id],
        |r| {
            let finalized: Option<String> = r.get(2)?;
            let body: String = r.get(3)?;
            let pages = fountain::page_count(&fountain::parse(&body));
            let entry = Entry {
                id: r.get(0)?,
                title: r.get(1)?,
                finalized: finalized
                    .map(|d| format!("finalized {}", time::fmt_day(&d)))
                    .unwrap_or_default(),
                pages_label: format!("{pages} {}", plural(pages, "page")),
                days_label: String::new(),
            };
            Ok((entry, body))
        },
    )
}

#[derive(Template)]
#[template(path = "portfolio/index.html")]
struct IndexTpl {
    page: Page,
    entries: Vec<Entry>,
}

#[derive(Template)]
#[template(path = "portfolio/read.html")]
struct ReadTpl {
    page: Page,
    e: Entry,
    body_html: String,
}

async fn sketch_portfolio(_: Owner, page: Page, State(st): State<AppState>) -> PageResult {
    let entries = st.db.with(|conn| load_list(conn))?;
    render(&IndexTpl {
        page: page.at("/sketch/portfolio", "Portfolio"),
        entries,
    })
}

async fn sketch_portfolio_id(
    _: Owner,
    page: Page,
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> PageResult {
    let (e, body) = st.db.with(|conn| load_one(conn, id))?;
    let body_html = fountain::render_html(&fountain::parse(&body), fountain::RenderOpts::default());
    let title = e.title.clone();
    render(&ReadTpl {
        page: page.at("/sketch/portfolio", title),
        e,
        body_html,
    })
}
