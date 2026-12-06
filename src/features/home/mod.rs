//! Home: this week from the calendar, the streak, and what is in progress.

use std::collections::HashMap;

use askama::Template;
use axum::extract::State;
use axum::routing::get;
use axum::Router;
use chrono::Utc;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::PageResult;
use crate::core::page::{render, Page};
use crate::core::time;
use crate::features::calendar::view::{self, Cell, Tally};

pub fn router() -> Router<AppState> {
    Router::new().route("/", get(index))
}

#[derive(Template)]
#[template(path = "home/index.html")]
struct Tpl {
    page: Page,
    /// Set when the backup script last reported a problem (`core::backup_status`).
    backup_warning: Option<String>,
    kicker: String,
    date: String,
    /// Days in a row with a sticky created, edited or moved (`view::streak`).
    streak: i64,
    /// This week's seven days as the calendar draws them, and the week's totals.
    cells: Vec<Cell>,
    totals: Vec<Tally>,
    observations: i64,
    jokes: i64,
    tightened: i64,
    pitches: i64,
    drafts: i64,
    finalized: i64,
}

/// Live (not archived) rows per board column; a column with no rows is absent.
fn grouped_counts(
    conn: &rusqlite::Connection,
    table: &str,
) -> rusqlite::Result<HashMap<String, i64>> {
    let sql = format!("SELECT col, count(*) FROM {table} WHERE archived_at IS NULL GROUP BY col");
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    rows.collect()
}

async fn index(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    let today = time::today_date();
    let (week, streak, counts) = state.db.with(|conn| -> rusqlite::Result<_> {
        let week = view::build_week(conn, today)?;
        let streak = view::streak(conn, today)?;
        let sticky = grouped_counts(conn, "stickies")?;
        let card = grouped_counts(conn, "scripts")?;
        let n = |m: &HashMap<String, i64>, col: &str| m.get(col).copied().unwrap_or(0);
        let counts = [
            n(&sticky, "observation"),
            n(&sticky, "joke"),
            n(&sticky, "tightened"),
            n(&card, "ideas"),
            n(&card, "legs") + n(&card, "drafts"),
            n(&card, "ready"),
        ];
        Ok((week, streak, counts))
    })?;

    render(&Tpl {
        page: page.at("/", "Home"),
        backup_warning: crate::core::backup_status::warning(&state.config.data_dir, Utc::now()),
        kicker: today.format("%A").to_string(),
        date: time::fmt_day(&time::today()),
        streak,
        cells: week.cells,
        totals: week.totals,
        observations: counts[0],
        jokes: counts[1],
        tightened: counts[2],
        pitches: counts[3],
        drafts: counts[4],
        finalized: counts[5],
    })
}
