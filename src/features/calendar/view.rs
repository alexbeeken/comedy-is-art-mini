//! Reading side of the calendar: month grid, day detail, routine rows.

use std::collections::{HashMap, HashSet};

use chrono::{Datelike, Duration, NaiveDate};
use rusqlite::Connection;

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

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

// ------------------------------------------------------------------ month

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
    /// What it counts ("Observations", "Jokes", "Pitches", "Movement"), shown in the legend.
    pub word: &'static str,
    /// One letter ("O", "J", "P", "M") for themes that cannot tell the kinds apart by colour.
    pub short: &'static str,
    /// The full sentence, for the tooltip and screen readers.
    pub title: String,
}

/// What the four tallies are, in the order they show: each keeps its place in a cell
/// (coral, yellow, blue, purple), so a kind with nothing that day leaves its place empty.
const TALLIES: [(&str, &str, &str); 4] = [
    ("joke", "J", "Jokes"),
    ("observation", "O", "Observations"),
    ("pitch", "P", "Pitches"),
    ("movement", "M", "Movement"),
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

fn tallies(per: [i64; 4]) -> Vec<Tally> {
    TALLIES
        .iter()
        .zip(per)
        .filter(|_| per.iter().any(|n| *n > 0))
        .map(|((kind, short, name), n)| Tally {
            kind,
            n,
            word: name,
            short,
            title: tally_title(kind, n),
        })
        .collect()
}

/// The days in `[a, b]` whose journal page has something written on it (a body that is not
/// blank once trimmed). Blank pages and days with no row are left out.
fn journal_days(conn: &Connection, a: &str, b: &str) -> rusqlite::Result<HashSet<String>> {
    let mut stmt =
        conn.prepare_cached("SELECT day, body FROM journal_entries WHERE day BETWEEN ?1 AND ?2")?;
    let rows = stmt.query_map([a, b], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out = HashSet::new();
    for row in rows {
        let (day, body) = row?;
        if !body.trim().is_empty() {
            out.insert(day);
        }
    }
    Ok(out)
}

/// Per day in `[a, b]`: jokes, observations and pitches written, and cards moved to a new
/// column. Written counts come from the cards themselves (archived ones included: they
/// were still written that day); movement from `card_moves`. Three grouped queries over
/// the grid's six weeks, each on an index by day.
fn day_tallies(conn: &Connection, a: &str, b: &str) -> rusqlite::Result<HashMap<String, [i64; 4]>> {
    let mut out: HashMap<String, [i64; 4]> = HashMap::new();
    let mut stmt = conn.prepare_cached(
        "SELECT day, CASE kind WHEN 'joke' THEN 0 ELSE 1 END, count(*) FROM stickies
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
    pub sel: bool,
    /// The day has a journal page with something written on it (the dot in the corner).
    pub journal: bool,
    pub tallies: Vec<Tally>,
    pub events: Vec<Ev>,
}

pub struct Month {
    pub title: String,
    pub key: String,
    pub prev_key: String,
    pub next_key: String,
    pub prev_name: String,
    pub next_name: String,
    pub summary: String,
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

fn event_label(start_time: &Option<String>, title: &str) -> String {
    match start_time {
        Some(t) if !t.is_empty() => format!("{t} {title}"),
        _ => title.to_string(),
    }
}

/// The cells for `start..=end` and what they add up to. `first` is the month a grid shows
/// (days outside it are greyed and left out of the totals); `None` for a bare week, where
/// every day counts and each cell links to its own month.
struct Built {
    cells: Vec<Cell>,
    /// Jokes, observations, pitches, movement over the days that count.
    totals: [i64; 4],
    /// Days that count, up to today, and how many of them have a tally.
    days: i64,
    active_days: i64,
    performances: i64,
}

fn build_cells(
    conn: &Connection,
    start: NaiveDate,
    end: NaiveDate,
    first: Option<NaiveDate>,
    today: NaiveDate,
    selected: Option<NaiveDate>,
) -> rusqlite::Result<Built> {
    let (a, b) = (
        start.format("%Y-%m-%d").to_string(),
        end.format("%Y-%m-%d").to_string(),
    );
    let written = day_tallies(conn, &a, &b)?;
    let journal = journal_days(conn, &a, &b)?;

    // Events in the range (at most MAX_EVENTS_PER_DAY a day, see api.rs).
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

    let mut out = Built {
        cells: Vec::new(),
        totals: [0; 4],
        days: 0,
        active_days: 0,
        performances: 0,
    };
    let mut d = start;
    while d <= end {
        let key = d.format("%Y-%m-%d").to_string();
        let counts = first.is_none_or(|f| d.month() == f.month() && d.year() == f.year());

        let mut evs = Vec::new();
        for e in events.get(&key).into_iter().flatten() {
            evs.push(Ev {
                label: event_label(&e.start_time, &e.title),
                plan: e.planned,
                perf: e.kind == "performing",
            });
            if counts && e.kind == "performing" && !e.planned {
                out.performances += 1;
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

        let day_tally = written.get(&key).copied().unwrap_or_default();
        if counts {
            if d <= today {
                out.days += 1;
            }
            if day_tally.iter().any(|n| *n > 0) {
                out.active_days += 1;
            }
            for (t, n) in out.totals.iter_mut().zip(day_tally) {
                *t += n;
            }
        }
        out.cells.push(Cell {
            href: format!(
                "/calendar?month={}&day={key}",
                month_key(first.unwrap_or_else(|| month_start(d)))
            ),
            num: d.day(),
            out: !counts,
            today: d == today,
            sel: selected == Some(d),
            journal: journal.contains(&key),
            tallies: tallies(day_tally),
            events: evs,
            day: key,
        });
        d += Duration::days(1);
    }
    Ok(out)
}

/// The four totals as legend entries (also the key to the circles' colours).
fn tally_legend(totals: [i64; 4]) -> Vec<Tally> {
    TALLIES
        .iter()
        .zip(totals)
        .map(|((kind, short, name), n)| Tally {
            kind,
            n,
            word: name,
            short,
            title: tally_title(kind, n),
        })
        .collect()
}

pub fn build_month(
    conn: &Connection,
    first: NaiveDate,
    today: NaiveDate,
    selected: Option<NaiveDate>,
) -> rusqlite::Result<Month> {
    let (start, end) = grid_range(first);
    let built = build_cells(conn, start, end, Some(first), today, selected)?;
    let summary = format!(
        "Active on {} of {} · {}",
        built.active_days,
        plural(built.days, "day", "days"),
        plural(built.performances, "performance", "performances"),
    );
    let (prev, next) = (prev_month(first), next_month(first));
    Ok(Month {
        title: first.format("%B %Y").to_string(),
        key: month_key(first),
        prev_key: month_key(prev),
        next_key: month_key(next),
        prev_name: prev.format("%B").to_string(),
        next_name: next.format("%B").to_string(),
        summary,
        tally_legend: tally_legend(built.totals),
        cells: built.cells,
    })
}

/// The week (Sunday to Saturday) holding `today`, as the calendar shows it, with the
/// week's totals. Home shows this.
pub struct Week {
    pub cells: Vec<Cell>,
    pub totals: Vec<Tally>,
}

pub fn build_week(conn: &Connection, today: NaiveDate) -> rusqlite::Result<Week> {
    let start = today - Duration::days(i64::from(today.weekday().num_days_from_sunday()));
    let built = build_cells(conn, start, start + Duration::days(6), None, today, None)?;
    Ok(Week {
        cells: built.cells,
        totals: tally_legend(built.totals),
    })
}

/// Consecutive days, ending today or yesterday, on which at least one sticky (a stand-up
/// sticky or a sketch card) was created, edited or moved. Walks the active days newest
/// first and stops at the first gap, so it reads only as far back as the streak runs.
pub fn streak(conn: &Connection, today: NaiveDate) -> rusqlite::Result<i64> {
    let mut stmt = conn.prepare_cached(
        "SELECT day FROM stickies WHERE day <= ?1
         UNION SELECT pitch_day FROM scripts WHERE pitch_day <= ?1
         UNION SELECT day FROM card_moves WHERE day <= ?1
         UNION SELECT day FROM sticky_versions WHERE day <= ?1
         UNION SELECT day FROM script_days WHERE day <= ?1
         UNION SELECT day FROM note_days WHERE day <= ?1
         ORDER BY 1 DESC",
    )?;
    let mut rows = stmt.query([today.format("%Y-%m-%d").to_string()])?;
    let mut n = 0;
    let mut expect = today;
    while let Some(row) = rows.next()? {
        let Some(day) = time::parse_day(&row.get::<_, String>(0)?) else {
            continue;
        };
        // today may still be empty: the streak then ends yesterday
        if n == 0 && day == today - Duration::days(1) {
            expect = day;
        }
        if day != expect {
            break;
        }
        n += 1;
        expect = day - Duration::days(1);
    }
    Ok(n)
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

pub struct RoutineItem {
    pub time: String,
    pub title: String,
    pub minutes: i64,
    pub label: &'static str,
}

pub struct DayDetail {
    pub day: String,
    pub day_fmt: String,
    /// The day's journal page has something written on it (links to it).
    pub journal: bool,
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

/// Events a day may hold (creating more is refused), so a day's list is bounded.
pub const MAX_EVENTS_PER_DAY: i64 = 100;
/// Rows the weekly routine may hold (creating more is refused).
pub const MAX_ROUTINE: i64 = 200;

pub fn build_day(
    conn: &Connection,
    day: NaiveDate,
    today: NaiveDate,
) -> rusqlite::Result<DayDetail> {
    let key = day.format("%Y-%m-%d").to_string();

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

    let journal = journal_days(conn, &key, &key)?.contains(&key);

    Ok(DayDetail {
        day_fmt: time::fmt_day(&key),
        day: key,
        journal,
        touched,
        events,
        routine,
    })
}
