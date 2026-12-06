//! Activity log read by the calendar ("what you touched").

use rusqlite::Connection;

use crate::core::db;
use crate::core::time;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    StickyAdded,
    JokeTightened,
    PitchAdded,
    ScriptStarted,
    ScriptEdited,
    ScriptFinalized,
    AnswerSaved,
    TapeNoteAdded,
    Memorized,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::StickyAdded => "sticky_added",
            Kind::JokeTightened => "joke_tightened",
            Kind::PitchAdded => "pitch_added",
            Kind::ScriptStarted => "script_started",
            Kind::ScriptEdited => "script_edited",
            Kind::ScriptFinalized => "script_finalized",
            Kind::AnswerSaved => "answer_saved",
            Kind::TapeNoteAdded => "tape_note_added",
            Kind::Memorized => "memorized",
        }
    }
}

/// Records that a card went from one column to another today (the calendar's "movement").
/// Call it only when the column really changed; every such move counts.
pub fn moved(
    conn: &Connection,
    board: &str,
    card_id: i64,
    from_col: &str,
    to_col: &str,
) -> rusqlite::Result<()> {
    db::run(
        conn,
        "INSERT INTO card_moves (day, at, board, card_id, from_col, to_col)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        (
            time::today(),
            time::now_utc(),
            board,
            card_id,
            from_col,
            to_col,
        ),
    )?;
    Ok(())
}

/// Records `kind` for today. Idempotent per `(day, kind, ref_id)`.
pub fn log(conn: &Connection, kind: Kind, ref_id: Option<i64>) -> rusqlite::Result<()> {
    db::run(
        conn,
        "INSERT OR IGNORE INTO activity (day, at, kind, ref_id) VALUES (?1, ?2, ?3, ?4)",
        (time::today(), time::now_utc(), kind.as_str(), ref_id),
    )?;
    Ok(())
}
