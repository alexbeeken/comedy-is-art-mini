//! Reading side of the calendar: month grid, day detail, routine rows.

use std::collections::HashMap;

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Utc};
use rusqlite::Connection;

use crate::core::paging::{self, Cursor};
use crate::core::time;

pub const FOCI: [(&str, &str); 4] = [
    ("standup", "Stand-up"),
    ("sketch", "Sketch"),
    ("improv", "Improv"),
    ("none", "No focus"),
];
pub const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

pub fn focus_label(focus: &str) -> &'static str {
    FOCI.iter()
        .find(|(k, _)| *k == focus)
        .map_or("No focus", |(_, l)| l)
}

fn focus_index(focus: &str) -> usize {
    FOCI.iter().position(|(k, _)| *k == focus).unwrap_or(3)
}

// ------------------------------------------------------------------ dates

pub fn month_start(d: NaiveDate) -> NaiveDate {
    d.with_day(1).expect("day 1 exists")
}

/// `2026-12` → 2026-12-01.
pub fn parse_month(s: &str) -> Option<NaiveDate> {
    let (y, m) = s.split_once('-')?;
    if y.len() != 4 || m.len() != 2 {
        return None;
    }
    NaiveDate::from_ymd_opt(y.parse().ok()?, m.parse().ok()?, 1)
}

fn month_key(first: NaiveDate) -> String {
    first.format("%Y-%m").to_string()
}

fn next_month(first: NaiveDate) -> NaiveDate {
    (first + Duration::days(31)).with_day(1).expect("day 1")
}

fn prev_month(first: NaiveDate) -> NaiveDate {
    month_start(first - Duration::days(1))
}

/// The Sunday-first grid covering the month: first Sunday on or before the 1st, last
/// Saturday on or after the month's last day.
pub fn grid_range(first: NaiveDate) -> (NaiveDate, NaiveDate) {
    let last = next_month(first) - Duration::days(1);
    let start = first - Duration::days(i64::from(first.weekday().num_days_from_sunday()));
    let end = last + Duration::days(i64::from(6 - last.weekday().num_days_from_sunday()));
    (start, end)
}

fn local_hhmm(ts: &str) -> String {
    time::parse_utc(ts)
        .map(|t: DateTime<Utc>| t.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

fn hours_minutes(minutes: i64) -> String {
    if minutes >= 60 {
        format!("{} h {} min", minutes / 60, minutes % 60)
    } else {
        format!("{minutes} min")
    }
}

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

// ------------------------------------------------------------------ month

pub struct Seg {
    pub focus: &'static str,
    pub label: &'static str,
    pub w: i64,
}

pub struct Ev {
    pub label: String,
    pub plan: bool,
    pub perf: bool,
}

/// One badge in a day's cell: how many of something were written or moved that day.
pub struct Tally {
    /// `observation`, `joke`, `pitch` or `movement` (the badge's `data-variant`).
    pub kind: &'static str,
    pub n: i64,
    /// The word beside the number on wide screens ("obs", "jokes", "pitches", "moved").
    pub word: &'static str,
    /// One letter for narrow cells ("O", "J", "P", "M").
    pub short: &'static str,
    /// The full sentence, for the tooltip and screen readers.
    pub title: String,
}

/// What the four tallies are, in the order they show.
const TALLIES: [(&str, &str, &str, &str); 4] = [
    ("observation", "O", "Observations", "obs"),
    ("joke", "J", "Jokes", "jokes"),
    ("pitch", "P", "Pitches", "pitches"),
    ("movement", "M", "Movement", "moved"),
];

fn tally_title(kind: &str, n: i64) -> String {
    match kind {
        "observation" => format!("{} written", plural(n, "observation", "observations")),
        "joke" => format!("{} written", plural(n, "joke", "jokes")),
        "pitch" => format!("{} written", plural(n, "pitch", "pitches")),
        _ => format!(
            "Movement: {} moved to a new column",
            plural(n, "card", "cards")
        ),
    }
}

fn tally_word(kind: &str, n: i64) -> &'static str {
    match (kind, n) {
        ("observation", _) => "obs",
        ("joke", 1) => "joke",
        ("joke", _) => "jokes",
        ("pitch", 1) => "pitch",
        ("pitch", _) => "pitches",
        _ => "moved",
    }
}

fn tallies(per: [i64; 4]) -> Vec<Tally> {
    TALLIES
        .iter()
        .zip(per)
        .filter(|(_, n)| *n > 0)
        .map(|((kind, short, _, _), n)| Tally {
            kind,
            n,
            word: tally_word(kind, n),
            short,
            title: tally_title(kind, n),
        })
        .collect()
}

/// Per day in `[a, b]`: observations, jokes and pitches written, and cards moved to a new
/// column. Written counts come from the cards themselves (archived ones included: they
/// were still written that day); movement from `card_moves`. Three grouped queries over
/// the grid's six weeks, each on an index by day.
fn day_tallies(conn: &Connection, a: &str, b: &str) -> rusqlite::Result<HashMap<String, [i64; 4]>> {
    let mut out: HashMap<String, [i64; 4]> = HashMap::new();
    let mut stmt = conn.prepare_cached(
        "SELECT day, CASE kind WHEN 'joke' THEN 1 ELSE 0 END, count(*) FROM stickies
          WHERE day BETWEEN ?1 AND ?2 GROUP BY 1, 2
         UNION ALL
         SELECT pitch_day, 2, count(*) FROM scripts
          WHERE pitch_day BETWEEN ?1 AND ?2 GROUP BY 1
         UNION ALL
         SELECT day, 3, count(*) FROM card_moves WHERE day BETWEEN ?1 AND ?2 GROUP BY 1",
    )?;
    let rows = stmt.query_map([a, b], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    for row in rows {
        let (day, i, n) = row?;
        out.entry(day).or_default()[i.clamp(0, 3) as usize] += n;
    }
    Ok(out)
}

pub struct Cell {
    pub day: String,
    pub num: u32,
    pub href: String,
    pub out: bool,
    pub today: bool,
    pub goal: bool,
    pub sel: bool,
    pub minutes: i64,
    pub bar_title: String,
    pub segs: Vec<Seg>,
    pub tallies: Vec<Tally>,
    pub events: Vec<Ev>,
}

pub struct LegendItem {
    pub focus: &'static str,
    pub label: &'static str,
    pub total: String,
}

pub struct Month {
    pub title: String,
    pub key: String,
    pub prev_key: String,
    pub next_key: String,
    pub prev_name: String,
    pub next_name: String,
    pub summary: String,
    pub legend: Vec<LegendItem>,
    /// The month's totals of the four tallies, which is also the key to the badges.
    pub tally_legend: Vec<Tally>,
    pub cells: Vec<Cell>,
}

struct EventRow {
    day: String,
    kind: String,
    title: String,
    planned: bool,
    start_time: Option<String>,
}

struct RoutineRow {
    weekday: u32,
    start_time: Option<String>,
    title: String,
}

fn session_seconds(seconds: Option<i64>, started: &str, heartbeat: &str) -> i64 {
    if let Some(s) = seconds {
        return s.max(0);
    }
    match (time::parse_utc(started), time::parse_utc(heartbeat)) {
        (Some(a), Some(b)) => (b - a).num_seconds().max(0),
        _ => 0,
    }
}

fn event_label(start_time: &Option<String>, title: &str) -> String {
    match start_time {
        Some(t) if !t.is_empty() => format!("{t} {title}"),
        _ => title.to_string(),
    }
}

pub fn build_month(
    conn: &Connection,
    first: NaiveDate,
    today: NaiveDate,
    goal_minutes: u32,
    selected: Option<NaiveDate>,
) -> rusqlite::Result<Month> {
    let (start, end) = grid_range(first);
    let (a, b) = (
        start.format("%Y-%m-%d").to_string(),
        end.format("%Y-%m-%d").to_string(),
    );

    // seconds per day per focus: one aggregate row per (day, focus) in the grid's 6 weeks
    let mut secs: HashMap<String, [i64; 4]> = HashMap::new();
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT day, focus, SUM({SESSION_SECS}) FROM timer_sessions
         WHERE day BETWEEN ?1 AND ?2 GROUP BY day, focus"
    ))?;
    let rows = stmt.query_map([&a, &b], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    for row in rows {
        let (day, focus, s) = row?;
        secs.entry(day).or_default()[focus_index(&focus)] += s;
    }

    let written = day_tallies(conn, &a, &b)?;
    let mut tally_totals = [0i64; 4];

    // Events in the grid's 6 weeks (at most MAX_EVENTS_PER_DAY a day, see api.rs).
    let mut events: HashMap<String, Vec<EventRow>> = HashMap::new();
    let mut stmt = conn.prepare(&format!(
        "SELECT day, kind, title, planned, start_time FROM events
         WHERE day BETWEEN ?1 AND ?2 ORDER BY ifnull(start_time, '99:99'), id
         LIMIT {}",
        43 * MAX_EVENTS_PER_DAY
    ))?;
    let rows = stmt.query_map([&a, &b], |r| {
        Ok(EventRow {
            day: r.get(0)?,
            kind: r.get(1)?,
            title: r.get(2)?,
            planned: r.get::<_, i64>(3)? != 0,
            start_time: r.get(4)?,
        })
    })?;
    for row in rows {
        let row = row?;
        events.entry(row.day.clone()).or_default().push(row);
    }

    let mut stmt = conn.prepare(&format!(
        "SELECT weekday, start_time, title FROM routine ORDER BY ifnull(start_time, '99:99'), id
         LIMIT {MAX_ROUTINE}"
    ))?;
    let routine: Vec<RoutineRow> = stmt
        .query_map([], |r| {
            Ok(RoutineRow {
                weekday: r.get(0)?,
                start_time: r.get(1)?,
                title: r.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()?;

    let goal_secs = i64::from(goal_minutes) * 60;
    let mut cells = Vec::new();
    let mut wrote_days = 0;
    let mut month_days = 0;
    let mut goal_days = 0;
    let mut performances = 0;
    let mut totals = [0i64; 4];

    let mut d = start;
    while d <= end {
        let key = d.format("%Y-%m-%d").to_string();
        let in_month = d.month() == first.month() && d.year() == first.year();
        let per = secs.get(&key).copied().unwrap_or_default();
        let total: i64 = per.iter().sum();
        let is_goal = total > 0 && total >= goal_secs;

        let mut evs = Vec::new();
        for e in events.get(&key).into_iter().flatten() {
            evs.push(Ev {
                label: event_label(&e.start_time, &e.title),
                plan: e.planned,
                perf: e.kind == "performing",
            });
            if in_month && e.kind == "performing" && !e.planned {
                performances += 1;
            }
        }
        if d >= today {
            for r in routine
                .iter()
                .filter(|r| r.weekday == d.weekday().num_days_from_sunday())
            {
                evs.push(Ev {
                    label: event_label(&r.start_time, &r.title),
                    plan: true,
                    perf: false,
                });
            }
        }

        if in_month {
            if d <= today {
                month_days += 1;
            }
            if total > 0 {
                wrote_days += 1;
            }
            if is_goal {
                goal_days += 1;
            }
            for (t, s) in totals.iter_mut().zip(per) {
                *t += s;
            }
        }
        let day_tally = written.get(&key).copied().unwrap_or_default();
        if in_month {
            for (t, n) in tally_totals.iter_mut().zip(day_tally) {
                *t += n;
            }
        }

        let scale = total.max(3600);
        let segs = FOCI
            .iter()
            .enumerate()
            .filter(|(i, _)| per[*i] > 0)
            .map(|(i, (focus, label))| Seg {
                focus,
                label,
                w: per[i] * 100 / scale,
            })
            .collect();
        let minutes = (total + 30) / 60;
        cells.push(Cell {
            href: format!("/calendar?month={}&day={key}", month_key(first)),
            num: d.day(),
            out: !in_month,
            today: d == today,
            goal: is_goal,
            sel: selected == Some(d),
            minutes,
            bar_title: format!("{minutes} min"),
            segs,
            tallies: tallies(day_tally),
            events: evs,
            day: key,
        });
        d += Duration::days(1);
    }

    let total_min: i64 = totals.iter().sum::<i64>() / 60;
    let summary = format!(
        "Wrote on {wrote_days} of {month_days} days · hit goal on {goal_days} · {} in total · {}",
        hours_minutes(total_min),
        plural(performances, "performance", "performances"),
    );
    let legend = FOCI
        .iter()
        .enumerate()
        .map(|(i, (focus, label))| LegendItem {
            focus,
            label,
            total: hours_minutes(totals[i] / 60),
        })
        .collect();
    let (prev, next) = (prev_month(first), next_month(first));
    Ok(Month {
        title: first.format("%B %Y").to_string(),
        key: month_key(first),
        prev_key: month_key(prev),
        next_key: month_key(next),
        prev_name: prev.format("%B").to_string(),
        next_name: next.format("%B").to_string(),
        summary,
        legend,
        tally_legend: TALLIES
            .iter()
            .zip(tally_totals)
            .map(|((kind, short, name, _), n)| Tally {
                kind,
                n,
                word: name,
                short,
                title: tally_title(kind, n),
            })
            .collect(),
        cells,
    })
}

// ------------------------------------------------------------------ forms

pub struct EventForm {
    /// 0 for the "new" forms.
    pub id: i64,
    pub kind: String,
    pub day: String,
    pub title: String,
    pub minutes: String,
    pub focus: String,
    pub notes: String,
    pub planned: bool,
    pub start_time: String,
    pub summary: String,
    /// Opened with values from the query string (for example from a set's stage view).
    pub prefilled: bool,
}

impl EventForm {
    pub fn blank(kind: &str, day: NaiveDate, today: NaiveDate) -> EventForm {
        EventForm {
            id: 0,
            kind: kind.to_string(),
            day: day.format("%Y-%m-%d").to_string(),
            title: String::new(),
            minutes: String::new(),
            focus: "none".into(),
            notes: String::new(),
            planned: day > today,
            start_time: String::new(),
            summary: String::new(),
            prefilled: false,
        }
    }

    pub fn focus_options(&self) -> Vec<(&'static str, &'static str, bool)> {
        FOCI.iter()
            .map(|(k, l)| (*k, *l, *k == self.focus))
            .collect()
    }

    pub fn kind_label(&self) -> &'static str {
        if self.kind == "performing" {
            "performing"
        } else {
            "writing"
        }
    }
}

pub struct RoutineForm {
    pub id: i64,
    pub weekday: i64,
    pub start_time: String,
    pub title: String,
    pub minutes: String,
    pub focus: String,
}

impl RoutineForm {
    pub fn blank() -> RoutineForm {
        RoutineForm {
            id: 0,
            weekday: 1,
            start_time: String::new(),
            title: String::new(),
            minutes: "30".into(),
            focus: "none".into(),
        }
    }

    pub fn weekday_options(&self) -> Vec<(i64, &'static str, bool)> {
        WEEKDAYS
            .iter()
            .enumerate()
            .map(|(i, n)| (i as i64, *n, i as i64 == self.weekday))
            .collect()
    }

    pub fn focus_options(&self) -> Vec<(&'static str, &'static str, bool)> {
        FOCI.iter()
            .map(|(k, l)| (*k, *l, *k == self.focus))
            .collect()
    }
}

pub fn routine_rows(conn: &Connection) -> rusqlite::Result<Vec<RoutineForm>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, weekday, start_time, title, minutes, focus FROM routine
         ORDER BY weekday, ifnull(start_time, '99:99'), id LIMIT {MAX_ROUTINE}"
    ))?;
    let rows = stmt.query_map([], |r| {
        Ok(RoutineForm {
            id: r.get(0)?,
            weekday: r.get(1)?,
            start_time: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            title: r.get(3)?,
            minutes: r.get::<_, i64>(4)?.to_string(),
            focus: r.get(5)?,
        })
    })?;
    rows.collect()
}

// ------------------------------------------------------------------ day detail

pub struct SessionRow {
    pub start: String,
    pub end: String,
    pub focus: &'static str,
    pub label: &'static str,
    pub minutes: i64,
}

pub struct RoutineItem {
    pub time: String,
    pub title: String,
    pub minutes: i64,
    pub label: &'static str,
}

pub struct DayDetail {
    pub day: String,
    pub day_fmt: String,
    pub sessions: Vec<SessionRow>,
    /// Show more for the day's later sessions.
    pub more: Option<String>,
    pub session_minutes: i64,
    pub touched: Vec<String>,
    pub events: Vec<EventForm>,
    pub routine: Vec<RoutineItem>,
}

/// One sentence per activity kind, e.g. 7 × `sticky_added` → "7 stickies added to Ideas".
pub fn activity_sentence(kind: &str, n: i64) -> Option<String> {
    Some(match kind {
        "sticky_added" => format!("{} added to Ideas", plural(n, "sticky", "stickies")),
        "joke_tightened" => format!("{} moved to Tightened", plural(n, "joke", "jokes")),
        "pitch_added" => format!("{} added", plural(n, "pitch", "pitches")),
        "script_started" => format!("{} started", plural(n, "script", "scripts")),
        "script_edited" => format!("{} edited", plural(n, "script", "scripts")),
        "script_finalized" => format!("{} finalized", plural(n, "script", "scripts")),
        "answer_saved" => format!("{} saved", plural(n, "answer", "answers")),
        "tape_note_added" => format!("{} added to tape", plural(n, "note", "notes")),
        "memorized" => format!("{} memorized", plural(n, "sketch", "sketches")),
        _ => return None,
    })
}

const ACTIVITY_ORDER: [&str; 9] = [
    "sticky_added",
    "joke_tightened",
    "pitch_added",
    "script_started",
    "script_edited",
    "script_finalized",
    "answer_saved",
    "tape_note_added",
    "memorized",
];

/// A session's seconds in SQL, as `session_seconds` computes them.
const SESSION_SECS: &str = "CASE WHEN seconds IS NOT NULL THEN max(seconds, 0)
     ELSE max(0, coalesce(unixepoch(last_heartbeat_at) - unixepoch(started_at), 0)) END";

/// Sessions listed in a day's detail before Show more, and the most a client may ask for.
pub const DAY_SESSIONS: i64 = 50;
pub const DAY_SESSIONS_MAX: i64 = 200;
/// Events a day may hold (creating more is refused), so a day's list is bounded.
pub const MAX_EVENTS_PER_DAY: i64 = 100;
/// Rows the weekly routine may hold (creating more is refused).
pub const MAX_ROUTINE: i64 = 200;

/// One page of a day's timer sessions in start order, after the cursor.
pub fn day_sessions(
    conn: &Connection,
    key: &str,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<SessionRow>, Option<String>)> {
    let (at, id) = after.map_or((String::new(), i64::MIN), |c| (c.key(0).to_string(), c.id));
    let mut stmt = conn.prepare_cached(
        "SELECT focus, seconds, started_at, ended_at, last_heartbeat_at, id FROM timer_sessions
         WHERE day = ?1 AND (started_at > ?2 OR (started_at = ?2 AND id > ?3))
         ORDER BY started_at, id LIMIT ?4",
    )?;
    let mut rows: Vec<(String, i64, SessionRow)> = stmt
        .query_map(rusqlite::params![key, at, id, limit + 1], |r| {
            let focus: String = r.get(0)?;
            let started: String = r.get(2)?;
            let ended: Option<String> = r.get(3)?;
            let hb: String = r.get(4)?;
            let secs = session_seconds(r.get(1)?, &started, &hb);
            let end = ended.clone().unwrap_or_else(|| hb.clone());
            Ok((
                started.clone(),
                r.get(5)?,
                SessionRow {
                    start: local_hhmm(&started),
                    end: local_hhmm(&end),
                    focus: FOCI[focus_index(&focus)].0,
                    label: focus_label(&focus),
                    minutes: (secs + 30) / 60,
                },
            ))
        })?
        .collect::<Result<_, _>>()?;
    let more = paging::trim(&mut rows, limit);
    let next = match rows.last() {
        Some((at, id, _)) if more => Some(paging::more_url(
            &format!("/calendar/day/{key}/sessions"),
            &[],
            &Cursor::of(&[at], *id),
        )),
        _ => None,
    };
    Ok((rows.into_iter().map(|(_, _, s)| s).collect(), next))
}

pub fn build_day(
    conn: &Connection,
    day: NaiveDate,
    today: NaiveDate,
) -> rusqlite::Result<DayDetail> {
    let key = day.format("%Y-%m-%d").to_string();

    let (sessions, sessions_more) = day_sessions(conn, &key, None, DAY_SESSIONS)?;
    // The day's total over every session, not only the ones listed.
    let session_minutes: i64 = conn.query_row(
        &format!("SELECT coalesce(SUM(({SESSION_SECS} + 30) / 60), 0) FROM timer_sessions WHERE day = ?1"),
        [&key],
        |r| r.get(0),
    )?;

    let mut stmt =
        conn.prepare("SELECT kind, count(*) FROM activity WHERE day = ?1 GROUP BY kind")?;
    let counts: HashMap<String, i64> = stmt
        .query_map([&key], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut touched: Vec<String> = ACTIVITY_ORDER
        .iter()
        .filter_map(|k| counts.get(*k).and_then(|n| activity_sentence(k, *n)))
        .collect();
    let moves: i64 = conn.query_row(
        "SELECT count(*) FROM card_moves WHERE day = ?1",
        [&key],
        |r| r.get(0),
    )?;
    if moves > 0 {
        touched.push(tally_title("movement", moves));
    }

    let mut stmt = conn.prepare(&format!(
        "SELECT id, kind, title, minutes, focus, notes, planned, start_time FROM events
         WHERE day = ?1 ORDER BY ifnull(start_time, '99:99'), id LIMIT {MAX_EVENTS_PER_DAY}"
    ))?;
    let events: Vec<EventForm> = stmt
        .query_map([&key], |r| {
            let kind: String = r.get(1)?;
            let title: String = r.get(2)?;
            let minutes: Option<i64> = r.get(3)?;
            let planned = r.get::<_, i64>(6)? != 0;
            let start_time: Option<String> = r.get(7)?;
            let mut summary = format!(
                "{}{} · {}",
                if kind == "performing" {
                    "Performing"
                } else {
                    "Writing"
                },
                if planned { " (planned)" } else { "" },
                event_label(&start_time, &title),
            );
            if let Some(m) = minutes {
                summary.push_str(&format!(" · {m} min"));
            }
            Ok(EventForm {
                id: r.get(0)?,
                kind,
                day: key.clone(),
                title,
                minutes: minutes.map(|m| m.to_string()).unwrap_or_default(),
                focus: r.get(4)?,
                notes: r.get(5)?,
                planned,
                start_time: start_time.unwrap_or_default(),
                summary,
                prefilled: false,
            })
        })?
        .collect::<Result<_, _>>()?;

    let routine = if day >= today {
        let mut stmt = conn.prepare(&format!(
            "SELECT start_time, title, minutes, focus FROM routine WHERE weekday = ?1
             ORDER BY ifnull(start_time, '99:99'), id LIMIT {MAX_ROUTINE}"
        ))?;
        let rows = stmt.query_map([day.weekday().num_days_from_sunday()], |r| {
            Ok(RoutineItem {
                time: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                title: r.get(1)?,
                minutes: r.get(2)?,
                label: focus_label(&r.get::<_, String>(3)?),
            })
        })?;
        rows.collect::<Result<_, _>>()?
    } else {
        Vec::new()
    };

    Ok(DayDetail {
        day_fmt: time::fmt_day(&key),
        day: key,
        sessions,
        more: sessions_more,
        session_minutes,
        touched,
        events,
        routine,
    })
}
