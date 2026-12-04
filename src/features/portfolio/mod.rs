//! Portfolio of finalized scripts (`stage = 'final'`, `in_portfolio = 1`).
//! Removal goes through `scripts` at `POST /api/scripts/{id}/portfolio`; the
//! open, print and export links point at routes owned by `scripts` and `editor`.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use rusqlite::Connection;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::{ApiResult, PageResult};
use crate::core::fountain::{self, Form};
use crate::core::page::{render, Page};
use crate::core::paging::{self, Cursor, PageQuery};
use crate::core::time;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/portfolio", get(sketch_portfolio))
        .route("/sketch/portfolio/more", get(portfolio_more))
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
    /// A bit: read as regular text.
    bit: bool,
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        word.to_string()
    } else {
        format!("{word}s")
    }
}

/// Portfolio entries per page (issue #85), and the most a client may ask for.
const PAGE: i64 = 30;
const MAX: i64 = 100;

/// One page of the portfolio, newest finalized first (undated last), keyset on
/// `(ifnull(finalized_day, ''), id)`.
fn load_list(
    conn: &Connection,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<Entry>, Option<String>)> {
    let (day, id) = after.map_or(("~".to_string(), i64::MAX), |c| {
        (c.key(0).to_string(), c.id)
    });
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT s.id, s.title, s.finalized_day, CASE WHEN s.pages IS NULL THEN s.body END,
            (SELECT count(*) FROM script_days d WHERE d.script_id = s.id), s.is_bit, s.pages
         FROM scripts s WHERE {WHERE} AND (ifnull(s.finalized_day, ''), s.id) < (?1, ?2)
         ORDER BY s.finalized_day DESC, s.id DESC LIMIT ?3"
    ))?;
    let mut rows: Vec<(String, Entry)> = stmt
        .query_map(rusqlite::params![day, id, limit + 1], |r| {
            let finalized: Option<String> = r.get(2)?;
            let body: Option<String> = r.get(3)?;
            let bit: bool = r.get(5)?;
            let pages = Form::pages_or_count(r.get(6)?, bit, body.as_deref());
            let days: i64 = r.get(4)?;
            Ok((
                finalized.clone().unwrap_or_default(),
                Entry {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    finalized: finalized
                        .map(|d| format!("finalized {}", time::fmt_day(&d)))
                        .unwrap_or_default(),
                    pages_label: format!("{pages} {}", plural(pages, "page")),
                    days_label: format!("{days} {}", plural(days as usize, "day")),
                    bit,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let more = paging::trim(&mut rows, limit);
    let next = match rows.last() {
        Some((d, e)) if more => Some(paging::more_url(
            "/sketch/portfolio/more",
            &[],
            &Cursor::of(&[d], e.id),
        )),
        _ => None,
    };
    Ok((rows.into_iter().map(|(_, e)| e).collect(), next))
}

#[derive(Template)]
#[template(path = "portfolio/more.html")]
struct MoreTpl {
    entries: Vec<Entry>,
    more: Option<String>,
}

/// `GET /sketch/portfolio/more?after=…`: the next portfolio entries (HTML).
async fn portfolio_more(
    _: Owner,
    State(st): State<AppState>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    let limit = p.limit(PAGE, MAX);
    let (entries, more) = st
        .db
        .with(|conn| load_list(conn, p.cursor().as_ref(), limit))?;
    Ok(Html(MoreTpl { entries, more }.render()?).into_response())
}

/// `(entry, body)` for one portfolio script, or `QueryReturnedNoRows` (404).
fn load_one(conn: &Connection, id: i64) -> rusqlite::Result<(Entry, String)> {
    conn.query_row(
        &format!("SELECT s.id, s.title, s.finalized_day, s.body, s.is_bit FROM scripts s WHERE s.id = ?1 AND {WHERE}"),
        [id],
        |r| {
            let finalized: Option<String> = r.get(2)?;
            let body: String = r.get(3)?;
            let bit: bool = r.get(4)?;
            let pages = Form::of(bit).page_count(&body);
            let entry = Entry {
                id: r.get(0)?,
                title: r.get(1)?,
                finalized: finalized
                    .map(|d| format!("finalized {}", time::fmt_day(&d)))
                    .unwrap_or_default(),
                pages_label: format!("{pages} {}", plural(pages, "page")),
                days_label: String::new(),
                bit,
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
    more: Option<String>,
}

#[derive(Template)]
#[template(path = "portfolio/read.html")]
struct ReadTpl {
    page: Page,
    e: Entry,
    body_html: String,
}

async fn sketch_portfolio(_: Owner, page: Page, State(st): State<AppState>) -> PageResult {
    let (entries, more) = st.db.with(|conn| load_list(conn, None, PAGE))?;
    render(&IndexTpl {
        page: page.at("/sketch/portfolio", "Portfolio"),
        entries,
        more,
    })
}

async fn sketch_portfolio_id(
    _: Owner,
    page: Page,
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> PageResult {
    let (e, body) = st.db.with(|conn| load_one(conn, id))?;
    let body_html = fountain::render_html(
        &Form::of(e.bit).parse(&body),
        fountain::RenderOpts::default(),
    );
    let title = e.title.clone();
    render(&ReadTpl {
        page: page.at("/sketch/portfolio", title),
        e,
        body_html,
    })
}
