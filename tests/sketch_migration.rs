//! Migration 300 (issue #80): the Pitches and Scripts boards become one board.
//!
//! A database is built with every migration before 300, exactly as the deployed app has it,
//! and filled with every case: pitches in each old column (live and archived, with and
//! without a script), scripts in each old stage (live and archived) with versions,
//! comments, snapshots, cues, show places, portfolio flags, guest shares, memorizer
//! progress and edit days. Then the real runner (`Db::open`) applies 300, twice.

use std::path::Path;

use comedy_is_art::core::db::{is_comment_only, Db};
use rusqlite::Connection;

/// Applies every migration file named before `300` the way the runner does.
fn old_schema(path: &Path) {
    let mut conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    conn.execute_batch(
        "CREATE TABLE schema_migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL) STRICT;",
    )
    .unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".sql") && n.as_str() < "300")
        .collect();
    names.sort();
    for name in names {
        let sql = std::fs::read_to_string(dir.join(&name)).unwrap();
        if is_comment_only(&sql) {
            continue;
        }
        let tx = conn.transaction().unwrap();
        tx.execute_batch(&sql).unwrap();
        tx.execute(
            "INSERT INTO schema_migrations (name, applied_at) VALUES (?1, '2026-11-01T00:00:00Z')",
            [&name],
        )
        .unwrap();
        tx.commit().unwrap();
    }
}

const T: &str = "2026-11-01T10:00:00Z";
const ARCH: &str = "2026-11-20T10:00:00Z";

fn pitch(c: &Connection, text: &str, col: &str, pos: f64, day: &str, archived: bool) -> i64 {
    c.execute(
        "INSERT INTO pitches (text, col, position, day, created_at, updated_at, archived_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
        (text, col, pos, day, T, archived.then_some(ARCH)),
    )
    .unwrap();
    c.last_insert_rowid()
}

#[allow(clippy::too_many_arguments)]
fn script(
    c: &Connection,
    pitch_id: Option<i64>,
    title: &str,
    body: &str,
    stage: &str,
    pos: f64,
    version: i64,
    archived: bool,
) -> i64 {
    let finalized = (stage == "final").then_some("2026-11-05");
    c.execute(
        "INSERT INTO scripts (pitch_id, title, body, stage, position, version, first_draft_day,
                              finalized_day, created_at, updated_at, archived_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, '2026-11-02', ?7, ?8, ?8, ?9)",
        (
            pitch_id,
            title,
            body,
            stage,
            pos,
            version,
            finalized,
            T,
            archived.then_some(ARCH),
        ),
    )
    .unwrap();
    c.last_insert_rowid()
}

struct Fixture {
    p_idea: i64,
    p_idea_archived: i64,
    p_legs: i64,
    p_ready: i64,
    p_legs_archived: i64,
    p_ready_archived: i64,
    s_from_ready: i64,
    s_from_legs: i64,
    s_pitch_archived: i64,
    s_archived: i64,
    s_first: i64,
    s_middle: i64,
    s_final: i64,
    s_middle_archived: i64,
}

const BODY: &str = "INT. KITCHEN\n\nMAUD\nWho ate it?\n\n[[CUE: lights down]]\n";

fn fill(path: &Path) -> Fixture {
    let c = Connection::open(path).unwrap();
    c.pragma_update(None, "foreign_keys", "ON").unwrap();
    // pitches with no script, one per old column, live and archived
    let p_idea = pitch(&c, "Ghost gym", "ideas", 2.0, "2026-11-01", false);
    let p_idea_archived = pitch(&c, "Old idea", "ideas", 1.0, "2026-10-01", true);
    let p_legs = pitch(&c, "Has legs", "legs", 1.0, "2026-11-03", false);
    let p_ready = pitch(&c, "Ready pitch", "ready", 1.0, "2026-11-04", false);
    let p_legs_archived = pitch(&c, "Legs archived", "legs", 2.0, "2026-10-02", true);
    let p_ready_archived = pitch(&c, "Ready archived", "ready", 2.0, "2026-10-03", true);
    // pitches already linked to scripts
    let p_linked_ready = pitch(&c, "Linked ready", "ready", 3.0, "2026-10-10", false);
    let p_linked_legs = pitch(&c, "Linked legs", "legs", 3.0, "2026-10-11", false);
    let p_linked_archived = pitch(
        &c,
        "Linked, pitch archived",
        "ready",
        4.0,
        "2026-10-12",
        true,
    );
    let p_linked_to_archived = pitch(&c, "Linked to archived", "ready", 5.0, "2026-10-13", false);
    let s_from_ready = script(
        &c,
        Some(p_linked_ready),
        "Linked ready",
        BODY,
        "first",
        1.0,
        3,
        false,
    );
    let s_from_legs = script(
        &c,
        Some(p_linked_legs),
        "Linked legs",
        "",
        "middle",
        1.0,
        1,
        false,
    );
    let s_pitch_archived = script(
        &c,
        Some(p_linked_archived),
        "Linked, pitch archived",
        BODY,
        "final",
        1.0,
        2,
        false,
    );
    let s_archived = script(
        &c,
        Some(p_linked_to_archived),
        "Linked to archived",
        "",
        "first",
        2.0,
        1,
        true,
    );
    // scripts that never were pitches, in every stage
    let s_first = script(&c, None, "First", BODY, "first", 5.0, 4, false);
    let s_middle = script(&c, None, "Middle", BODY, "middle", 2.0, 6, false);
    let s_final = script(&c, None, "Final", BODY, "final", 2.0, 9, false);
    let s_middle_archived = script(&c, None, "Middle archived", BODY, "middle", 3.0, 2, true);
    c.execute(
        "UPDATE scripts SET in_portfolio = 1 WHERE id IN (?1, ?2)",
        (s_final, s_pitch_archived),
    )
    .unwrap();
    // an answer promoted to a pitch
    c.execute(
        "INSERT INTO answers (question_text, text, day, created_at, promoted_to, pitch_id)
         VALUES ('Q?', 'Ghost gym', '2026-11-01', ?1, 'idea', ?2)",
        (T, p_idea),
    )
    .unwrap();
    c.execute(
        "UPDATE pitches SET source_answer_id = 1 WHERE id = ?1",
        [p_idea],
    )
    .unwrap();
    // edit days, a show, guest codes with snapshots, comments, memorizer progress
    for (s, d) in [
        (s_middle, "2026-11-02"),
        (s_middle, "2026-11-03"),
        (s_final, "2026-11-04"),
    ] {
        c.execute(
            "INSERT INTO script_days (script_id, day) VALUES (?1, ?2)",
            (s, d),
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO shows (id, name, show_day, created_at) VALUES (1, 'Gala', '2026-12-20', ?1)",
        [T],
    )
    .unwrap();
    for (i, s) in [s_final, s_middle, s_pitch_archived].iter().enumerate() {
        c.execute(
            "INSERT INTO show_scripts (show_id, script_id, position) VALUES (1, ?1, ?2)",
            (s, i as f64),
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO guest_codes (id, kind, code_hash, show_id, created_at, expires_at)
         VALUES (1, 'cowriter', x'01', NULL, ?1, '2027-01-01T00:00:00Z'),
                (2, 'tech', x'02', 1, ?1, '2027-01-01T00:00:00Z'),
                (3, 'cast', x'03', 1, ?1, '2027-01-01T00:00:00Z')",
        [T],
    )
    .unwrap();
    c.execute(
        "INSERT INTO script_snapshots (id, script_id, version, title, body, created_at)
         VALUES (1, ?1, 6, 'Middle', ?2, ?3)",
        (s_middle, BODY, T),
    )
    .unwrap();
    c.execute(
        "INSERT INTO guest_code_scripts (guest_code_id, script_id, part) VALUES (1, ?1, NULL), (3, ?2, 'MAUD')",
        (s_middle, s_final),
    )
    .unwrap();
    c.execute(
        "INSERT INTO guest_code_snapshots (guest_code_id, script_id, snapshot_id) VALUES (1, ?1, 1)",
        [s_middle],
    )
    .unwrap();
    c.execute(
        "INSERT INTO comment_sessions (id, guest_code_id, author, submitted_at) VALUES (1, 1, 'Sam', ?1)",
        [T],
    )
    .unwrap();
    c.execute(
        "INSERT INTO comments (session_id, script_id, quote, start_offset, end_offset, text, snapshot_id)
         VALUES (1, ?1, 'Who ate it?', 0, 11, 'ha', 1)",
        [s_middle],
    )
    .unwrap();
    c.execute(
        "INSERT INTO memorizer_progress (script_id, part, target, chunk, updated_at)
         VALUES (?1, 'MAUD', 1, 0, ?2)",
        (s_final, T),
    )
    .unwrap();
    Fixture {
        p_idea,
        p_idea_archived,
        p_legs,
        p_ready,
        p_legs_archived,
        p_ready_archived,
        s_from_ready,
        s_from_legs,
        s_pitch_archived,
        s_archived,
        s_first,
        s_middle,
        s_final,
        s_middle_archived,
    }
}

/// Everything about a card the migration must keep or set.
#[derive(Debug, PartialEq)]
struct Card {
    col: String,
    title: String,
    body: String,
    version: i64,
    archived: bool,
    pitch_day: Option<String>,
    in_portfolio: i64,
    finalized_day: Option<String>,
}

fn card_by(db: &Db, sql_where: &str, id: i64) -> Card {
    db.with(|c| {
        c.query_row(
            &format!(
                "SELECT col, title, body, version, archived_at IS NOT NULL, pitch_day, in_portfolio,
                        finalized_day
                 FROM scripts WHERE {sql_where}"
            ),
            [id],
            |r| {
                Ok(Card {
                    col: r.get(0)?,
                    title: r.get(1)?,
                    body: r.get(2)?,
                    version: r.get(3)?,
                    archived: r.get(4)?,
                    pitch_day: r.get(5)?,
                    in_portfolio: r.get(6)?,
                    finalized_day: r.get(7)?,
                })
            },
        )
        .unwrap()
    })
}

fn from_pitch(db: &Db, pitch_id: i64) -> Card {
    card_by(db, "pitch_id = ?1", pitch_id)
}

fn script_card(db: &Db, id: i64) -> Card {
    card_by(db, "id = ?1", id)
}

fn count(db: &Db, sql: &str) -> i64 {
    db.with(|c| c.query_row(sql, [], |r| r.get(0)).unwrap())
}

fn card(
    col: &str,
    title: &str,
    body: &str,
    version: i64,
    archived: bool,
    pitch_day: Option<&str>,
) -> Card {
    Card {
        col: col.into(),
        title: title.into(),
        body: body.into(),
        version,
        archived,
        pitch_day: pitch_day.map(str::to_string),
        in_portfolio: 0,
        finalized_day: None,
    }
}

/// Row counts that must not change.
fn kept(db: &Db) -> Vec<i64> {
    [
        "SELECT count(*) FROM pitches",
        "SELECT count(*) FROM answers WHERE pitch_id IS NOT NULL",
        "SELECT count(*) FROM script_days",
        "SELECT count(*) FROM show_scripts",
        "SELECT count(*) FROM guest_code_scripts",
        "SELECT count(*) FROM guest_code_snapshots",
        "SELECT count(*) FROM script_snapshots",
        "SELECT count(*) FROM comments",
        "SELECT count(*) FROM comment_sessions",
        "SELECT count(*) FROM memorizer_progress",
    ]
    .iter()
    .map(|q| count(db, q))
    .collect()
}

#[test]
fn every_old_case_lands_where_the_issue_says() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("comedy.db");
    old_schema(&path);
    let f = fill(&path);
    let kept_before = {
        let c = Connection::open(&path).unwrap();
        let q = |sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap() };
        (
            q("SELECT count(*) FROM scripts"),
            q("SELECT count(*) FROM pitches"),
        )
    };
    assert_eq!(kept_before, (8, 10));

    let db = Db::open(&path).unwrap();
    let before = kept(&db);
    assert_eq!(before, vec![10, 1, 3, 3, 2, 1, 1, 1, 1, 1]);

    // Pitches in Ideas stay notes in Ideas (archived stays archived).
    assert_eq!(
        from_pitch(&db, f.p_idea),
        card("ideas", "", "Ghost gym", 1, false, Some("2026-11-01"))
    );
    assert_eq!(
        from_pitch(&db, f.p_idea_archived),
        card("ideas", "", "Old idea", 1, true, Some("2026-10-01"))
    );
    // Pitches in Legs or Ready with no script become scripts in Legs: title = text, empty body.
    for (p, text, archived, day) in [
        (f.p_legs, "Has legs", false, "2026-11-03"),
        (f.p_ready, "Ready pitch", false, "2026-11-04"),
        (f.p_legs_archived, "Legs archived", true, "2026-10-02"),
        (f.p_ready_archived, "Ready archived", true, "2026-10-03"),
    ] {
        assert_eq!(
            from_pitch(&db, p),
            card("legs", text, "", 1, archived, Some(day)),
            "{text}"
        );
    }
    // Pitches linked to a script collapse into that script's card: no new row, the
    // script keeps its column, text, version and archive state, and gets the pitch's day.
    assert_eq!(
        script_card(&db, f.s_from_ready),
        card("legs", "Linked ready", BODY, 3, false, Some("2026-10-10"))
    );
    assert_eq!(
        script_card(&db, f.s_from_legs),
        card("drafts", "Linked legs", "", 1, false, Some("2026-10-11"))
    );
    assert_eq!(
        script_card(&db, f.s_pitch_archived),
        Card {
            in_portfolio: 1,
            finalized_day: Some("2026-11-05".into()),
            ..card(
                "ready",
                "Linked, pitch archived",
                BODY,
                2,
                false,
                Some("2026-10-12")
            )
        }
    );
    assert_eq!(
        script_card(&db, f.s_archived),
        card(
            "legs",
            "Linked to archived",
            "",
            1,
            true,
            Some("2026-10-13")
        )
    );
    // Scripts: First draft -> Legs, Middle draft -> Drafts hell, Finalized -> Ready.
    assert_eq!(
        script_card(&db, f.s_first),
        card("legs", "First", BODY, 4, false, None)
    );
    assert_eq!(
        script_card(&db, f.s_middle),
        card("drafts", "Middle", BODY, 6, false, None)
    );
    assert_eq!(
        script_card(&db, f.s_final),
        Card {
            in_portfolio: 1,
            finalized_day: Some("2026-11-05".into()),
            ..card("ready", "Final", BODY, 9, false, None)
        }
    );
    assert_eq!(
        script_card(&db, f.s_middle_archived),
        card("drafts", "Middle archived", BODY, 2, true, None)
    );
    // exactly one card per pitch, and 8 + 6 cards in all
    assert_eq!(count(&db, "SELECT count(*) FROM scripts"), 14);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM pitches p WHERE (SELECT count(*) FROM scripts s WHERE s.pitch_id = p.id) <> 1"
        ),
        0
    );
    // New Legs scripts come after the existing Legs scripts, Legs pitches before Ready ones.
    let legs: Vec<String> = db.with(|c| {
        let mut st = c
            .prepare("SELECT title FROM scripts WHERE col = 'legs' AND archived_at IS NULL ORDER BY position, id")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    });
    assert_eq!(legs, ["Linked ready", "First", "Has legs", "Ready pitch"]);
    // Versions, comments, cues, shows, portfolio flags, shares, progress, days: all kept.
    assert_eq!(kept(&db), before);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM scripts WHERE ready_snapshot_id IS NOT NULL"
        ),
        0
    );
    assert!(script_card(&db, f.s_middle)
        .body
        .contains("[[CUE: lights down]]"));
    drop(db);

    // Applied once: opening again changes nothing.
    let db = Db::open(&path).unwrap();
    assert_eq!(count(&db, "SELECT count(*) FROM scripts"), 14);
    assert_eq!(kept(&db), before);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM schema_migrations WHERE name = '300_sketch_board.sql'"
        ),
        1
    );
    // A note's schema rules hold: notes are always stage 'first'; text up to 100,000.
    db.with(|c| {
        assert!(c
            .execute("UPDATE scripts SET stage = 'final' WHERE col = 'ideas'", [])
            .is_err());
        assert!(c
            .execute(
                "UPDATE scripts SET body = ?1 WHERE pitch_id = ?2",
                (&"x".repeat(100_001), f.p_idea),
            )
            .is_err());
        assert!(c
            .execute(
                "UPDATE scripts SET body = ?1 WHERE pitch_id = ?2",
                (&"x".repeat(100_000), f.p_idea),
            )
            .is_ok());
    });
}

#[test]
fn an_empty_old_database_migrates_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("comedy.db");
    old_schema(&path);
    let db = Db::open(&path).unwrap();
    assert_eq!(count(&db, "SELECT count(*) FROM scripts"), 0);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM schema_migrations WHERE name = '300_sketch_board.sql'"
        ),
        1
    );
}
