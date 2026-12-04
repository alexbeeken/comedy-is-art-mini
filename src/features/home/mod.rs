//! Home: today's tasks and practice stats.

use std::collections::{BTreeMap, HashMap};

use askama::Template;
use axum::extract::State;
use axum::routing::get;
use axum::Router;
use chrono::{Datelike, Duration, NaiveDate, Utc};

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::PageResult;
use crate::core::page::{render, Page};
use crate::core::time;

const QUESTION_GOAL: i64 = 3;
const FOCUS: [&str; 4] = ["standup", "sketch", "improv", "none"];

pub fn router() -> Router<AppState> {
    Router::new().route("/", get(index))
}

struct DayRow {
    label: String,
    segments: Vec<(&'static str, i64)>,
    minutes: String,
}

#[derive(Template)]
#[template(path = "home/index.html")]
struct Tpl {
    page: Page,
    /// Set when the backup script last reported a problem (`core::backup_status`).
    backup_warning: Option<String>,
    kicker: String,
    date: String,
    goal: i64,
    write_so_far: String,
    write_pct: i64,
    write_done: bool,
    answered: i64,
    answers_pct: i64,
    answers_done: bool,
    streak: i64,
    week_total: String,
    month_name: String,
    month_total: String,
    days_at_goal: i64,
    days: Vec<DayRow>,
    observations: i64,
    jokes: i64,
    tightened: i64,
    pitches: i64,
    drafts: i64,
    finalized: i64,
}

fn hm(minutes: i64) -> String {
    format!("{} h {} min", minutes / 60, minutes % 60)
}

fn key(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

struct Stats {
    /// day -> seconds per focus (standup, sketch, improv, none).
    secs: BTreeMap<String, [i64; 4]>,
    answers: HashMap<String, i64>,
    /// The oldest day loaded.
    from: NaiveDate,
}

/// Days loaded per query when the streak runs back past what is loaded.
const STREAK_WINDOW: i64 = 120;

/// Per-day totals for `from..=to` only, from aggregate queries (issue #85: home never
/// loads every session or answer to count them). A running session counts up to now.
fn load(
    conn: &rusqlite::Connection,
    from: &str,
    to: &str,
    stats: &mut Stats,
) -> rusqlite::Result<()> {
    let now = Utc::now();
    let mut stmt = conn.prepare_cached(
        "SELECT day, focus, SUM(max(coalesce(seconds, 0), 0)) FROM timer_sessions
          WHERE day BETWEEN ?1 AND ?2 AND ended_at IS NOT NULL GROUP BY day, focus",
    )?;
    let rows = stmt.query_map([from, to], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    for row in rows {
        let (day, focus, s) = row?;
        let i = FOCUS.iter().position(|f| *f == focus).unwrap_or(3);
        stats.secs.entry(day).or_default()[i] += s;
    }
    // At most one session runs (indexed on ended_at IS NULL).
    let mut stmt = conn.prepare_cached(
        "SELECT day, focus, started_at FROM timer_sessions
          WHERE ended_at IS NULL AND day BETWEEN ?1 AND ?2",
    )?;
    let rows = stmt.query_map([from, to], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (day, focus, started) = row?;
        let s = time::parse_utc(&started)
            .map(|t| (now - t).num_seconds().max(0))
            .unwrap_or(0);
        let i = FOCUS.iter().position(|f| *f == focus).unwrap_or(3);
        stats.secs.entry(day).or_default()[i] += s;
    }
    let mut stmt = conn.prepare_cached(
        "SELECT day, count(*) FROM answers WHERE day BETWEEN ?1 AND ?2 GROUP BY day",
    )?;
    for row in stmt.query_map([from, to], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (d, n) = row?;
        stats.answers.insert(d, n);
    }
    Ok(())
}

impl Stats {
    /// Totals from `from` to today, enough for today, the last 7 days and this month.
    fn recent(
        conn: &rusqlite::Connection,
        from: NaiveDate,
        today: NaiveDate,
    ) -> rusqlite::Result<Stats> {
        let mut stats = Stats {
            secs: BTreeMap::new(),
            answers: HashMap::new(),
            from,
        };
        load(conn, &key(from), &key(today), &mut stats)?;
        Ok(stats)
    }

    /// Loads `STREAK_WINDOW` more days before what is loaded.
    fn extend(&mut self, conn: &rusqlite::Connection) -> rusqlite::Result<()> {
        let to = self.from - Duration::days(1);
        let from = self.from - Duration::days(STREAK_WINDOW);
        load(conn, &key(from), &key(to), self)?;
        self.from = from;
        Ok(())
    }

    fn total(&self, day: &str) -> i64 {
        self.secs.get(day).map(|a| a.iter().sum()).unwrap_or(0)
    }

    fn answered(&self, day: &str) -> i64 {
        self.answers.get(day).copied().unwrap_or(0)
    }

    fn both_done(&self, day: NaiveDate, goal_secs: i64) -> bool {
        let d = key(day);
        self.total(&d) >= goal_secs && self.answered(&d) >= QUESTION_GOAL
    }

    /// Consecutive days with both tasks done, ending today or yesterday. Loads older
    /// days a window at a time only while the streak reaches back past them.
    fn streak(
        &mut self,
        conn: &rusqlite::Connection,
        today: NaiveDate,
        goal_secs: i64,
    ) -> rusqlite::Result<i64> {
        let mut day = if self.both_done(today, goal_secs) {
            today
        } else {
            today - Duration::days(1)
        };
        let mut n = 0;
        loop {
            if day < self.from {
                // Nothing older than the first answer can count.
                let oldest: Option<String> =
                    conn.query_row("SELECT min(day) FROM answers", [], |r| r.get(0))?;
                if oldest.is_none_or(|o| key(day) < o) {
                    break;
                }
                self.extend(conn)?;
            }
            if !self.both_done(day, goal_secs) {
                break;
            }
            n += 1;
            day -= Duration::days(1);
        }
        Ok(n)
    }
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
    let goal = i64::from(page.goal_minutes);
    let goal_secs = goal * 60;
    let (stats, streak, counts) = state.db.with(|conn| -> rusqlite::Result<_> {
        let month_start = today.with_day(1).unwrap_or(today);
        let mut stats = Stats::recent(conn, month_start.min(today - Duration::days(6)), today)?;
        let streak = stats.streak(conn, today, goal_secs)?;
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
        Ok((stats, streak, counts))
    })?;

    let today_key = key(today);
    let today_secs = stats.total(&today_key);
    let answered = stats.answered(&today_key);

    let days: Vec<DayRow> = (0..7)
        .map(|i| {
            let d = key(today - Duration::days(i));
            let secs = stats.secs.get(&d).copied().unwrap_or_default();
            let total = secs.iter().sum::<i64>() / 60;
            DayRow {
                label: time::fmt_day(&d),
                segments: FOCUS
                    .iter()
                    .zip(secs)
                    .filter(|(_, s)| *s >= 60)
                    .map(|(f, s)| (*f, (s / 60 * 100 / 60).min(100)))
                    .collect(),
                minutes: if total > 0 {
                    format!("{total} min")
                } else {
                    "none".into()
                },
            }
        })
        .collect();
    let week_min: i64 = (0..7)
        .map(|i| stats.total(&key(today - Duration::days(i))) / 60)
        .sum();
    let (mut month_min, mut days_at_goal) = (0, 0);
    for day in stats.secs.keys() {
        if let Some(d) = time::parse_day(day) {
            if d.year() == today.year() && d.month() == today.month() {
                let t = stats.total(day);
                month_min += t / 60;
                if t >= goal_secs {
                    days_at_goal += 1;
                }
            }
        }
    }

    render(&Tpl {
        page: page.at("/", "Home"),
        backup_warning: crate::core::backup_status::warning(&state.config.data_dir, Utc::now()),
        kicker: today.format("%A").to_string(),
        date: time::fmt_day(&today_key),
        goal,
        write_so_far: format!("{}:{:02}", today_secs / 60, today_secs % 60),
        write_pct: (today_secs * 100 / goal_secs.max(1)).min(100),
        write_done: today_secs >= goal_secs,
        answered,
        answers_pct: (answered * 100 / QUESTION_GOAL).min(100),
        answers_done: answered >= QUESTION_GOAL,
        streak,
        week_total: hm(week_min),
        month_name: today.format("%B").to_string(),
        month_total: hm(month_min),
        days_at_goal,
        days,
        observations: counts[0],
        jokes: counts[1],
        tightened: counts[2],
        pitches: counts[3],
        drafts: counts[4],
        finalized: counts[5],
    })
}
