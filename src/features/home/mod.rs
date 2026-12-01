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
}

fn load(conn: &rusqlite::Connection) -> rusqlite::Result<Stats> {
    let mut secs: BTreeMap<String, [i64; 4]> = BTreeMap::new();
    let now = Utc::now();
    let mut stmt =
        conn.prepare("SELECT day, focus, seconds, started_at, ended_at FROM timer_sessions")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<i64>>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
        ))
    })?;
    for row in rows {
        let (day, focus, seconds, started, ended) = row?;
        let s = if ended.is_none() {
            time::parse_utc(&started)
                .map(|t| (now - t).num_seconds().max(0))
                .unwrap_or(0)
        } else {
            seconds.unwrap_or(0).max(0)
        };
        let i = FOCUS.iter().position(|f| *f == focus).unwrap_or(3);
        secs.entry(day).or_default()[i] += s;
    }
    let mut answers = HashMap::new();
    let mut stmt = conn.prepare("SELECT day, count(*) FROM answers GROUP BY day")?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        let (d, n) = row?;
        answers.insert(d, n);
    }
    Ok(Stats { secs, answers })
}

impl Stats {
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

    /// Consecutive days with both tasks done, ending today or yesterday.
    fn streak(&self, today: NaiveDate, goal_secs: i64) -> i64 {
        let mut day = if self.both_done(today, goal_secs) {
            today
        } else {
            today - Duration::days(1)
        };
        let mut n = 0;
        while self.both_done(day, goal_secs) {
            n += 1;
            day -= Duration::days(1);
        }
        n
    }
}

fn count(conn: &rusqlite::Connection, sql: &str) -> rusqlite::Result<i64> {
    conn.query_row(sql, [], |r| r.get(0))
}

async fn index(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    let today = time::today_date();
    let goal = i64::from(page.goal_minutes);
    let goal_secs = goal * 60;
    let (stats, counts) = state.db.with(|conn| -> rusqlite::Result<_> {
        let stats = load(conn)?;
        let sticky = |col: &str| {
            count(
                conn,
                &format!(
                    "SELECT count(*) FROM stickies WHERE col = '{col}' AND archived_at IS NULL"
                ),
            )
        };
        let script = |stage: &str| {
            count(
                conn,
                &format!(
                    "SELECT count(*) FROM scripts WHERE stage = '{stage}' AND archived_at IS NULL"
                ),
            )
        };
        let counts = [
            sticky("observation")?,
            sticky("joke")?,
            sticky("tightened")?,
            count(
                conn,
                "SELECT count(*) FROM pitches WHERE archived_at IS NULL",
            )?,
            script("first")? + script("middle")?,
            script("final")?,
        ];
        Ok((stats, counts))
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
        kicker: today.format("%A").to_string(),
        date: time::fmt_day(&today_key),
        goal,
        write_so_far: format!("{}:{:02}", today_secs / 60, today_secs % 60),
        write_pct: (today_secs * 100 / goal_secs.max(1)).min(100),
        write_done: today_secs >= goal_secs,
        answered,
        answers_pct: (answered * 100 / QUESTION_GOAL).min(100),
        answers_done: answered >= QUESTION_GOAL,
        streak: stats.streak(today, goal_secs),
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
