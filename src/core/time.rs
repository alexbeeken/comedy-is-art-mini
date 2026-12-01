//! Time helpers. Timestamps are UTC ISO-8601 text (`2026-12-01T19:20:00Z`);
//! `day` columns are local dates (`2026-12-01`).

use chrono::{DateTime, Local, NaiveDate, SecondsFormat, Utc};

/// Today's local date as `YYYY-MM-DD`.
pub fn today() -> String {
    today_date().format("%Y-%m-%d").to_string()
}

/// Today's local date.
pub fn today_date() -> NaiveDate {
    Local::now().date_naive()
}

/// Now in UTC as `2026-12-01T19:20:00Z`.
pub fn now_utc() -> String {
    fmt_utc(Utc::now())
}

/// Formats a UTC instant as `2026-12-01T19:20:00Z`.
pub fn fmt_utc(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Parses a timestamp written by [`fmt_utc`].
pub fn parse_utc(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Parses a `YYYY-MM-DD` day.
pub fn parse_day(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

/// `2026-12-01` → `12-01-26`. Anything unparsable is returned unchanged.
pub fn fmt_day(day: &str) -> String {
    match parse_day(day) {
        Some(d) => d.format("%m-%d-%y").to_string(),
        None => day.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(fmt_day("2026-12-01"), "12-01-26");
        assert_eq!(fmt_day("nope"), "nope");
        let t = parse_utc("2026-12-01T19:20:00Z").unwrap();
        assert_eq!(fmt_utc(t), "2026-12-01T19:20:00Z");
        assert_eq!(now_utc().len(), 20);
        assert_eq!(today().len(), 10);
    }
}
