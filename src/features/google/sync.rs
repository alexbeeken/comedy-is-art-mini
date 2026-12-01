//! The push queue. `plan` rebuilds the wanted Google events from the current database
//! (events, routine, timer totals) and reconciles them with `google_sync`; `run_cycle`
//! sends whatever is due. The database lock is held only for short statements, never
//! across a network call.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::client::{self, Urls};
use super::secrets;
use crate::app::Config;
use crate::core::db::Db;
use crate::core::time::{fmt_utc, now_utc, parse_day, parse_utc, today_date};

pub const SECRET_CLIENT: &str = "google_client_secret";
pub const SECRET_REFRESH: &str = "google_refresh_token";
pub const SECRET_PENDING: &str = "google_oauth_pending";

/// Rows sent per cycle, so one pass stays short after a first connect.
const BATCH: i64 = 100;
const MAX_BACKOFF_SECS: i64 = 6 * 60 * 60;

/// Only one cycle runs at a time (the worker and "Sync now" can overlap).
static CYCLE: Mutex<()> = Mutex::new(());

pub fn setting(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .optional()
    .ok()
    .flatten()
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (key, value),
    )?;
    Ok(())
}

pub fn clear_setting(conn: &Connection, key: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
    Ok(())
}

/// The IANA zone name for Google: `TZ`, `/etc/timezone`, the `/etc/localtime` link, else UTC.
pub fn time_zone() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':').trim();
        if !tz.is_empty() {
            return tz.to_string();
        }
    }
    if let Ok(s) = std::fs::read_to_string("/etc/timezone") {
        if !s.trim().is_empty() {
            return s.trim().to_string();
        }
    }
    if let Ok(p) = std::fs::read_link("/etc/localtime") {
        if let Some((_, zone)) = p.to_string_lossy().split_once("zoneinfo/") {
            return zone.to_string();
        }
    }
    "UTC".into()
}

// ------------------------------------------------------------------ wanted events

fn focus_label(focus: &str) -> &'static str {
    match focus {
        "standup" => "stand-up",
        "sketch" => "sketch",
        "improv" => "improv",
        _ => "no focus",
    }
}

fn date_str(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

fn parse_time(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s, "%H:%M").ok()
}

/// Start and end for an item on `day`: timed when it has a start time, else all-day.
fn when(day: NaiveDate, start: Option<&str>, minutes: Option<i64>, tz: &str) -> (Value, Value) {
    match start.and_then(parse_time) {
        Some(t) => {
            let from = NaiveDateTime::new(day, t);
            let to = from + Duration::minutes(minutes.filter(|m| *m > 0).unwrap_or(60));
            let f = "%Y-%m-%dT%H:%M:%S";
            (
                json!({"dateTime": from.format(f).to_string(), "timeZone": tz}),
                json!({"dateTime": to.format(f).to_string(), "timeZone": tz}),
            )
        }
        None => (
            json!({"date": date_str(day)}),
            json!({"date": date_str(day + Duration::days(1))}),
        ),
    }
}

struct Want {
    kind: &'static str,
    key: String,
    payload: Value,
}

fn event_body(
    kind: &str,
    key: &str,
    summary: String,
    description: String,
    (start, end): (Value, Value),
) -> Value {
    json!({
        "status": "confirmed",
        "summary": summary,
        "description": description,
        "start": start,
        "end": end,
        "extendedProperties": {"private": {"cia": format!("{kind}:{key}")}},
    })
}

fn wanted(conn: &Connection, today: NaiveDate, tz: &str) -> rusqlite::Result<Vec<Want>> {
    let mut out = Vec::new();

    // Planned items and performances.
    let mut st = conn.prepare(
        "SELECT id, day, kind, title, minutes, focus, notes, start_time FROM events
         WHERE planned = 1 OR kind = 'performance' ORDER BY id",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<i64>>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, Option<String>>(7)?,
        ))
    })?;
    for row in rows {
        let (id, day, kind, title, minutes, focus, notes, start) = row?;
        let Some(day) = parse_day(&day) else { continue };
        let summary = if kind == "performance" {
            format!("Performance: {title}")
        } else {
            title
        };
        let mut desc = notes;
        if focus != "none" {
            if !desc.is_empty() {
                desc.push_str("\n\n");
            }
            desc.push_str(&format!("Focus: {}", focus_label(&focus)));
        }
        let key = id.to_string();
        let w = when(day, start.as_deref(), minutes, tz);
        out.push(Want {
            kind: "event",
            payload: event_body("event", &key, summary, desc, w),
            key,
        });
    }

    // Weekly routine.
    let mut st = conn.prepare(
        "SELECT id, weekday, start_time, title, minutes, focus, created_at FROM routine ORDER BY id",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
        ))
    })?;
    for row in rows {
        let (id, weekday, start, title, minutes, focus, created) = row?;
        // First occurrence on or after the day the routine row was made: stable, so the
        // payload only changes when the row does.
        let from = parse_utc(&created).map(|t| t.date_naive()).unwrap_or(today);
        let ahead = (weekday - from.weekday().num_days_from_sunday() as i64).rem_euclid(7);
        let first = from + Duration::days(ahead);
        let byday = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"][weekday.clamp(0, 6) as usize];
        let key = id.to_string();
        let mut body = event_body(
            "routine",
            &key,
            title,
            format!("Weekly routine. Focus: {}", focus_label(&focus)),
            when(first, start.as_deref(), Some(minutes), tz),
        );
        body["recurrence"] = json!([format!("RRULE:FREQ=WEEKLY;BYDAY={byday}")]);
        out.push(Want {
            kind: "routine",
            payload: body,
            key,
        });
    }

    // One summary per past day with timer minutes.
    let mut st = conn.prepare(
        "SELECT day, focus, SUM(seconds) FROM timer_sessions
         WHERE ended_at IS NOT NULL AND seconds > 0 AND day < ?1
         GROUP BY day, focus ORDER BY day,
           CASE focus WHEN 'standup' THEN 0 WHEN 'sketch' THEN 1 WHEN 'improv' THEN 2 ELSE 3 END",
    )?;
    let rows = st.query_map([date_str(today)], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    let mut days: Vec<(String, Vec<(String, i64)>)> = Vec::new();
    for row in rows {
        let (day, focus, secs) = row?;
        match days.last_mut() {
            Some((d, v)) if *d == day => v.push((focus, secs)),
            _ => days.push((day, vec![(focus, secs)])),
        }
    }
    for (day, parts) in days {
        let Some(date) = parse_day(&day) else {
            continue;
        };
        let total: i64 = parts.iter().map(|(_, s)| s).sum();
        let minutes = (total + 30) / 60;
        if minutes == 0 {
            continue;
        }
        let list: Vec<String> = parts
            .iter()
            .map(|(f, s)| ((s + 30) / 60, focus_label(f)))
            .filter(|(m, _)| *m > 0)
            .map(|(m, l)| format!("{m} {l}"))
            .collect();
        let summary = format!("Wrote {minutes} min: {}", list.join(", "));
        let mut body = event_body(
            "day",
            &day,
            summary,
            String::new(),
            when(date, None, None, tz),
        );
        body["transparency"] = json!("transparent");
        out.push(Want {
            kind: "day",
            key: day,
            payload: body,
        });
    }
    Ok(out)
}

fn hash_of(payload: &str) -> String {
    Sha256::digest(payload.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn new_event_id() -> String {
    let mut b = [0u8; 16];
    rand::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Brings `google_sync` in line with the database: new things become pending, changed
/// things pending again, things that no longer exist are marked for deletion.
pub fn plan(conn: &mut Connection, today: NaiveDate, tz: &str) -> rusqlite::Result<()> {
    let now = now_utc();
    let tx = conn.transaction()?;
    let want = wanted(&tx, today, tz)?;

    let mut have: HashMap<(String, String), (String, String, bool, i64)> = HashMap::new();
    {
        let mut st =
            tx.prepare("SELECT kind, ref, hash, state, remote, attempts FROM google_sync")?;
        let rows = st.query_map([], |r| {
            Ok((
                (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                (
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, bool>(4)?,
                    r.get::<_, i64>(5)?,
                ),
            ))
        })?;
        for row in rows {
            let (k, v) = row?;
            have.insert(k, v);
        }
    }

    for w in &want {
        let payload = w.payload.to_string();
        let hash = hash_of(&payload);
        let id = (w.kind.to_string(), w.key.clone());
        match have.remove(&id) {
            None => {
                tx.execute(
                    "INSERT INTO google_sync (kind, ref, hash, payload, gid, state, next_attempt_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?6)",
                    params![w.kind, w.key, hash, payload, new_event_id(), now],
                )?;
            }
            Some((old_hash, state, _, _)) => {
                if old_hash != hash || state == "delete" {
                    tx.execute(
                        "UPDATE google_sync SET hash = ?3, payload = ?4, state = 'pending', attempts = 0,
                           next_attempt_at = ?5, last_error = NULL, updated_at = ?5
                         WHERE kind = ?1 AND ref = ?2",
                        params![w.kind, w.key, hash, payload, now],
                    )?;
                }
            }
        }
    }

    // Whatever is left no longer exists in the app.
    for ((kind, key), (_, state, remote, attempts)) in have {
        if state == "delete" {
            continue;
        }
        if !remote && attempts == 0 {
            tx.execute(
                "DELETE FROM google_sync WHERE kind = ?1 AND ref = ?2",
                (&kind, &key),
            )?;
        } else {
            tx.execute(
                "UPDATE google_sync SET state = 'delete', attempts = 0, next_attempt_at = ?3,
                   last_error = NULL, updated_at = ?3 WHERE kind = ?1 AND ref = ?2",
                (&kind, &key, &now),
            )?;
        }
    }
    tx.commit()
}

// ------------------------------------------------------------------ sending

struct Creds {
    client_id: String,
    client_secret: String,
    refresh: String,
    calendar: Option<String>,
}

fn load_creds(conn: &Connection, key: &[u8; secrets::KEY_LEN]) -> Option<Creds> {
    Some(Creds {
        client_id: setting(conn, "google_client_id")?,
        client_secret: secrets::get(conn, key, SECRET_CLIENT)?,
        refresh: secrets::get(conn, key, SECRET_REFRESH)?,
        calendar: setting(conn, "google_calendar_id"),
    })
}

struct Row {
    kind: String,
    key: String,
    payload: String,
    gid: String,
    state: String,
    remote: bool,
    hash: String,
    attempts: i64,
}

fn due_rows(conn: &Connection, now: &str) -> rusqlite::Result<Vec<Row>> {
    let mut st = conn.prepare(
        "SELECT kind, ref, payload, gid, state, remote, hash, attempts FROM google_sync
         WHERE state != 'synced' AND next_attempt_at <= ?1
         ORDER BY next_attempt_at, kind, ref LIMIT ?2",
    )?;
    let rows = st.query_map(params![now, BATCH], |r| {
        Ok(Row {
            kind: r.get(0)?,
            key: r.get(1)?,
            payload: r.get(2)?,
            gid: r.get(3)?,
            state: r.get(4)?,
            remote: r.get(5)?,
            hash: r.get(6)?,
            attempts: r.get(7)?,
        })
    })?;
    rows.collect()
}

fn send_row(urls: &Urls, access: &str, calendar: &str, row: &Row) -> Result<(), String> {
    if row.state == "delete" {
        let r = client::delete_event(urls, access, calendar, &row.gid)?;
        return if r.ok() || r.status == 404 || r.status == 410 {
            Ok(())
        } else {
            Err(r.describe())
        };
    }
    let mut body: Value = serde_json::from_str(&row.payload).map_err(|e| e.to_string())?;
    body["id"] = json!(row.gid);
    let mut reply = if row.remote {
        client::update_event(urls, access, calendar, &row.gid, &body)?
    } else {
        client::insert_event(urls, access, calendar, &body)?
    };
    // Gone remotely (deleted in Google): create it again. Already there (a crash lost
    // our note of it): update it. Either way no duplicate, as the id is ours.
    if row.remote && matches!(reply.status, 404 | 410) {
        reply = client::insert_event(urls, access, calendar, &body)?;
    }
    if !row.remote && reply.status == 409 {
        reply = client::update_event(urls, access, calendar, &row.gid, &body)?;
    }
    if reply.ok() {
        Ok(())
    } else {
        Err(reply.describe())
    }
}

fn backoff_until(attempts: i64) -> String {
    let secs = (60i64 << (attempts - 1).clamp(0, 10)).min(MAX_BACKOFF_SECS);
    fmt_utc(chrono::Utc::now() + Duration::seconds(secs))
}

/// One pass: plan, then send what is due. `force` clears every backoff first ("Sync now").
/// Returns `Err` with a short message when the whole pass failed (the same text is saved
/// as the visible last error). A disconnected app does nothing.
pub fn run_cycle(db: &Db, config: &Config, force: bool) -> Result<(), String> {
    let _one = CYCLE.lock().unwrap_or_else(|p| p.into_inner());
    let key = secrets::load_key(&config.secret_key_path())
        .map_err(|e| format!("Cannot read secret.key: {e}"))?;
    let tz = time_zone();
    let now = now_utc();

    // Short lock: read credentials, plan, list what is due.
    let prepared = db.with(|conn| -> rusqlite::Result<_> {
        let Some(creds) = load_creds(conn, &key) else {
            return Ok(None);
        };
        plan(conn, today_date(), &tz)?;
        if force {
            conn.execute(
                "UPDATE google_sync SET next_attempt_at = ?1 WHERE state != 'synced'",
                [&now],
            )?;
        }
        Ok(Some((creds, Urls::load(conn), due_rows(conn, &now)?)))
    });
    let (creds, urls, rows) = match prepared {
        Ok(Some(p)) => p,
        Ok(None) => return Ok(()),
        Err(e) => return Err(format!("Database error: {e}")),
    };

    let outcome = push(db, &creds, &urls, &rows, &tz);
    db.with(|conn| {
        let _ = match &outcome {
            Ok(None) => {
                let _ = clear_setting(conn, "google_last_error");
                set_setting(conn, "google_last_sync", &now_utc())
            }
            Ok(Some(msg)) | Err(msg) => set_setting(conn, "google_last_error", msg),
        };
    });
    match outcome {
        Ok(None) => Ok(()),
        Ok(Some(msg)) | Err(msg) => Err(msg),
    }
}

/// No lock is held while this talks to Google. `Ok(Some(msg))` means some rows failed.
fn push(
    db: &Db,
    creds: &Creds,
    urls: &Urls,
    rows: &[Row],
    tz: &str,
) -> Result<Option<String>, String> {
    if rows.is_empty() && creds.calendar.is_some() {
        return Ok(None);
    }
    let access =
        client::refresh_access(urls, &creds.client_id, &creds.client_secret, &creds.refresh)?;
    let calendar = match &creds.calendar {
        Some(c) => c.clone(),
        None => {
            let id = client::create_calendar(urls, &access, tz)?;
            db.with(|conn| set_setting(conn, "google_calendar_id", &id))
                .map_err(|e| format!("Database error: {e}"))?;
            id
        }
    };

    let mut first_error: Option<String> = None;
    for row in rows {
        let result = send_row(urls, &access, &calendar, row);
        let now = now_utc();
        db.with(|conn| -> rusqlite::Result<()> {
            match &result {
                Ok(()) if row.state == "delete" => {
                    conn.execute(
                        "DELETE FROM google_sync WHERE kind = ?1 AND ref = ?2 AND state = 'delete'",
                        (&row.kind, &row.key),
                    )?;
                }
                Ok(()) => {
                    // Only call it synced if the row did not change while we sent it.
                    conn.execute(
                        "UPDATE google_sync SET remote = 1, attempts = 0, last_error = NULL, updated_at = ?4,
                           state = CASE WHEN hash = ?3 THEN 'synced' ELSE state END
                         WHERE kind = ?1 AND ref = ?2",
                        params![row.kind, row.key, row.hash, now],
                    )?;
                }
                Err(msg) => {
                    let attempts = row.attempts + 1;
                    conn.execute(
                        "UPDATE google_sync SET attempts = ?3, next_attempt_at = ?4, last_error = ?5, updated_at = ?6
                         WHERE kind = ?1 AND ref = ?2",
                        params![row.kind, row.key, attempts, backoff_until(attempts), msg, now],
                    )?;
                }
            }
            Ok(())
        })
        .map_err(|e| format!("Database error: {e}"))?;
        if let Err(msg) = result {
            first_error.get_or_insert(msg);
        }
    }
    Ok(first_error)
}
